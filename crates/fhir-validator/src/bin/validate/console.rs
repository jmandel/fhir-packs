//! What Java's command line prints, and how it ends.
//!
//! Own texts: what the command line says besides Java's words.

use fhir_validator::operation_outcome::VALIDATOR_VERSION;
use std::fmt::Display;
use std::io::Write;
use std::time::{Duration, Instant};

/// Why a run ends: an exception of Java, by its class, or a problem that only this program has.
#[derive(Debug, Clone, PartialEq)]
pub struct Thrown {
    /// Empty if it is our own.
    pub class: &'static str,
    pub text: String,
    /// Java does not catch it: nothing comes after it.
    pub uncaught: bool,
}

pub const FHIR: &str = "org.hl7.fhir.exceptions.FHIRException";
pub const IO: &str = "java.io.IOException";
pub const ARGUMENT: &str = "java.lang.IllegalArgumentException";
pub const ERROR: &str = "java.lang.Error";

impl Thrown {
    pub fn new(class: &'static str, text: impl Into<String>) -> Thrown {
        Thrown { class, text: text.into(), uncaught: class == ERROR }
    }

    pub fn fhir(text: impl Into<String>) -> Thrown {
        Thrown::new(FHIR, text)
    }
}

impl From<String> for Thrown {
    fn from(text: String) -> Thrown {
        Thrown::new("", text)
    }
}

impl From<&str> for Thrown {
    fn from(text: &str) -> Thrown {
        Thrown::new("", text)
    }
}

impl Display for Thrown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.class, self.text.as_str()) {
            ("", text) => f.write_str(text),
            (class, "") => f.write_str(class),
            (class, text) => write!(f, "{class}: {text}"),
        }
    }
}

/// Prints lines, or nothing if only results are wanted.
#[derive(Debug, Clone, Copy)]
pub struct Console {
    pub quiet: bool,
}

impl Console {
    pub fn say(&self, line: impl Display) {
        if !self.quiet {
            // Whoever reads may have enough.
            let _ = writeln!(std::io::stdout().lock(), "{line}");
        }
    }

    /// Says what went wrong, after a line that says where. If only results are wanted, this is on the standard error.
    pub fn fail(&self, during: &str, e: &Thrown) {
        if self.quiet {
            eprintln!("{e}");
        } else if e.uncaught {
            // Java's logging takes the standard error, too.
            let by = match e.class {
                ERROR => String::new(),
                _ => "picocli.CommandLine$ExecutionException: Error while calling command (validate): ".into(),
            };
            self.say(format!("Exception in thread \"main\" {by}{e}"));
        } else {
            self.say(during);
            self.say(e);
        }
    }
}

pub fn banner() -> String {
    // Java says when it was built, too.
    VALIDATOR_VERSION.to_string()
}

/// A time as Java shows it.
pub fn duration(d: Duration) -> String {
    let ms = d.as_millis();
    let (days, hours, minutes) = (ms / 86_400_000, ms / 3_600_000 % 24, ms / 60_000 % 60);
    let rest = format!("{minutes:02}:{:02}.{:03}", ms / 1000 % 60, ms % 1000);
    match (days, hours) {
        (0, 0) => rest,
        (0, h) => format!("{h:02}:{rest}"),
        (d, h) => format!("{d}d {h:02}:{rest}"),
    }
}

/// The time since the last question.
pub struct Milestones(Instant);

impl Milestones {
    pub fn begin() -> Milestones {
        Milestones(Instant::now())
    }

    pub fn next(&mut self) -> String {
        let now = Instant::now();
        duration(now - std::mem::replace(&mut self.0, now))
    }
}

/// Memory of this process: now, and at most until now.
pub fn memory() -> [String; 2] {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let of = |name: &str| {
        let line = status.lines().find_map(|l| l.strip_prefix(name))?;
        let kilobytes: u64 = line.trim_matches(|c: char| !c.is_ascii_digit()).parse().ok()?;
        Some(if kilobytes > 1 << 20 { format!("{}Gb", kilobytes >> 20) } else { format!("{}Mb", kilobytes >> 10) })
    };
    ["VmRSS:", "VmHWM:"].map(|n| of(n).unwrap_or("unknown".into()))
}

/// The time of day at which the program began, and the moment, as Java writes them, in UTC.
pub fn date(now: Duration) -> (String, String) {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let seconds = now.as_secs();
    let (h, m, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    // Days from the first of March in the year 0.
    let days = seconds / 86400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let of_month = day - (153 * month + 2) / 5 + 1;
    let index = (month + 2) % 12;
    let year = era * 400 + year + u64::from(index < 2);
    let half = if h < 12 { "AM" } else { "PM" };
    let twelve = if h % 12 == 0 { 12 } else { h % 12 };
    (format!("{h:02}:{m:02}:{s:02}"), format!("{} {of_month}, {year}, {twelve}:{m:02}:{s:02} {half}", MONTHS[index as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_times_as_java_does() {
        let shown = |ms| duration(Duration::from_millis(ms));
        assert_eq!([shown(0), shown(61_007), shown(3_600_000), shown(90_000_001)], ["00:00.000", "01:01.007", "01:00:00.000", "1d 01:00:00.001"]);
    }

    #[test]
    fn shows_dates_as_java_does() {
        let shown = |s| date(Duration::from_secs(s));
        assert_eq!(shown(0), ("00:00:00".into(), "Jan 1, 1970, 12:00:00 AM".into()));
        assert_eq!(shown(1_709_210_096).1, "Feb 29, 2024, 12:34:56 PM");
        assert_eq!(shown(1_798_761_599).1, "Dec 31, 2026, 11:59:59 PM");
    }

    #[test]
    fn names_exceptions() {
        assert_eq!(Thrown::fhir("x").to_string(), "org.hl7.fhir.exceptions.FHIRException: x");
        assert_eq!(Thrown::new("java.lang.NullPointerException", "").to_string(), "java.lang.NullPointerException");
        assert_eq!(Thrown::from("x").to_string(), "x");
    }
}
