//! Code validation and value set expansion, locally or through a terminology server.
//!
//! [`Terminology`] answers for one run of the validator, as Java's `BaseWorkerContext` does: first
//! from stored answers, then from the code systems and value sets at hand, then from a [`Server`].

pub mod cache;
pub mod content;
mod checker;
mod expander;
mod failure;
pub mod implicit;
pub mod java;
pub mod model;
pub mod options;
pub mod parameters;
mod process;
pub mod result;
pub mod server;
mod service;
mod stored;
pub mod subsumption;

pub use options::ValidationOptions;
pub use result::{ErrorClass, ExpansionOutcome, Issue, ValidationResult};
pub use server::{Disused, NoServer, Replay, Server};
pub(crate) use service::SERVER_SYSTEMS;
pub(crate) use service::contained_value_set;
pub use service::{
    is_server_side, ExpansionOptions, LearnedCodes, Locator, Shared, SystemSupport, Terminology, TerminologyError, BATCH_VERSION,
};
