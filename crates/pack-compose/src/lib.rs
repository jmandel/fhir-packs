//! Pure-Rust, `wasm32-unknown-unknown`-compatible deterministic multi-IG FHIR pack composer.
//!
//! Zero filesystem (`std::fs`) and zero SQLite (`rusqlite`) dependencies: both `wasm-sqlite-runner`
//! and `pack-builder` call this exact crate so browser, CLI, and native hosts emit byte-identical locks.

pub mod graph;
pub mod resolve;
pub mod semver;
pub mod types;

pub use graph::{decode_compose_graph_parts, encode_compose_graph_parts, COMPOSE_GRAPH_VERSION};
pub use resolve::{
    grammar_system_label, is_core_pkg, is_fhirpath_system_type, resolve_core, split_canonical,
    ComposerSession, CoreEditionSlotInput, CoreLeafInput, CoreResolveInput, CoreResolveOutput,
    ALWAYS_LOADED_CORE_SDS,
};
pub use semver::{
    is_valid_semver_stable, parse_semver_triple, resolve_dep_version_in_snapshot,
    resolve_tag_in_snapshot,
};
pub use types::{
    ClockPolicy, ComposeError, ComposeOutput, ComposeRequest, ComposeStep, EditionSelection,
    GraphEdgeRow, GraphEntryRow, GraphNeed, LeafGraphInput, COMPOSER_REVISION,
    MAX_COMPOSE_EDGES, MAX_COMPOSE_ENTRIES_PER_LEAF, MAX_COMPOSE_GRAPH_BYTES,
    MAX_COMPOSE_PART_DECODE_BYTES, MAX_COMPOSE_PART_TARGET_BYTES, MAX_COMPOSE_SLOTS,
    MAX_COMPOSE_WORKLIST_STEPS,
};

pub mod sparse;
