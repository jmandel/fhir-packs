//! `validate server PORT`: what Java's `validator_cli server` does.

mod api;
mod docs;
mod http;
mod query;

use crate::engine::Engine;
use crate::options::Options;
use crate::work::STACK;
use api::Api;
use http::{Limits, Stop};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

static STOP: Stop = Stop::new();

/// Has the server stop when the system asks for it, as `docker stop` and Ctrl-C do. The standard library has nothing
/// for this, but the C library that it uses itself has.
#[cfg(unix)]
fn listen_to_signals() {
    extern "C" fn stop(_: i32) {
        STOP.ask();
    }
    extern "C" {
        fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
    }
    const INTERRUPT: i32 = 2;
    const TERMINATE: i32 = 15;
    for number in [INTERRUPT, TERMINATE] {
        // SAFETY: this is the function's type in C, and the handler only sets a flag.
        unsafe { signal(number, stop) };
    }
}

#[cfg(not(unix))]
fn listen_to_signals() {}

fn bind(everywhere: bool, port: u16) -> std::io::Result<TcpListener> {
    if !everywhere {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port));
    }
    // One for both versions of the protocol, where the system has them.
    TcpListener::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))).or_else(|_| TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)))
}

/// Asks a server on this machine for something that Java's has too, and that needs none of its threads.
fn check_health(port: u16) -> Result<(), String> {
    let ask = || -> std::io::Result<String> {
        let time = Duration::from_secs(5);
        let mut stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), time)?;
        stream.set_read_timeout(Some(time))?;
        stream.write_all(b"HEAD /openapi.json HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut line = [0; 12];
        stream.read_exact(&mut line)?;
        Ok(String::from_utf8_lossy(&line).into_owned())
    };
    match ask() {
        Ok(line) if line == "HTTP/1.1 200" => Ok(()),
        Ok(line) => Err(format!("The server on port {port} answers '{line}'")),
        Err(e) => Err(format!("There is no server on port {port} that answers: {e}")),
    }
}

/// Serves until it is stopped.
pub fn run(options: Options) -> Result<(), String> {
    if let Some(s) = options.server.as_ref().filter(|s| s.health) {
        return check_health(s.port);
    }
    listen_to_signals();
    let start = Instant::now();
    let s = options.server.clone().expect("this is for a server");
    if !s.without_effect.is_empty() {
        eprintln!(
            "Note: {} has no effect on /validateResource, as in Java's server: requests have to say it themselves",
            s.without_effect.join(", ")
        );
    }
    if s.everywhere {
        eprintln!("Warning: the server can be reached from other machines. It knows no users and no encryption, so something in front of it has to");
    }
    if let Some(tx) = &options.tx {
        eprintln!("Note: codes from every request are sent to {tx}");
    }
    let limits = Limits {
        body: s.largest_body,
        bodies: s.largest_body.saturating_mul(4),
        connections: s.connections.max(1),
        workers: options.threads.max(1),
        stack: STACK,
        ..Limits::default()
    };
    let engine = Engine::open(options)?;
    if let Some(count) = engine.prepare()? {
        println!("The library has {count} packages");
    }
    if s.show_memory {
        let room = engine.room().clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            println!("memory: {}", room.uses());
        });
    }
    let listener = bind(s.everywhere, s.port).map_err(|e| format!("Error starting HTTP server: port {}: {e}", s.port))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?;
    // The first words are Java's, for programs that wait for them.
    println!("FHIR Validator HTTP Service started on  /{address} ({:.1} s)", start.elapsed().as_secs_f64());
    if let Some(cache) = engine.cache() {
        cache.complete_in_background();
    }
    let finished = http::serve(listener, Api::new(engine, s, &STOP), limits, &STOP).map_err(|e| e.to_string())?;
    println!("FHIR Validator HTTP Service stopped{}", if finished { "" } else { ", with requests that were not finished" });
    // Other threads may still be at work, and would hold up a normal end.
    std::process::exit(0)
}
