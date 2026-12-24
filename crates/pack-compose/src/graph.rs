//! Deterministic `compose_graph` table encoder/decoder (revision 1).
//!
//! Stores RID-sorted `[rid, kind, url, version, supplements, content]` entries and
//! `(rid, seq)`-sorted `[rid, seq, kind, target, path, flags]` edges in <= 1 MiB decoded
//! raw-DEFLATE JSON parts so composition never scans `entry` or `edge` B-trees.

use crate::types::{
    ComposeError, GraphEdgeRow, GraphEntryRow, LeafGraphInput, MAX_COMPOSE_EDGES,
    MAX_COMPOSE_ENTRIES_PER_LEAF, MAX_COMPOSE_GRAPH_BYTES, MAX_COMPOSE_PART_DECODE_BYTES,
    MAX_COMPOSE_PART_TARGET_BYTES,
};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

pub const COMPOSE_GRAPH_VERSION: u32 = 1;

type EntryTuple = (
    u32,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

type EdgeTuple = (u32, u32, String, String, String, u32);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GraphPartWire {
    v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deps: Option<Vec<[String; 2]>>,
    #[serde(default, skip_serializing_if = "is_false")]
    is_examples: bool,
    #[serde(default)]
    entries: Vec<EntryTuple>,
    #[serde(default)]
    edges: Vec<EdgeTuple>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn deflate_raw(bytes: &[u8]) -> Result<Vec<u8>, ComposeError> {
    let mut enc = DeflateEncoder::new(Vec::with_capacity(bytes.len() / 4 + 64), Compression::new(6));
    enc.write_all(bytes)
        .map_err(|e| ComposeError::new("GRAPH_ENCODE", format!("deflate write failed: {e}")))?;
    enc.finish()
        .map_err(|e| ComposeError::new("GRAPH_ENCODE", format!("deflate finish failed: {e}")))
}

fn inflate_raw_bounded(compressed: &[u8], max_bytes: usize) -> Result<Vec<u8>, ComposeError> {
    let dec = DeflateDecoder::new(compressed);
    let mut limited = dec.take((max_bytes as u64) + 1);
    let mut out = Vec::new();
    limited
        .read_to_end(&mut out)
        .map_err(|e| ComposeError::new("GRAPH_DECODE", format!("raw deflate decode failed: {e}")))?;
    if out.len() > max_bytes {
        return Err(ComposeError::new(
            "GRAPH_PART_TOO_LARGE",
            format!("Decoded compose_graph part exceeds limit of {max_bytes} bytes"),
        ));
    }
    Ok(out)
}

/// Encode a `LeafGraphInput` into deterministic raw-DEFLATE parts `(part_idx, plain_len, raw_deflate)`
/// split cleanly at row boundaries into `<= 1 MiB` decoded JSON per part.
pub fn encode_compose_graph_parts(
    graph: &LeafGraphInput,
) -> Result<Vec<(u32, usize, Vec<u8>)>, ComposeError> {
    if graph.entries.len() > MAX_COMPOSE_ENTRIES_PER_LEAF {
        return Err(ComposeError::new(
            "GRAPH_TOO_MANY_ENTRIES",
            format!(
                "Leaf entries {} exceed max {MAX_COMPOSE_ENTRIES_PER_LEAF}",
                graph.entries.len()
            ),
        ));
    }
    if graph.edges.len() > MAX_COMPOSE_EDGES {
        return Err(ComposeError::new(
            "GRAPH_TOO_MANY_EDGES",
            format!(
                "Leaf edges {} exceed max {MAX_COMPOSE_EDGES}",
                graph.edges.len()
            ),
        ));
    }

    // Validate strict primary-key ordering on input before encoding.
    let mut prev_rid = 0u32;
    for e in &graph.entries {
        if e.rid == 0 || e.rid <= prev_rid {
            return Err(ComposeError::new(
                "GRAPH_INVALID_ORDER",
                format!(
                    "Entries must have strictly ascending positive rid (saw {} after {prev_rid})",
                    e.rid
                ),
            ));
        }
        prev_rid = e.rid;
    }
    let mut prev_edge_key: Option<(u32, u32)> = None;
    for ed in &graph.edges {
        if ed.rid == 0 {
            return Err(ComposeError::new("GRAPH_INVALID_ORDER", "Edge rid must be > 0"));
        }
        let k = (ed.rid, ed.seq);
        if let Some(pk) = prev_edge_key {
            if k <= pk {
                return Err(ComposeError::new(
                    "GRAPH_INVALID_ORDER",
                    format!("Edges must be strictly ascending by (rid,seq): saw {k:?} after {pk:?}"),
                ));
            }
        }
        prev_edge_key = Some(k);
    }

    let mut parts_out: Vec<(u32, usize, Vec<u8>)> = Vec::new();
    let mut part_idx = 0u32;

    let mut cur_entries: Vec<EntryTuple> = Vec::new();
    let mut cur_edges: Vec<EdgeTuple> = Vec::new();
    let mut cur_deps = graph.deps.clone();
    let mut cur_is_examples = graph.is_examples;
    let mut est_bytes: usize = 64;
    if let Some(ref deps) = cur_deps {
        for d in deps {
            est_bytes += d[0].len() + d[1].len() + 12;
        }
    }

    let flush_part = |part_idx: &mut u32,
                      cur_deps: &mut Option<Vec<[String; 2]>>,
                      cur_is_examples: &mut bool,
                      cur_entries: &mut Vec<EntryTuple>,
                      cur_edges: &mut Vec<EdgeTuple>,
                      parts_out: &mut Vec<(u32, usize, Vec<u8>)>|
     -> Result<(), ComposeError> {
        let wire = GraphPartWire {
            v: COMPOSE_GRAPH_VERSION,
            deps: cur_deps.take(),
            is_examples: *cur_is_examples,
            entries: std::mem::take(cur_entries),
            edges: std::mem::take(cur_edges),
        };
        *cur_is_examples = false;
        let json_bytes = serde_json::to_vec(&wire)
            .map_err(|e| ComposeError::new("GRAPH_ENCODE", format!("serialize part: {e}")))?;
        let compressed = deflate_raw(&json_bytes)?;
        parts_out.push((*part_idx, json_bytes.len(), compressed));
        *part_idx += 1;
        Ok(())
    };

    for e in &graph.entries {
        let row_est = 32
            + e.kind.len()
            + e.url.as_ref().map_or(4, |s| s.len() + 2)
            + e.version.as_ref().map_or(4, |s| s.len() + 2)
            + e.supplements.as_ref().map_or(4, |s| s.len() + 2)
            + e.content.as_ref().map_or(4, |s| s.len() + 2);
        if (!cur_entries.is_empty() || !cur_edges.is_empty())
            && est_bytes + row_est > MAX_COMPOSE_PART_TARGET_BYTES
        {
            flush_part(
                &mut part_idx,
                &mut cur_deps,
                &mut cur_is_examples,
                &mut cur_entries,
                &mut cur_edges,
                &mut parts_out,
            )?;
            est_bytes = 64;
        }
        cur_entries.push((
            e.rid,
            e.kind.clone(),
            e.url.clone(),
            e.version.clone(),
            e.supplements.clone(),
            e.content.clone(),
        ));
        est_bytes += row_est;
    }

    for ed in &graph.edges {
        let row_est = 32 + ed.kind.len() + ed.target.len() + ed.path.len();
        if (!cur_entries.is_empty() || !cur_edges.is_empty())
            && est_bytes + row_est > MAX_COMPOSE_PART_TARGET_BYTES
        {
            flush_part(
                &mut part_idx,
                &mut cur_deps,
                &mut cur_is_examples,
                &mut cur_entries,
                &mut cur_edges,
                &mut parts_out,
            )?;
            est_bytes = 64;
        }
        cur_edges.push((
            ed.rid,
            ed.seq,
            ed.kind.clone(),
            ed.target.clone(),
            ed.path.clone(),
            ed.flags,
        ));
        est_bytes += row_est;
    }

    // Always emit at least part 0 (even for an empty package with 0 conformance resources).
    if parts_out.is_empty() || !cur_entries.is_empty() || !cur_edges.is_empty() || cur_deps.is_some()
    {
        flush_part(
            &mut part_idx,
            &mut cur_deps,
            &mut cur_is_examples,
            &mut cur_entries,
            &mut cur_edges,
            &mut parts_out,
        )?;
    }

    Ok(parts_out)
}

/// Decode and strictly validate `compose_graph` raw-DEFLATE parts `(part_idx, raw_deflate)`.
pub fn decode_compose_graph_parts(parts: &[(u32, &[u8])]) -> Result<LeafGraphInput, ComposeError> {
    if parts.is_empty() {
        return Err(ComposeError::new(
            "GRAPH_EMPTY",
            "compose_graph must contain at least part 0",
        ));
    }

    let mut entries = Vec::new();
    let mut edges = Vec::new();
    let mut deps: Option<Vec<[String; 2]>> = None;
    let mut is_examples = false;
    let mut total_decoded_bytes = 0usize;
    let mut prev_rid = 0u32;
    let mut prev_edge_key: Option<(u32, u32)> = None;

    for (expected_idx, &(part_num, compressed)) in parts.iter().enumerate() {
        if part_num != expected_idx as u32 {
            return Err(ComposeError::new(
                "GRAPH_PART_ORDER",
                format!("Expected compose_graph part {expected_idx}, got {part_num}"),
            ));
        }
        let plain = inflate_raw_bounded(compressed, MAX_COMPOSE_PART_DECODE_BYTES)?;
        total_decoded_bytes = total_decoded_bytes.saturating_add(plain.len());
        if total_decoded_bytes > MAX_COMPOSE_GRAPH_BYTES {
            return Err(ComposeError::new(
                "GRAPH_TOO_LARGE",
                format!(
                    "Total decoded compose_graph bytes {total_decoded_bytes} exceed max {MAX_COMPOSE_GRAPH_BYTES}"
                ),
            ));
        }

        let wire: GraphPartWire = serde_json::from_slice(&plain).map_err(|e| {
            ComposeError::new(
                "GRAPH_SCHEMA",
                format!("Invalid compose_graph JSON in part {part_num}: {e}"),
            )
        })?;
        if wire.v != COMPOSE_GRAPH_VERSION {
            return Err(ComposeError::new(
                "GRAPH_VERSION",
                format!(
                    "Unsupported compose_graph version {} in part {part_num} (expected {COMPOSE_GRAPH_VERSION})",
                    wire.v
                ),
            ));
        }
        if part_num == 0 {
            deps = wire.deps;
            is_examples = wire.is_examples;
        } else if wire.deps.is_some() || wire.is_examples {
            return Err(ComposeError::new(
                "GRAPH_SCHEMA",
                format!("Header fields deps/isExamples only allowed in part 0 (found in part {part_num})"),
            ));
        }

        if entries.len() + wire.entries.len() > MAX_COMPOSE_ENTRIES_PER_LEAF {
            return Err(ComposeError::new(
                "GRAPH_TOO_MANY_ENTRIES",
                format!("Leaf entries exceed max {MAX_COMPOSE_ENTRIES_PER_LEAF}"),
            ));
        }
        for (rid, kind, url, version, supplements, content) in wire.entries {
            if rid == 0 || rid <= prev_rid {
                return Err(ComposeError::new(
                    "GRAPH_DUPLICATE_OR_UNSORTED_RID",
                    format!("Entry rid {rid} is not strictly ascending after {prev_rid}"),
                ));
            }
            if kind.is_empty() {
                return Err(ComposeError::new(
                    "GRAPH_MALFORMED_ROW",
                    format!("Entry rid {rid} has empty kind"),
                ));
            }
            prev_rid = rid;
            entries.push(GraphEntryRow {
                rid,
                kind,
                url,
                version,
                supplements,
                content,
            });
        }

        if edges.len() + wire.edges.len() > MAX_COMPOSE_EDGES {
            return Err(ComposeError::new(
                "GRAPH_TOO_MANY_EDGES",
                format!("Leaf edges exceed max {MAX_COMPOSE_EDGES}"),
            ));
        }
        for (rid, seq, kind, target, path, flags) in wire.edges {
            if rid == 0 {
                return Err(ComposeError::new(
                    "GRAPH_MALFORMED_ROW",
                    "Edge rid must be > 0",
                ));
            }
            if kind.is_empty() {
                return Err(ComposeError::new(
                    "GRAPH_MALFORMED_ROW",
                    format!("Edge (rid={rid}, seq={seq}) has empty kind"),
                ));
            }
            let key = (rid, seq);
            if let Some(pk) = prev_edge_key {
                if key <= pk {
                    return Err(ComposeError::new(
                        "GRAPH_DUPLICATE_OR_UNSORTED_EDGE",
                        format!("Edge {key:?} is not strictly ascending after {pk:?}"),
                    ));
                }
            }
            prev_edge_key = Some(key);
            edges.push(GraphEdgeRow {
                rid,
                seq,
                kind,
                target,
                path,
                flags,
            });
        }
    }

    Ok(LeafGraphInput {
        entries,
        edges,
        deps,
        is_examples,
    })
}
