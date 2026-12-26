//! Pure Rust FHIR validator that reproduces the results of the official Java validator.

mod bounded;
mod chain;
pub mod budget;
pub mod characters;
pub mod clock;
pub mod compose;
mod catalog;
pub mod context;
pub mod convert;
pub mod definitions;
pub mod element;
mod enumerations;
/// Without tests there are no faults on purpose.
#[cfg(not(any(test, feature = "faults")))]
mod faults {
    pub(crate) fn around<T, E>(work: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        work()
    }
}
#[cfg(any(test, feature = "faults"))]
pub mod faults;
pub mod fhirpath;
pub mod formats;
pub mod i18n;
pub mod json;
mod jurisdictions;
mod learned;
pub mod library;
pub mod memory;
pub mod message;
pub mod online;
pub mod model;
pub mod operation_outcome;
pub mod outcome;
pub mod package;
pub mod parse_json;
pub mod parse_xml;
pub mod registry;
pub mod resolution;
pub mod signatures;
pub mod snapshot;
pub mod terminology;
mod timsort;
pub mod timezone;
pub mod tree;
pub mod units;
pub mod utf8;
pub mod validator;
pub mod version;
pub mod xhtml;
pub mod xml;
