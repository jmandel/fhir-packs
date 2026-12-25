//! Pure-Rust CRoaring portable RoaringBitmap32 builder and serializer.
//!
//! Produces exact CRoaring portable format (`SERIAL_COOKIE_NO_RUNCONTAINER = 12346` /
//! `SERIAL_COOKIE = 12347`) with run-container optimization matching `roaring` JS / CRoaring
//! and verified directly against `fhirsmith_next::edition::bitmap`.

use std::collections::BTreeMap;

const COOKIE_NO_RUN: u32 = 12346;
const COOKIE_RUN: u32 = 12347;
const ARRAY_MAX_SIZE: usize = 4096;

#[derive(Clone, Debug)]
enum Container {
    Array(Vec<u16>),
    Bitset(Box<[u64; 1024]>),
}

impl Container {
    fn from_sorted(vals: &[u16]) -> Self {
        if vals.len() <= ARRAY_MAX_SIZE {
            Container::Array(vals.to_vec())
        } else {
            let mut bits = Box::new([0u64; 1024]);
            for &v in vals {
                bits[(v >> 6) as usize] |= 1u64 << (v & 63);
            }
            Container::Bitset(bits)
        }
    }

    fn from_range(lo: u16, hi: u16) -> Self {
        let len = (hi as usize) - (lo as usize) + 1;
        if len <= ARRAY_MAX_SIZE {
            Container::Array((lo..=hi).collect())
        } else {
            let mut bits = Box::new([0u64; 1024]);
            let first_word = (lo >> 6) as usize;
            let last_word = (hi >> 6) as usize;
            if first_word == last_word {
                let mask = (!0u64 << (lo & 63)) & (!0u64 >> (63 - (hi & 63)));
                bits[first_word] |= mask;
            } else {
                bits[first_word] |= !0u64 << (lo & 63);
                for w in &mut bits[first_word + 1..last_word] {
                    *w = !0u64;
                }
                bits[last_word] |= !0u64 >> (63 - (hi & 63));
            }
            Container::Bitset(bits)
        }
    }

    fn card(&self) -> usize {
        match self {
            Container::Array(a) => a.len(),
            Container::Bitset(b) => b.iter().map(|w| w.count_ones() as usize).sum(),
        }
    }

    fn insert(&mut self, v: u16) {
        match self {
            Container::Array(a) => match a.binary_search(&v) {
                Ok(_) => {}
                Err(pos) => {
                    a.insert(pos, v);
                    if a.len() > ARRAY_MAX_SIZE {
                        let mut bits = Box::new([0u64; 1024]);
                        for &x in a.iter() {
                            bits[(x >> 6) as usize] |= 1u64 << (x & 63);
                        }
                        *self = Container::Bitset(bits);
                    }
                }
            },
            Container::Bitset(b) => {
                b[(v >> 6) as usize] |= 1u64 << (v & 63);
            }
        }
    }

    fn or_in_place(&mut self, other: &Container) {
        match (self, other) {
            (Container::Bitset(a), Container::Bitset(b)) => {
                for (aw, bw) in a.iter_mut().zip(b.iter()) {
                    *aw |= *bw;
                }
            }
            (Container::Bitset(a), Container::Array(b)) => {
                for &v in b {
                    a[(v >> 6) as usize] |= 1u64 << (v & 63);
                }
            }
            (me @ Container::Array(_), Container::Bitset(b)) => {
                let mut bits = b.clone();
                if let Container::Array(a) = me {
                    for &v in a.iter() {
                        bits[(v >> 6) as usize] |= 1u64 << (v & 63);
                    }
                }
                *me = Container::Bitset(bits);
            }
            (me @ Container::Array(_), Container::Array(b)) => {
                let a = match me {
                    Container::Array(a) => a,
                    _ => unreachable!(),
                };
                if a.len() + b.len() > ARRAY_MAX_SIZE {
                    let mut merged = Vec::with_capacity(a.len() + b.len());
                    merge_sorted(a, b, &mut merged);
                    if merged.len() > ARRAY_MAX_SIZE {
                        let mut bits = Box::new([0u64; 1024]);
                        for &v in &merged {
                            bits[(v >> 6) as usize] |= 1u64 << (v & 63);
                        }
                        *me = Container::Bitset(bits);
                    } else {
                        *a = merged;
                    }
                } else {
                    let mut merged = Vec::with_capacity(a.len() + b.len());
                    merge_sorted(a, b, &mut merged);
                    *a = merged;
                }
            }
        }
    }

    /// Compute contiguous `(start, length_minus_1)` runs and decide whether run encoding is smaller.
    fn maybe_runs(&self, card: usize) -> Option<Vec<(u16, u16)>> {
        let other_bytes = if card <= ARRAY_MAX_SIZE {
            2 * card
        } else {
            8192
        };
        let mut runs: Vec<(u16, u16)> = Vec::new();
        match self {
            Container::Array(a) => {
                if a.is_empty() {
                    return None;
                }
                let mut start = a[0];
                let mut prev = a[0];
                for &v in &a[1..] {
                    if prev.checked_add(1) == Some(v) {
                        prev = v;
                    } else {
                        runs.push((start, prev.saturating_sub(start)));
                        if 2 + 4 * runs.len() >= other_bytes {
                            return None;
                        }
                        start = v;
                        prev = v;
                    }
                }
                runs.push((start, prev.saturating_sub(start)));
            }
            Container::Bitset(bits) => {
                let mut in_run = false;
                let mut start: u32 = 0;
                for (wi, &word) in bits.iter().enumerate() {
                    let base = (wi as u32) << 6;
                    if word == 0 {
                        if in_run {
                            runs.push((start as u16, (base - 1 - start) as u16));
                            if 2 + 4 * runs.len() >= other_bytes {
                                return None;
                            }
                            in_run = false;
                        }
                        continue;
                    }
                    if word == !0u64 {
                        if !in_run {
                            start = base;
                            in_run = true;
                        }
                        continue;
                    }
                    let mut w = word;
                    for bit in 0..64u32 {
                        let set = (w & 1) != 0;
                        w >>= 1;
                        if set {
                            if !in_run {
                                start = base + bit;
                                in_run = true;
                            }
                        } else if in_run {
                            runs.push((start as u16, (base + bit - 1 - start) as u16));
                            if 2 + 4 * runs.len() >= other_bytes {
                                return None;
                            }
                            in_run = false;
                        }
                    }
                }
                if in_run {
                    runs.push((start as u16, (65535 - start) as u16));
                }
            }
        }
        if 2 + 4 * runs.len() < other_bytes {
            Some(runs)
        } else {
            None
        }
    }
}

fn merge_sorted(a: &[u16], b: &[u16], out: &mut Vec<u16>) {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
}

#[derive(Clone, Debug, Default)]
pub struct RoaringBitmap {
    containers: BTreeMap<u16, Container>,
}

impl RoaringBitmap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.containers.is_empty()
    }

    pub fn len(&self) -> usize {
        self.containers.values().map(Container::card).sum()
    }

    pub fn insert(&mut self, value: u32) {
        let hi = (value >> 16) as u16;
        let lo = value as u16;
        self.containers
            .entry(hi)
            .and_modify(|c| c.insert(lo))
            .or_insert_with(|| Container::Array(vec![lo]));
    }

    /// Build from an arbitrary (possibly unsorted or duplicated) slice of `u32` values.
    pub fn from_iter_unsorted(iter: impl IntoIterator<Item = u32>) -> Self {
        let mut vals: Vec<u32> = iter.into_iter().collect();
        vals.sort_unstable();
        vals.dedup();
        Self::from_sorted_dedup(&vals)
    }

    /// Build from a sorted, deduplicated slice of `u32` values.
    pub fn from_sorted_dedup(vals: &[u32]) -> Self {
        let mut bm = Self::new();
        let mut i = 0;
        let mut buf: Vec<u16> = Vec::new();
        while i < vals.len() {
            let hi = (vals[i] >> 16) as u16;
            buf.clear();
            while i < vals.len() && ((vals[i] >> 16) as u16) == hi {
                buf.push(vals[i] as u16);
                i += 1;
            }
            bm.containers.insert(hi, Container::from_sorted(&buf));
        }
        bm
    }

    /// Build an inclusive range `[lo, hi]`. Empty if `lo > hi`.
    pub fn from_range_inclusive(lo: u32, hi: u32) -> Self {
        let mut bm = Self::new();
        if lo > hi {
            return bm;
        }
        let hi_start = (lo >> 16) as u16;
        let hi_end = (hi >> 16) as u16;
        for key in hi_start..=hi_end {
            let c_lo = if key == hi_start { lo as u16 } else { 0 };
            let c_hi = if key == hi_end { hi as u16 } else { 65535 };
            bm.containers.insert(key, Container::from_range(c_lo, c_hi));
        }
        bm
    }

    pub fn or_in_place(&mut self, other: &RoaringBitmap) {
        for (&key, c) in &other.containers {
            self.containers
                .entry(key)
                .and_modify(|existing| existing.or_in_place(c))
                .or_insert_with(|| c.clone());
        }
    }

    /// Serialize in CRoaring portable format with automatic run optimization.
    pub fn serialize_portable(&self) -> Vec<u8> {
        let n = self.containers.len();
        if n == 0 {
            let mut out = Vec::with_capacity(8);
            out.extend_from_slice(&COOKIE_NO_RUN.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            return out;
        }

        enum Encoded<'a> {
            Run(Vec<(u16, u16)>),
            Array(&'a [u16]),
            Bitset(&'a [u64; 1024]),
        }

        let mut items: Vec<(u16, usize, Encoded<'_>)> = Vec::with_capacity(n);
        let mut any_run = false;
        for (&key, c) in &self.containers {
            let card = c.card();
            if let Some(runs) = c.maybe_runs(card) {
                any_run = true;
                items.push((key, card, Encoded::Run(runs)));
            } else {
                match c {
                    Container::Array(a) => items.push((key, card, Encoded::Array(a))),
                    Container::Bitset(b) => items.push((key, card, Encoded::Bitset(b))),
                }
            }
        }

        let has_offsets = !any_run || n >= 4;
        let header_size = if any_run { 4 + n.div_ceil(8) } else { 8 };
        let desc_size = 4 * n;
        let offset_size = if has_offsets { 4 * n } else { 0 };
        let mut offset = (header_size + desc_size + offset_size) as u32;

        let payload_size: usize = items
            .iter()
            .map(|(_, _, enc)| match enc {
                Encoded::Run(r) => 2 + 4 * r.len(),
                Encoded::Array(a) => 2 * a.len(),
                Encoded::Bitset(_) => 8192,
            })
            .sum();

        let mut out = Vec::with_capacity(offset as usize + payload_size);
        if any_run {
            let cookie = COOKIE_RUN | (((n as u32) - 1) << 16);
            out.extend_from_slice(&cookie.to_le_bytes());
            let mut run_bits = vec![0u8; n.div_ceil(8)];
            for (i, (_, _, enc)) in items.iter().enumerate() {
                if matches!(enc, Encoded::Run(_)) {
                    run_bits[i / 8] |= 1u8 << (i % 8);
                }
            }
            out.extend_from_slice(&run_bits);
        } else {
            out.extend_from_slice(&COOKIE_NO_RUN.to_le_bytes());
            out.extend_from_slice(&(n as u32).to_le_bytes());
        }

        for &(key, card, _) in &items {
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(&((card - 1) as u16).to_le_bytes());
        }

        if has_offsets {
            for (_, _, enc) in &items {
                out.extend_from_slice(&offset.to_le_bytes());
                offset += match enc {
                    Encoded::Run(r) => (2 + 4 * r.len()) as u32,
                    Encoded::Array(a) => (2 * a.len()) as u32,
                    Encoded::Bitset(_) => 8192,
                };
            }
        }

        for (_, _, enc) in &items {
            match enc {
                Encoded::Run(runs) => {
                    out.extend_from_slice(&(runs.len() as u16).to_le_bytes());
                    for &(start, len_m1) in runs {
                        out.extend_from_slice(&start.to_le_bytes());
                        out.extend_from_slice(&len_m1.to_le_bytes());
                    }
                }
                Encoded::Array(a) => {
                    for &v in *a {
                        out.extend_from_slice(&v.to_le_bytes());
                    }
                }
                Encoded::Bitset(bits) => {
                    for &w in bits.iter() {
                        out.extend_from_slice(&w.to_le_bytes());
                    }
                }
            }
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fhirsmith_next::edition::bitmap;

    fn round_trip(bm: &RoaringBitmap, expected: &[u32]) {
        let bytes = bm.serialize_portable();
        let mut got = Vec::new();
        bitmap::visit(&bytes, |id| got.push(id)).expect("valid portable roaring");
        assert_eq!(got, expected);
        assert_eq!(bm.len(), expected.len());
    }

    #[test]
    fn empty_array_run_and_bitset_round_trip() {
        round_trip(&RoaringBitmap::new(), &[]);

        // Sparse array container (1 container, no runs)
        let sparse = vec![1, 7, 42, 65535];
        round_trip(&RoaringBitmap::from_sorted_dedup(&sparse), &sparse);

        // Dense contiguous range across 3 containers (run containers, <4 containers -> no offset table)
        let range = RoaringBitmap::from_range_inclusive(1, 150_000);
        let expected: Vec<u32> = (1..=150_000).collect();
        round_trip(&range, &expected);

        // Mix of >=4 containers: run + sparse array + non-run bitset (every other bit > 4096) + sparse
        let mut mixed = RoaringBitmap::new();
        for x in 10..=5000 {
            mixed.insert(x);
        }
        for x in [65536 + 3, 65536 + 99] {
            mixed.insert(x);
        }
        // Every 3rd value in container 2 -> 21,845 elements, 21,845 runs -> bitset wins!
        for x in (0..65536u32).step_by(3) {
            mixed.insert((2 << 16) + x);
        }
        for x in [5 << 16, (5 << 16) + 1000] {
            mixed.insert(x);
        }
        let mut exp = Vec::new();
        exp.extend(10..=5000);
        exp.extend([65536 + 3, 65536 + 99]);
        exp.extend((0..65536u32).step_by(3).map(|x| (2 << 16) + x));
        exp.extend([5 << 16, (5 << 16) + 1000]);
        round_trip(&mixed, &exp);

        // Union test
        let mut a = RoaringBitmap::from_range_inclusive(1, 5000);
        let b = RoaringBitmap::from_iter_unsorted((2500..=8000).chain([200_000, 1]));
        a.or_in_place(&b);
        let mut exp_u: Vec<u32> = (1..=8000).collect();
        exp_u.push(200_000);
        round_trip(&a, &exp_u);
    }
}
