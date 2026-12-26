//! Validates files as the command line of the Java validator does. `validate -help` tells how to use it.
//!
//! Without options for it, nothing uses the network. Anything the validator cannot do yet is reported as an
//! error for the file, not as no issues.

mod ahead;
mod arguments;
mod console;
mod engine;
mod jurisdiction;
mod options;
mod report;
mod run;
mod server;
mod settings;
mod sources;
mod table;
mod update;
mod work;

use fhir_validator::memory::PerThread;
use std::fmt::Write as _;
use std::process::ExitCode;

#[global_allocator]
static MEMORY: PerThread = PerThread;

fn quote(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out + "\""
}

fn main() -> ExitCode {
    // Names of files that are not text are shown and used as well as possible.
    let args = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if run::run(args) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
