//! Core types, bounds, request/step/output structures, and explicit errors for `pack-compose`.

use pack_trust::PackLock;
use serde::{Deserialize, Serialize};
use std::fmt;

pub const COMPOSER_REVISION: u32 = 1;

/// Hard safety bounds to prevent pathological inputs or OOM inside WASM.
pub const MAX_COMPOSE_SLOTS: usize = 64;
pub const MAX_COMPOSE_EDGES: usize = 2_000_000;
pub const MAX_COMPOSE_ENTRIES_PER_LEAF: usize = 500_000;
pub const MAX_COMPOSE_GRAPH_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_COMPOSE_PART_TARGET_BYTES: usize = 1024 * 1024;
pub const MAX_COMPOSE_PART_DECODE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_COMPOSE_WORKLIST_STEPS: usize = 500_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposeError {
    pub code: String,
    pub message: String,
}

impl ComposeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

impl fmt::Display for ComposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for ComposeError {}

fn default_language() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditionSelection {
    /// `"none"`, `"explicit"`, or `"default"`.
    pub mode: String,
    #[serde(rename = "use", default)]
    pub r#use: Vec<String>,
}

impl Default for EditionSelection {
    fn default() -> Self {
        Self {
            mode: "none".to_string(),
            r#use: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub enum ClockPolicy {
    Fixed { epoch: u64 },
    Realtime,
}

impl Default for ClockPolicy {
    fn default() -> Self {
        Self::Fixed {
            epoch: 1_750_000_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposeRequest {
    pub roots: Vec<String>,
    pub release: String,
    #[serde(default)]
    pub editions: EditionSelection,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub clock: ClockPolicy,
    #[serde(default, rename = "allowCI")]
    pub allow_ci: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEntryRow {
    pub rid: u32,
    pub kind: String,
    pub url: Option<String>,
    pub version: Option<String>,
    pub supplements: Option<String>,
    pub content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphEdgeRow {
    pub rid: u32,
    pub seq: u32,
    pub kind: String,
    pub target: String,
    pub path: String,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafGraphInput {
    pub entries: Vec<GraphEntryRow>,
    pub edges: Vec<GraphEdgeRow>,
    /// Optional sorted `[[dep_id, dep_ver]]` from `manifest.package_json` (embedded in `compose_graph`
    /// part 0 and cross-checked against registry `deps` to reject disagreement).
    pub deps: Option<Vec<[String; 2]>>,
    /// True if `manifest.package_json` declares `"type": "fhir.examples"`.
    pub is_examples: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphNeed {
    pub file_sha: String,
    pub desc_sha: String,
    pub compose_graph_spans: Vec<[u64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "step", content = "items", rename_all = "camelCase")]
pub enum ComposeStep {
    NeedDescriptors(Vec<String>),
    NeedGraphs(Vec<GraphNeed>),
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposeOutput {
    pub lock: PackLock,
    pub lock_json: String,
    pub lock_sha: String,
    pub export_envelope_json: String,
    pub scoped_override_routes: usize,
}
