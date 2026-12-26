//! Answers of terminology servers, for when the same is asked again. The key is the whole request, so whoever asks
//! gets what the server would say, and nobody can tell who asked first.

use crate::online::http::Response;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub type Key = [u8; 32];

/// Vocabularies on a server change. Nothing is kept for longer than twice this.
pub(super) const PERIOD: Duration = Duration::from_secs(3600);

/// Two halves: when the new one is full, or old enough, it becomes the old one, whose answers are forgotten unless
/// they were used in the meantime.
struct Halves {
    new: HashMap<Key, Response>,
    old: HashMap<Key, Response>,
    size: usize,
    since: Instant,
}

pub struct Memory {
    halves: Mutex<Halves>,
    /// Bytes for both halves.
    limit: usize,
}

fn size(r: &Response) -> usize {
    r.body.len() + r.headers.iter().map(|(n, v)| n.len() + v.len() + 50).sum::<usize>() + 200
}

impl Memory {
    pub fn new(limit: usize) -> Memory {
        let halves = Halves { new: HashMap::new(), old: HashMap::new(), size: 0, since: Instant::now() };
        Memory { halves: Mutex::new(halves), limit }
    }

    pub fn key(method: &str, url: &str, headers: &[(String, String)], body: &[u8]) -> Key {
        let mut hash = Sha256::new();
        let texts = headers.iter().flat_map(|(n, v)| [n.as_bytes(), v.as_bytes()]);
        for part in [method.as_bytes(), url.as_bytes()].into_iter().chain(texts).chain([body]) {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize().into()
    }

    pub fn get(&self, key: &Key) -> Option<Response> {
        let mut h = self.halves.lock().unwrap();
        h.turn(false);
        if let Some(r) = h.new.get(key) {
            return Some(r.clone());
        }
        let used = h.old.remove(key)?;
        h.add(*key, used.clone(), self.limit);
        Some(used)
    }

    /// Keeps an answer, unless it says that the server cannot answer now.
    pub fn keep(&self, key: Key, response: &Response) {
        let lasting = (200..500).contains(&response.status) && !matches!(response.status, 408 | 425 | 429);
        if lasting && size(response) <= self.limit / 4 {
            self.halves.lock().unwrap().add(key, response.clone(), self.limit);
        }
    }
}

impl Halves {
    fn turn(&mut self, is_full: bool) {
        if is_full || self.since.elapsed() > PERIOD {
            self.old = std::mem::take(&mut self.new);
            (self.size, self.since) = (0, Instant::now());
        }
    }

    fn add(&mut self, key: Key, response: Response, limit: usize) {
        let own = size(&response);
        self.turn(self.size + own > limit / 2);
        self.size += own;
        self.new.insert(key, response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_is_used_within_the_limit() {
        let m = Memory::new(20_000);
        let key = |i: usize| Memory::key("GET", &format!("http://x/{i}"), &[], &[]);
        let answer = |status| Response { status, reason: String::new(), headers: Vec::new(), body: vec![b'x'; 800] };
        for i in 0..100 {
            m.keep(key(i), &answer(200));
            assert!(m.get(&key(0)).is_some());
        }
        assert!(m.get(&key(50)).is_none() && m.get(&key(99)).is_some());
        let h = m.halves.lock().unwrap();
        assert!(h.new.len() + h.old.len() <= 20);
        drop(h);
        m.keep(key(1000), &answer(503));
        assert!(m.get(&key(1000)).is_none());
        assert_ne!(Memory::key("GET", "a", &[], b"b"), Memory::key("GET", "ab", &[], b""));
    }
}
