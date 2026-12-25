//! Pure-Rust R4/R5 differential fuzzer and comparison analyzer for `fhirsmith-next` vs upstream FHIRsmith.

pub mod analysis;
pub mod comparator;
pub mod fhir_params;
pub mod generators;
pub mod metamorphic;
pub mod replay;
pub mod runner;
pub mod sampler;
pub mod server_pair;
pub mod stateful;
pub mod stress;
pub mod types;
pub mod xml_cmp;
