//! Resolution Algorithm rev 1 (`resolve_core`) and stepwise host-driven `ComposerSession`.
//!
//! 100% pure Rust (zero `std::fs`, zero `rusqlite`, `wasm32-unknown-unknown`-clean).

use crate::semver::{resolve_dep_version_in_snapshot, resolve_tag_in_snapshot};
use crate::types::{
    ClockPolicy, ComposeError, ComposeOutput, ComposeRequest, ComposeStep, GraphEdgeRow,
    GraphEntryRow, GraphNeed, LeafGraphInput, COMPOSER_REVISION, MAX_COMPOSE_EDGES,
    MAX_COMPOSE_SLOTS, MAX_COMPOSE_WORKLIST_STEPS,
};
use pack_trust::{
    sha256_hex, DependencyEdge, GapEntry, LeafDescriptor, LockPolicy, PackExportEnvelope, PackLock,
    RegistryEditionRow, RegistrySnapshot, ResolvedExportIdentity, RouteRow, SlotEntry,
    SupplementEdge, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, SCHEMA_LOCK, SCHEMA_PACK_EXPORT,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Always-loaded core StructureDefinition names for R4 validation context completeness.
pub const ALWAYS_LOADED_CORE_SDS: &[&str] = &[
    "Resource",
    "DomainResource",
    "Element",
    "BackboneElement",
    "Extension",
    "Meta",
    "Narrative",
    "Coding",
    "CodeableConcept",
    "Reference",
    "Identifier",
    "Quantity",
    "SimpleQuantity",
    "Age",
    "Count",
    "Distance",
    "Duration",
    "Money",
    "Period",
    "Range",
    "Ratio",
    "Attachment",
    "Annotation",
    "HumanName",
    "Address",
    "ContactPoint",
    "Timing",
    "Dosage",
    "UsageContext",
    "ContactDetail",
    "RelatedArtifact",
    "ParameterDefinition",
    "TriggerDefinition",
    "Expression",
    "Signature",
    "uri",
    "url",
    "canonical",
    "code",
    "string",
    "boolean",
    "integer",
    "decimal",
    "date",
    "dateTime",
    "instant",
    "time",
    "id",
    "oid",
    "uuid",
    "markdown",
    "base64Binary",
    "unsignedInt",
    "positiveInt",
    "xhtml",
    "Patient",
    "Observation",
    "Condition",
    "MedicationRequest",
    "Bundle",
    "OperationOutcome",
    "Parameters",
];

pub fn is_core_pkg(pkg_id: &str) -> bool {
    matches!(
        pkg_id,
        "hl7.fhir.r4.core" | "hl7.fhir.r5.core" | "hl7.fhir.r4b.core"
    )
}

pub fn is_fhirpath_system_type(url: &str) -> bool {
    url.starts_with("http://hl7.org/fhirpath/System.")
}

pub fn grammar_system_label(sys_url: &str) -> Option<&'static str> {
    match sys_url {
        "http://unitsofmeasure.org" => Some("UCUM"),
        "urn:ietf:bcp:47" => Some("BCP-47"),
        "urn:ietf:bcp:13" => Some("MIME (BCP-13)"),
        "urn:iso:std:iso:3166" => Some("ISO-3166"),
        "urn:iso:std:iso:3166:-2" => Some("ISO-3166-2"),
        "urn:iso:std:iso:4217" => Some("ISO-4217"),
        "urn:iso:std:iso:639-1" => Some("ISO-639-1"),
        "urn:iso:std:iso:639-2" => Some("ISO-639-2"),
        "urn:iso:std:iso:639-3" => Some("ISO-639-3"),
        "https://www.iana.org/time-zones" | "http://www.iana.org/time-zones" => Some("IANA-TZ"),
        "urn:ietf:rfc:3986" => Some("RFC-3986 URI"),
        "http://varnomen.hgvs.org" => Some("HGVS"),
        "http://unstats.un.org/unsd/methods/m49/m49.htm" => Some("UN-M49"),
        "https://www.usps.com/" => Some("USPS-States"),
        "http://hl7.org/fhir/sid/us-ssn" => Some("US-SSN"),
        "http://hl7.org/fhir/sid/us-npi" => Some("US-NPI"),
        _ => None,
    }
}

pub fn split_canonical(raw: &str) -> (String, Option<String>) {
    let no_frag = raw.split('#').next().unwrap_or(raw).trim();
    match no_frag.split_once('|') {
        Some((u, v)) => {
            let ver = v.trim();
            if ver.is_empty() {
                (u.trim().to_string(), None)
            } else {
                (u.trim().to_string(), Some(ver.to_string()))
            }
        }
        None => (no_frag.to_string(), None),
    }
}

/// Input package leaf for `resolve_core`.
#[derive(Debug, Clone)]
pub struct CoreLeafInput {
    pub coord: (String, String),
    pub descriptor_sha: String,
    pub signer_key_id: String,
    pub desc: LeafDescriptor,
    pub is_root: bool,
    pub depth: usize,
    pub graph: LeafGraphInput,
}

/// Input companion terminology edition for `resolve_core`.
#[derive(Debug, Clone)]
pub struct CoreEditionSlotInput {
    pub descriptor_sha: String,
    pub signer_key_id: String,
    pub desc: LeafDescriptor,
}

/// Pure input to `resolve_core` (shared by both `ComposerSession` and `pack-builder compose`).
#[derive(Debug, Clone)]
pub struct CoreResolveInput {
    pub ordered_root_coords: Vec<(String, String)>,
    pub leaves: Vec<CoreLeafInput>,
    pub raw_dep_edges: Vec<((String, String), String, (String, String))>,
    pub editions: Vec<CoreEditionSlotInput>,
    pub engine_sha: String,
    pub release: String,
    pub channel: String,
    pub sequence: u64,
    pub issued_at: u64,
    pub expires_at: u64,
    pub registry_epoch: String,
    pub language: String,
}

/// Pure output from `resolve_core`.
#[derive(Debug, Clone)]
pub struct CoreResolveOutput {
    pub lock: PackLock,
    pub coord_to_slot: HashMap<(String, String), u32>,
    pub scoped_override_routes: usize,
}

struct IndexedLeaf<'a> {
    input: &'a CoreLeafInput,
    is_core: bool,
    entries_by_rid: Vec<Option<&'a GraphEntryRow>>,
    /// `(kind, url) -> Vec<(rid, Option<version>, Option<content>)>` in ascending RID order
    by_url: HashMap<(&'a str, &'a str), Vec<(u32, Option<&'a str>, Option<&'a str>)>>,
    /// `edges_range[rid] = (start, end)` slice bounds into `input.graph.edges`
    edges_range: Vec<(usize, usize)>,
    supplement_rids: Vec<(u32, &'a str)>,
}

impl<'a> IndexedLeaf<'a> {
    #[inline]
    fn get_entry(&self, rid: u32) -> Option<&'a GraphEntryRow> {
        self.entries_by_rid.get(rid as usize).and_then(|o| *o)
    }

    #[inline]
    fn get_edges(&self, rid: u32) -> &'a [GraphEdgeRow] {
        if let Some(&(s, e)) = self.edges_range.get(rid as usize) {
            &self.input.graph.edges[s..e]
        } else {
            &[]
        }
    }
}

/// Execute Resolution Algorithm rev 1 deterministically over pre-collected leaves and editions.
pub fn resolve_core(input: &CoreResolveInput) -> Result<CoreResolveOutput, ComposeError> {
    resolve_with_directory(input, |_, _| {})
}

fn resolve_with_directory(
    input: &CoreResolveInput,
    mut visit: impl FnMut(u32, &GraphEntryRow),
) -> Result<CoreResolveOutput, ComposeError> {
    if input.ordered_root_coords.is_empty() {
        return Err(ComposeError::new(
            "EMPTY_ROOTS",
            "Composition requires at least one root package",
        ));
    }
    let total_slots = input.leaves.len() + input.editions.len();
    if total_slots == 0 || total_slots > MAX_COMPOSE_SLOTS {
        return Err(ComposeError::new(
            "SLOT_LIMIT_EXCEEDED",
            format!("Total slots {total_slots} exceeds limit 1..={MAX_COMPOSE_SLOTS}"),
        ));
    }

    // Deduplicate ordered roots preserving first occurrence.
    let mut ordered_root_coords: Vec<(String, String)> = Vec::with_capacity(input.ordered_root_coords.len());
    let mut seen_roots = BTreeSet::new();
    for c in &input.ordered_root_coords {
        if seen_roots.insert(c.clone()) {
            ordered_root_coords.push(c.clone());
        }
    }

    let root_order_map: HashMap<(String, String), usize> = ordered_root_coords
        .iter()
        .enumerate()
        .map(|(i, c)| (c.clone(), i))
        .collect();

    // 1. Deterministic slot ordering (Resolution Algorithm rev 1 step 3):
    //    core first -> non-root dependencies (deepest BFS distance first) -> roots (reverse request priority)
    //    -> bytewise (id, version) tie-break.
    let mut leaf_refs: Vec<&CoreLeafInput> = input.leaves.iter().collect();
    leaf_refs.sort_by(|a, b| {
        let key_of = |item: &CoreLeafInput| {
            if is_core_pkg(&item.coord.0) {
                (0u8, 0isize, 0usize)
            } else if item.is_root {
                let ridx = root_order_map.get(&item.coord).copied().unwrap_or(999);
                (2u8, -(ridx as isize), 0usize)
            } else {
                (1u8, -(item.depth as isize), 0usize)
            }
        };
        key_of(a)
            .cmp(&key_of(b))
            .then_with(|| a.coord.0.cmp(&b.coord.0))
            .then_with(|| a.coord.1.cmp(&b.coord.1))
    });

    // Reject conflicting digests for the same (id, version) coordinate and enforce edge count cap.
    let mut total_edges = 0usize;
    let mut coord_to_slot: HashMap<(String, String), u32> = HashMap::new();
    let mut leaves: BTreeMap<u32, IndexedLeaf<'_>> = BTreeMap::new();

    for (idx, leaf_in) in leaf_refs.into_iter().enumerate() {
        let slot = (idx + 1) as u32;
        if coord_to_slot.insert(leaf_in.coord.clone(), slot).is_some() {
            return Err(ComposeError::new(
                "DUPLICATE_COORDINATE",
                format!(
                    "Duplicate package coordinate {}#{}",
                    leaf_in.coord.0, leaf_in.coord.1
                ),
            ));
        }
        total_edges = total_edges.saturating_add(leaf_in.graph.edges.len());
        if total_edges > MAX_COMPOSE_EDGES {
            return Err(ComposeError::new(
                "EDGE_LIMIT_EXCEEDED",
                format!("Total graph edges {total_edges} exceed limit {MAX_COMPOSE_EDGES}"),
            ));
        }

        let max_rid = leaf_in
            .graph
            .entries
            .last()
            .map(|e| e.rid)
            .unwrap_or(0) as usize;
        let mut entries_by_rid: Vec<Option<&GraphEntryRow>> = vec![None; max_rid + 1];
        let mut by_url: HashMap<(&str, &str), Vec<(u32, Option<&str>, Option<&str>)>> =
            HashMap::with_capacity(leaf_in.graph.entries.len());
        let mut supplement_rids = Vec::new();
        for e in &leaf_in.graph.entries {
            if e.kind == "CodeSystem" {
                if let Some(ref sup) = e.supplements {
                    supplement_rids.push((e.rid, sup.as_str()));
                }
            }
            if let Some(ref u) = e.url {
                by_url
                    .entry((e.kind.as_str(), u.as_str()))
                    .or_default()
                    .push((e.rid, e.version.as_deref(), e.content.as_deref()));
            }
            if (e.rid as usize) < entries_by_rid.len() {
                entries_by_rid[e.rid as usize] = Some(e);
            }
        }

        let mut edges_range: Vec<(usize, usize)> = vec![(0, 0); max_rid + 1];
        let mut idx_e = 0usize;
        let all_edges = &leaf_in.graph.edges;
        while idx_e < all_edges.len() {
            let rid = all_edges[idx_e].rid as usize;
            let start = idx_e;
            while idx_e < all_edges.len() && all_edges[idx_e].rid as usize == rid {
                idx_e += 1;
            }
            if rid < edges_range.len() {
                edges_range[rid] = (start, idx_e);
            }
        }

        leaves.insert(
            slot,
            IndexedLeaf {
                input: leaf_in,
                is_core: is_core_pkg(&leaf_in.coord.0),
                entries_by_rid,
                by_url,
                edges_range,
                supplement_rids,
            },
        );
    }

    // 2. Append edition slots.
    let mut edition_slots: Vec<(u32, &CoreEditionSlotInput)> = Vec::new();
    let mut edition_systems: BTreeSet<String> = BTreeSet::new();
    let mut system_defaults: Vec<(String, String, u32)> = Vec::new();
    let mut next_slot = (leaves.len() + 1) as u32;
    for ed in &input.editions {
        if ed.desc.format != FORMAT_TX_EDITION {
            return Err(ComposeError::new(
                "INVALID_EDITION_FORMAT",
                format!(
                    "Edition descriptor {} has format '{}', expected '{FORMAT_TX_EDITION}'",
                    ed.descriptor_sha, ed.desc.format
                ),
            ));
        }
        let slot = next_slot;
        next_slot += 1;
        edition_systems.insert(ed.desc.identity[0].clone());
        system_defaults.push((ed.desc.identity[0].clone(), ed.desc.identity[1].clone(), slot));
        edition_slots.push((slot, ed));
    }

    let mut root_slots: Vec<u32> = Vec::with_capacity(ordered_root_coords.len());
    for c in &ordered_root_coords {
        let &s = coord_to_slot.get(c).ok_or_else(|| {
            ComposeError::new(
                "MISSING_ROOT_SLOT",
                format!("Root package {}#{} not present in resolved leaves", c.0, c.1),
            )
        })?;
        root_slots.push(s);
    }

    // 3. Build deduplicated sorted dependency edges & per-slot BFS search orders.
    let mut dep_edges_set: BTreeSet<(u32, String, u32)> = BTreeSet::new();
    let mut adj_deps: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (from_c, req, to_c) in &input.raw_dep_edges {
        if let (Some(&fs), Some(&ts)) = (coord_to_slot.get(from_c), coord_to_slot.get(to_c)) {
            dep_edges_set.insert((fs, req.clone(), ts));
            let v = adj_deps.entry(fs).or_default();
            if !v.contains(&ts) {
                v.push(ts);
            }
        }
    }
    let dependencies: Vec<DependencyEdge> = dep_edges_set
        .into_iter()
        .map(|(from_slot, requested, to_slot)| DependencyEdge {
            from_slot,
            requested,
            to_slot,
        })
        .collect();

    let mut scope_order: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &slot in leaves.keys() {
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        let mut q = VecDeque::new();
        q.push_back(slot);
        seen.insert(slot);
        while let Some(cur) = q.pop_front() {
            order.push(cur);
            if let Some(deps) = adj_deps.get(&cur) {
                for &d in deps {
                    if seen.insert(d) {
                        q.push_back(d);
                    }
                }
            }
        }
        scope_order.insert(slot, order);
    }

    let mut default_order: Vec<u32> = Vec::new();
    {
        let mut seen = BTreeSet::new();
        for &rslot in &root_slots {
            for &s in &scope_order[&rslot] {
                if seen.insert(s) {
                    default_order.push(s);
                }
            }
        }
        for &s in leaves.keys() {
            if seen.insert(s) {
                default_order.push(s);
            }
        }
    }

    let resolve_in_order = |order: &[u32],
                            kind: &str,
                            url: &str,
                            req_ver: Option<&str>|
     -> Option<(u32, u32)> {
        let mut fallback_incomplete: Option<(u32, u32)> = None;
        for &s in order {
            let leaf = &leaves[&s];
            let Some(cands) = leaf.by_url.get(&(kind, url)) else {
                continue;
            };
            for &(rid, ver, content) in cands {
                if let Some(rv) = req_ver {
                    if ver != Some(rv) {
                        continue;
                    }
                }
                if kind == "CodeSystem" && content != Some("complete") {
                    if fallback_incomplete.is_none() {
                        fallback_incomplete = Some((s, rid));
                    }
                    continue;
                }
                return Some((s, rid));
            }
        }
        fallback_incomplete
    };

    let resolve_scoped = |scope: u32,
                          kind: &str,
                          url: &str,
                          req_ver: Option<&str>|
     -> Option<(u32, u32)> {
        let local = scope_order.get(&scope).map(Vec::as_slice).unwrap_or(&[]);
        let winner = resolve_in_order(local, kind, url, req_ver)
            .or_else(|| resolve_in_order(&default_order, kind, url, req_ver))?;
        // Only replace R4's legacy copy of a THO-owned system. A pin,
        // root override, supplement or incomplete THO stub cannot redirect it.
        let leaf = &leaves[&winner.0];
        if kind == "CodeSystem" && req_ver.is_none()
            && url.starts_with("http://terminology.hl7.org/CodeSystem/")
            && leaf.input.coord.0 == "hl7.fhir.r4.core" && !leaf.input.is_root
        {
            for slot in local.iter().chain(&default_order) {
                let candidate = &leaves[slot];
                if candidate.input.coord.0 == "hl7.terminology.r4" {
                    if let Some(rows) = candidate.by_url.get(&(kind, url)) {
                        if let Some((rid, _, _)) = rows.iter().find(|r| r.2 == Some("complete")) {
                            return Some((*slot, *rid));
                        }
                    }
                }
            }
        }
        Some(winner)
    };

    // 4. Scoped fixed-point worklist traversal (Resolution Algorithm rev 1 steps 5–6).
    let mut selected: BTreeMap<u32, BTreeSet<u32>> =
        leaves.keys().map(|&s| (s, BTreeSet::new())).collect();
    let mut worklist: VecDeque<(u32, u32)> = VecDeque::new();
    let mut observed_scoped_resolutions: BTreeMap<(u32, String, String, Option<String>), (u32, u32)> =
        BTreeMap::new();
    let mut supplements_set: BTreeSet<(u32, u32, u32, u32)> = BTreeSet::new();
    let mut gaps_set: BTreeSet<(u32, u32, String, String, String)> = BTreeSet::new();

    let enqueue = |slot: u32,
                   rid: u32,
                   selected: &mut BTreeMap<u32, BTreeSet<u32>>,
                   worklist: &mut VecDeque<(u32, u32)>| {
        if selected.get_mut(&slot).unwrap().insert(rid) {
            worklist.push_back((slot, rid));
        }
    };

    // Seed 1: all StructureDefinitions, ValueSets, CodeSystems, ImplementationGuides in every root slot
    for &rslot in &root_slots {
        let leaf = &leaves[&rslot];
        let mut rids: Vec<u32> = leaf
            .input
            .graph
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.kind.as_str(),
                    "StructureDefinition" | "ValueSet" | "CodeSystem" | "ImplementationGuide"
                )
            })
            .map(|e| e.rid)
            .collect();
        rids.sort_unstable();
        for rid in rids {
            enqueue(rslot, rid, &mut selected, &mut worklist);
        }
    }

    // Seed 2: always-loaded core SDs
    for &name in ALWAYS_LOADED_CORE_SDS {
        let url = format!("http://hl7.org/fhir/StructureDefinition/{name}");
        if let Some((s, r)) = resolve_scoped(0, "StructureDefinition", &url, None) {
            enqueue(s, r, &mut selected, &mut worklist);
        }
    }

    // Pre-collect all supplements across all slots in deterministic slot order
    let mut all_supplements: Vec<(u32, u32, &str)> = Vec::new();
    for (&slot, leaf) in &leaves {
        for &(rid, target_raw) in &leaf.supplement_rids {
            all_supplements.push((slot, rid, target_raw));
        }
    }

    let mut steps = 0usize;
    while let Some((cur_slot, cur_rid)) = worklist.pop_front() {
        steps += 1;
        if steps > MAX_COMPOSE_WORKLIST_STEPS {
            return Err(ComposeError::new(
                "WORKLIST_LIMIT_EXCEEDED",
                format!("Worklist traversal exceeded limit {MAX_COMPOSE_WORKLIST_STEPS}"),
            ));
        }

        if let Some(meta) = leaves[&cur_slot].get_entry(cur_rid) {
            if meta.kind == "CodeSystem" && meta.supplements.is_none() {
                if let Some(ref cs_url) = meta.url {
                    for &(sup_slot, sup_rid, sup_target_raw) in &all_supplements {
                        let (sup_url, sup_ver) = split_canonical(sup_target_raw);
                        if &sup_url == cs_url && (sup_ver.is_none() || sup_ver == meta.version) {
                            enqueue(sup_slot, sup_rid, &mut selected, &mut worklist);
                            supplements_set.insert((cur_slot, cur_rid, sup_slot, sup_rid));
                        }
                    }
                }
            }
        }

        let node_edges = leaves[&cur_slot].get_edges(cur_rid);
        if node_edges.is_empty() {
            continue;
        }

        for ed in node_edges {
            if ed.kind == "listedClause" {
                continue;
            }
            if ed.kind == "dynamic" {
                gaps_set.insert((
                    cur_slot,
                    cur_rid,
                    ed.path.clone(),
                    ed.target.clone(),
                    "dynamic-fhirpath".to_string(),
                ));
                continue;
            }

            let target_kind = match ed.kind.as_str() {
                "base" | "type" | "target" | "contentRef" | "extension" | "global" => {
                    "StructureDefinition"
                }
                "binding" | "additional" | "memberOf" | "include" | "exclude" => "ValueSet",
                "system" | "fixed" | "pattern" | "supplement" => "CodeSystem",
                _ => continue,
            };

            let (url, req_ver) = split_canonical(&ed.target);
            if url.is_empty() {
                continue;
            }
            if target_kind == "StructureDefinition" && is_fhirpath_system_type(&url) {
                continue;
            }

            if let Some((w_slot, w_rid)) =
                resolve_scoped(cur_slot, target_kind, &url, req_ver.as_deref())
            {
                enqueue(w_slot, w_rid, &mut selected, &mut worklist);
                observed_scoped_resolutions.insert(
                    (cur_slot, target_kind.to_string(), url.clone(), req_ver.clone()),
                    (w_slot, w_rid),
                );
                if ed.kind == "supplement" {
                    supplements_set.insert((w_slot, w_rid, cur_slot, cur_rid));
                }
            } else {
                // The validator's registry resolves a prerelease via its
                // published version. Retain the row and its dependencies, but
                // never manufacture a route claiming it has the requested pin.
                if target_kind == "StructureDefinition" {
                    let stable = req_ver.as_deref()
                        .and_then(|v| v.split_once('-'))
                        .filter(|(base, suffix)| !suffix.is_empty() && crate::semver::is_valid_semver_stable(base))
                        .and_then(|(base, _)| resolve_scoped(cur_slot, target_kind, &url, Some(base)));
                    if let Some((slot, rid)) = stable {
                        enqueue(slot, rid, &mut selected, &mut worklist);
                        continue;
                    }
                }
                let is_covered_system = target_kind == "CodeSystem"
                    && (grammar_system_label(&url).is_some() || edition_systems.contains(&url));
                if !is_covered_system {
                    let reason = if target_kind == "CodeSystem" {
                        "external-terminology"
                    } else {
                        "unresolved"
                    };
                    gaps_set.insert((
                        cur_slot,
                        cur_rid,
                        ed.path.clone(),
                        ed.target.clone(),
                        reason.to_string(),
                    ));
                }
            }
        }
    }

    // 5. Project minimal scoped routes (Resolution Algorithm rev 1 step 7).
    let mut routes_map: BTreeMap<(u32, String, String, Option<String>), (u32, u32)> =
        BTreeMap::new();
    let mut selected_unversioned_counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    let mut selected_versioned_keys: BTreeSet<(&str, &str, &str)> = BTreeSet::new();

    for (&slot, rids) in &selected {
        let leaf = &leaves[&slot];
        for &rid in rids {
            if let Some(meta) = leaf.get_entry(rid) {
                if let Some(ref url) = meta.url {
                    *selected_unversioned_counts
                        .entry((meta.kind.as_str(), url.as_str()))
                        .or_insert(0) += 1;
                    if let Some(ref ver) = meta.version {
                        selected_versioned_keys.insert((
                            meta.kind.as_str(),
                            url.as_str(),
                            ver.as_str(),
                        ));
                    }
                }
            }
        }
    }

    // An explicit pin may have selected the historical copy too. Project
    // the same unversioned winner that the worklist saw, if it is selected.
    let unversioned = |scope, order: &[u32], kind: &str, url: &str| {
        if kind == "CodeSystem" && url.starts_with("http://terminology.hl7.org/CodeSystem/") {
            if let Some(winner) = resolve_scoped(scope, kind, url, None)
                .filter(|(slot, rid)| selected[slot].contains(rid))
            {
                return Some(winner);
            }
        }
        resolve_selected_in_order(&leaves, &selected, order, kind, url, None)
    };
    for &(kind, url) in selected_unversioned_counts.keys() {
        if let Some((w_slot, w_rid)) = unversioned(0, &default_order, kind, url) {
            routes_map.insert((0, kind.to_string(), url.to_string(), None), (w_slot, w_rid));
        }
    }

    for &(kind, url, ver) in &selected_versioned_keys {
        if let Some((w_slot, w_rid)) =
            resolve_selected_in_order(&leaves, &selected, &default_order, kind, url, Some(ver))
        {
            routes_map.insert(
                (0, kind.to_string(), url.to_string(), Some(ver.to_string())),
                (w_slot, w_rid),
            );
        }
    }

    let mut scoped_override_routes = 0usize;
    for ((scope, kind, url, req_ver), &(w_slot, w_rid)) in &observed_scoped_resolutions {
        if *scope == 0 {
            continue;
        }
        let default_winner = routes_map
            .get(&(0, kind.clone(), url.clone(), req_ver.clone()))
            .copied();
        if default_winner != Some((w_slot, w_rid)) {
            routes_map.insert(
                (*scope, kind.clone(), url.clone(), req_ver.clone()),
                (w_slot, w_rid),
            );
            scoped_override_routes += 1;
        }
    }

    // Only colliding canonicals (count >= 2 across all selected slots) can ever resolve
    // to a different winner in another scope than default scope 0!
    let colliding_unversioned: Vec<(&str, &str)> = selected_unversioned_counts
        .iter()
        .filter(|(_, &cnt)| cnt > 1)
        .map(|(&k, _)| k)
        .collect();

    for (&scope, order) in &scope_order {
        if selected[&scope].is_empty() {
            continue;
        }
        for &(kind, url) in &colliding_unversioned {
            if let Some((w_slot, w_rid)) = unversioned(scope, order, kind, url) {
                let def = routes_map
                    .get(&(0, kind.to_string(), url.to_string(), None))
                    .copied();
                if def != Some((w_slot, w_rid)) {
                    let key = (scope, kind.to_string(), url.to_string(), None);
                    if !routes_map.contains_key(&key) {
                        routes_map.insert(key, (w_slot, w_rid));
                        scoped_override_routes += 1;
                    }
                }
            }
        }
    }

    // Preserve order within each group. Defer only historical THO copies
    // for ad-hoc lookups. Explicit scoped and pinned routes still win.
    let mut historical = Vec::new();
    for &slot in &default_order {
        let leaf = &leaves[&slot];
        for e in &leaf.input.graph.entries {
            if e.url.is_none()
                || selected[&slot].contains(&e.rid)
            {
                continue;
            }
            if !leaf.input.is_root && leaf.input.coord.0 == "hl7.fhir.r4.core"
                && e.kind == "CodeSystem"
                && e.url.as_deref().is_some_and(|u| u.starts_with("http://terminology.hl7.org/CodeSystem/"))
            {
                historical.push((slot, e));
            } else {
                visit(slot, e);
            }
        }
    }
    for (slot, e) in historical {
        visit(slot, e);
    }

    let routes: Vec<RouteRow> = routes_map
        .into_iter()
        .map(|((scope, kind, url, version), (slot, rid))| RouteRow {
            scope,
            kind,
            url,
            version,
            slot,
            rid,
        })
        .collect();

    let supplements: Vec<SupplementEdge> = supplements_set
        .into_iter()
        .map(|(base_slot, base_rid, layer_slot, layer_rid)| SupplementEdge {
            base_slot,
            base_rid,
            layer_slot,
            layer_rid,
        })
        .collect();

    let gaps: Vec<GapEntry> = gaps_set
        .into_iter()
        .map(|(scope, rid, path, target, reason)| GapEntry {
            scope,
            rid,
            path,
            target,
            reason,
        })
        .collect();

    let mut slots: Vec<SlotEntry> = Vec::with_capacity(leaves.len() + edition_slots.len());
    for (&slot, leaf) in &leaves {
        slots.push(SlotEntry {
            slot,
            descriptor_sha: leaf.input.descriptor_sha.clone(),
            signer_key_id: leaf.input.signer_key_id.clone(),
            required: true,
            master: leaf.is_core,
        });
    }
    for (slot, ed) in &edition_slots {
        slots.push(SlotEntry {
            slot: *slot,
            descriptor_sha: ed.descriptor_sha.clone(),
            signer_key_id: ed.signer_key_id.clone(),
            required: false,
            master: false,
        });
    }

    let lang = if input.language.is_empty() {
        "en".to_string()
    } else {
        input.language.clone()
    };
    let lock = PackLock {
        schema: SCHEMA_LOCK.into(),
        abi: 3,
        engine_sha: input.engine_sha.clone(),
        release: input.release.clone(),
        channel: input.channel.clone(),
        sequence: input.sequence,
        issued_at: input.issued_at,
        expires_at: input.expires_at,
        roots: root_slots,
        slots,
        dependencies,
        routes,
        supplements,
        policy: LockPolicy {
            language: lang.clone(),
            timezone: "UTC".into(),
            strict: true,
            registry_epoch: input.registry_epoch.clone(),
            system_defaults,
            parameters: vec![("displayLanguage".into(), lang)],
        },
        gaps,
    };

    Ok(CoreResolveOutput {
        lock,
        coord_to_slot,
        scoped_override_routes,
    })
}

fn resolve_selected_in_order(
    leaves: &BTreeMap<u32, IndexedLeaf<'_>>,
    selected: &BTreeMap<u32, BTreeSet<u32>>,
    order: &[u32],
    kind: &str,
    url: &str,
    req_ver: Option<&str>,
) -> Option<(u32, u32)> {
    let mut fallback_incomplete: Option<(u32, u32)> = None;
    for &s in order {
        let leaf = &leaves[&s];
        let sel = &selected[&s];
        let Some(cands) = leaf.by_url.get(&(kind, url)) else {
            continue;
        };
        for &(rid, ver, content) in cands {
            if !sel.contains(&rid) {
                continue;
            }
            if let Some(rv) = req_ver {
                if ver != Some(rv) {
                    continue;
                }
            }
            if kind == "CodeSystem" && content != Some("complete") {
                if fallback_incomplete.is_none() {
                    fallback_incomplete = Some((s, rid));
                }
                continue;
            }
            return Some((s, rid));
        }
    }
    fallback_incomplete
}

// --- Stepwise Host-Driven ComposerSession (for WASM & CLI) ---

#[derive(Debug, Clone)]
struct PlannedPkg {
    coord: (String, String),
    is_root: bool,
    depth: usize,
    desc_sha: String,
    file_sha: String,
    file_size: Option<u64>,
    compose_graph_spans: Vec<[u64; 2]>,
    registry_deps: Vec<[String; 2]>,
}

#[derive(Debug, Clone)]
struct PlannedEdition {
    row: RegistryEditionRow,
}

/// Stepwise host-driven composer state machine.
///
/// 1. `ComposerSession::begin(snapshot, snapshot_sha, engine_sha, request)`
/// 2. Repeatedly feed descriptors via `provide_descriptor(desc_sha, desc, signer_key_id)`
/// 3. Feed graphs via `provide_graph(file_sha, graph)`
/// 4. Call `finish()` to produce deterministic `ComposeOutput` (`PackLock` + `PackExportEnvelope`).
pub struct ComposerSession {
    snapshot: RegistrySnapshot,
    snapshot_sha: String,
    engine_sha: String,
    request: ComposeRequest,
    ordered_root_coords: Vec<(String, String)>,
    planned_pkgs: BTreeMap<(String, String), PlannedPkg>,
    planned_editions: Vec<PlannedEdition>,
    raw_dep_edges: Vec<((String, String), String, (String, String))>,
    /// `desc_sha -> (LeafDescriptor, signer_key_id)`
    descriptors: BTreeMap<String, (LeafDescriptor, String)>,
    /// `file_sha -> LeafGraphInput`
    graphs: BTreeMap<String, LeafGraphInput>,
}

impl ComposerSession {
    /// Start a new composition session against an already-verified `RegistrySnapshot`.
    pub fn begin(
        snapshot: RegistrySnapshot,
        snapshot_sha: String,
        engine_sha: String,
        request: ComposeRequest,
    ) -> Result<(Self, ComposeStep), ComposeError> {
        if request.roots.is_empty() {
            return Err(ComposeError::new(
                "EMPTY_ROOTS",
                "ComposeRequest.roots cannot be empty",
            ));
        }
        if request.release.is_empty() {
            return Err(ComposeError::new(
                "INVALID_RELEASE",
                "ComposeRequest.release cannot be empty",
            ));
        }

        // 1. Resolve roots & BFS-expand dependencies using the frozen snapshot.
        let mut ordered_root_coords: Vec<(String, String)> = Vec::new();
        let mut seen_roots = BTreeSet::new();
        let mut queue: VecDeque<(String, String, bool, usize)> = VecDeque::new();

        for raw_root in &request.roots {
            let (pkg_id, spec) = raw_root.split_once('#').ok_or_else(|| {
                ComposeError::new(
                    "INVALID_ROOT",
                    format!("Root must be 'pkg#version|latest|current|X.Y.x', got '{raw_root}'"),
                )
            })?;
            let (_, vrow) = resolve_tag_in_snapshot(
                &snapshot,
                pkg_id,
                spec,
                &request.release,
                request.allow_ci,
            )?;
            let coord = (pkg_id.to_string(), vrow.version.clone());
            if seen_roots.insert(coord.clone()) {
                ordered_root_coords.push(coord.clone());
                queue.push_back((coord.0, coord.1, true, 0));
            }
        }

        let mut planned_pkgs: BTreeMap<(String, String), PlannedPkg> = BTreeMap::new();
        let mut raw_dep_edges: Vec<((String, String), String, (String, String))> = Vec::new();

        // Java loads THO 6.2.0 for R4. Only add this non-root fallback
        // after draining the explicit closure (including duplicate edges).
        // Never invent a manifest edge or consult another snapshot.
        let mut ambient_checked = false;
        while let Some((id, ver, is_root, depth)) = queue.pop_front().or_else(|| {
            if std::mem::replace(&mut ambient_checked, true)
                || request.release != "R4"
                || !planned_pkgs.contains_key(&("hl7.fhir.r4.core".into(), "4.0.1".into()))
                || planned_pkgs.keys().any(|(pkg, _)| pkg == "hl7.terminology.r4")
            {
                return None;
            }
            resolve_tag_in_snapshot(&snapshot, "hl7.terminology.r4", "6.2.0", "R4", false).ok()?;
            Some(("hl7.terminology.r4".into(), "6.2.0".into(), false, 1))
        }) {
            let key = (id.clone(), ver.clone());
            if let Some(existing) = planned_pkgs.get_mut(&key) {
                if is_root {
                    existing.is_root = true;
                }
                if depth < existing.depth {
                    existing.depth = depth;
                }
                continue;
            }
            let (_, vrow) =
                resolve_tag_in_snapshot(&snapshot, &id, &ver, &request.release, request.allow_ci)?;
            let desc_sha = vrow.desc_sha.clone().ok_or_else(|| {
                ComposeError::new("PACKAGE_UNAVAILABLE", format!("Missing descSha for {id}#{ver}"))
            })?;
            let file_sha = vrow.file_sha.clone().ok_or_else(|| {
                ComposeError::new("PACKAGE_UNAVAILABLE", format!("Missing fileSha for {id}#{ver}"))
            })?;

            let mut reg_deps = vrow.deps.clone();
            reg_deps.sort();

            for [raw_dep_id, raw_dep_ver] in &reg_deps {
                if raw_dep_id.ends_with(".examples") {
                    continue;
                }
                let (dep_id, _, dep_vrow) = resolve_dep_version_in_snapshot(
                    &snapshot,
                    raw_dep_id,
                    raw_dep_ver,
                    &request.release,
                    request.allow_ci,
                )?;
                let dep_coord = (dep_id.clone(), dep_vrow.version.clone());
                raw_dep_edges.push((
                    key.clone(),
                    format!("{raw_dep_id}#{raw_dep_ver}"),
                    dep_coord.clone(),
                ));
                if !planned_pkgs.contains_key(&dep_coord) {
                    queue.push_back((dep_coord.0, dep_coord.1, false, depth + 1));
                }
            }

            planned_pkgs.insert(
                key.clone(),
                PlannedPkg {
                    coord: key,
                    is_root,
                    depth,
                    desc_sha,
                    file_sha,
                    file_size: vrow.file_size,
                    compose_graph_spans: vrow.compose_graph_spans.clone(),
                    registry_deps: reg_deps,
                },
            );
            if planned_pkgs.len() > MAX_COMPOSE_SLOTS {
                return Err(ComposeError::new(
                    "SLOT_LIMIT_EXCEEDED",
                    format!("Resolved package closure exceeds max slots {MAX_COMPOSE_SLOTS}"),
                ));
            }
        }

        // 2. Resolve selected companion editions according to EditionSelection policy.
        let planned_editions = select_editions(&snapshot, &request)?;
        let session = Self {
            snapshot,
            snapshot_sha,
            engine_sha,
            request,
            ordered_root_coords,
            planned_pkgs,
            planned_editions,
            raw_dep_edges,
            descriptors: BTreeMap::new(),
            graphs: BTreeMap::new(),
        };
        if session.planned_pkgs.len() + session.planned_editions.len() + session.ambient().count()
            > MAX_COMPOSE_SLOTS
        {
            return Err(ComposeError::new(
                "SLOT_LIMIT_EXCEEDED",
                "Too many package and edition slots",
            ));
        }
        let step = session.next_step();
        Ok((session, step))
    }

    /// Compute the next bounded batch of descriptors or graphs needed from the host.
    fn ambient(&self) -> impl Iterator<Item = &pack_trust::types::AmbientLeaf> {
        self.snapshot
            .ambient_tx
            .iter()
            .filter(|_| self.request.release == "R4")
            .flat_map(|tx| &tx.leaves)
            .filter(|l| {
                !self
                    .planned_pkgs
                    .contains_key(&(l.identity[0].clone(), l.identity[1].clone()))
            })
    }

    pub fn next_step(&self) -> ComposeStep {
        let mut needed_descs: BTreeSet<String> = BTreeSet::new();
        for p in self.planned_pkgs.values() {
            if !self.descriptors.contains_key(&p.desc_sha) {
                needed_descs.insert(p.desc_sha.clone());
            }
        }
        for e in &self.planned_editions {
            if !self.descriptors.contains_key(&e.row.desc_sha) {
                needed_descs.insert(e.row.desc_sha.clone());
            }
        }
        for leaf in self.ambient() {
            if !self.descriptors.contains_key(&leaf.desc_sha){needed_descs.insert(leaf.desc_sha.clone());}
        }
        if !needed_descs.is_empty() {
            return ComposeStep::NeedDescriptors(needed_descs.into_iter().collect());
        }

        let mut needed_graphs: Vec<GraphNeed> = Vec::new();
        let mut seen_files: BTreeSet<String> = BTreeSet::new();
        for p in self.planned_pkgs.values() {
            if !self.graphs.contains_key(&p.file_sha) && seen_files.insert(p.file_sha.clone()) {
                needed_graphs.push(GraphNeed {
                    file_sha: p.file_sha.clone(),
                    desc_sha: p.desc_sha.clone(),
                    compose_graph_spans: p.compose_graph_spans.clone(),
                });
            }
        }
        if !needed_graphs.is_empty() {
            needed_graphs.sort_by(|a, b| a.file_sha.cmp(&b.file_sha));
            return ComposeStep::NeedGraphs(needed_graphs);
        }

        ComposeStep::Ready
    }

    /// Provide a verified `LeafDescriptor` (and its verified `signer_key_id`) for `desc_sha`.
    /// Cross-checks descriptor identity, format, release, fileSha, and byte length against the
    /// frozen registry row — rejecting any disagreement immediately.
    pub fn provide_descriptor(
        &mut self,
        desc_sha: &str,
        desc: LeafDescriptor,
        signer_key_id: String,
    ) -> Result<ComposeStep, ComposeError> {
        let mut matched_any = false;
        for p in self.planned_pkgs.values() {
            if p.desc_sha == desc_sha {
                matched_any = true;
                if desc.format != FORMAT_PKG_LEAF {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Descriptor {desc_sha} format '{}' != expected '{FORMAT_PKG_LEAF}'",
                            desc.format
                        ),
                    ));
                }
                if desc.identity[0] != p.coord.0 || desc.identity[1] != p.coord.1 {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Descriptor {desc_sha} identity {}#{} != registry {}#{}",
                            desc.identity[0], desc.identity[1], p.coord.0, p.coord.1
                        ),
                    ));
                }
                if desc.release != self.request.release {
                    return Err(ComposeError::new(
                        "RELEASE_MISMATCH",
                        format!(
                            "Descriptor {desc_sha} release '{}' != requested '{}'",
                            desc.release, self.request.release
                        ),
                    ));
                }
                if desc.file_sha != p.file_sha {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Descriptor {desc_sha} fileSha {} != registry fileSha {}",
                            desc.file_sha, p.file_sha
                        ),
                    ));
                }
                if let Some(sz) = p.file_size {
                    if desc.bytes != sz {
                        return Err(ComposeError::new(
                            "DESCRIPTOR_MISMATCH",
                            format!(
                                "Descriptor {desc_sha} bytes {} != registry fileSize {sz}",
                                desc.bytes
                            ),
                        ));
                    }
                }
            }
        }
        for e in &self.planned_editions {
            if e.row.desc_sha == desc_sha {
                matched_any = true;
                if desc.format != FORMAT_TX_EDITION {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Edition descriptor {desc_sha} format '{}' != '{FORMAT_TX_EDITION}'",
                            desc.format
                        ),
                    ));
                }
                if desc.identity[0] != e.row.system || desc.identity[1] != e.row.version {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Edition descriptor {desc_sha} identity {:?} != registry [{}, {}]",
                            desc.identity, e.row.system, e.row.version
                        ),
                    ));
                }
                if desc.file_sha != e.row.file_sha || desc.bytes != e.row.file_size {
                    return Err(ComposeError::new(
                        "DESCRIPTOR_MISMATCH",
                        format!(
                            "Edition descriptor {desc_sha} fileSha/bytes disagree with registry"
                        ),
                    ));
                }
            }
        }
        if let Some(leaf) = self.ambient().find(|l| l.desc_sha == desc_sha) {
            if desc.format != FORMAT_PKG_LEAF
                || desc.release != "R4"
                || desc.identity != leaf.identity
            {
                return Err(ComposeError::new(
                    "DESCRIPTOR_MISMATCH",
                    "Wrong ambient package",
                ));
            }
            matched_any = true;
        }
        if !matched_any {
            return Err(ComposeError::new(
                "UNEXPECTED_DESCRIPTOR",
                format!("Descriptor {desc_sha} was not requested by this ComposerSession"),
            ));
        }

        self.descriptors
            .insert(desc_sha.to_string(), (desc, signer_key_id));
        Ok(self.next_step())
    }

    /// Provide the decoded `LeafGraphInput` for `file_sha`.
    /// Verifies that the leaf's signed manifest `deps` (when present in `compose_graph` part 0)
    /// match the registry's predicted `deps`, rejecting any disagreement!
    pub fn provide_graph(
        &mut self,
        file_sha: &str,
        graph: LeafGraphInput,
    ) -> Result<ComposeStep, ComposeError> {
        let mut matched_any = false;
        let mut newly_skipped_examples: Vec<(String, String)> = Vec::new();
        for (coord, p) in &self.planned_pkgs {
            if p.file_sha == file_sha {
                matched_any = true;
                if let Some(ref leaf_deps) = graph.deps {
                    let mut norm_leaf = leaf_deps.clone();
                    norm_leaf.sort();
                    let mut norm_reg = p.registry_deps.clone();
                    norm_reg.sort();
                    if norm_leaf != norm_reg {
                        return Err(ComposeError::new(
                            "MANIFEST_DEPS_MISMATCH",
                            format!(
                                "Signed leaf {}#{} manifest deps {:?} disagree with registry deps {:?}",
                                coord.0, coord.1, norm_leaf, norm_reg
                            ),
                        ));
                    }
                }
                if graph.is_examples && !p.is_root {
                    newly_skipped_examples.push(coord.clone());
                }
            }
        }
        if !matched_any {
            return Err(ComposeError::new(
                "UNEXPECTED_GRAPH",
                format!("Graph for fileSha {file_sha} was not requested by this ComposerSession"),
            ));
        }
        for coord in newly_skipped_examples {
            self.planned_pkgs.remove(&coord);
        }

        self.graphs.insert(file_sha.to_string(), graph);
        Ok(self.next_step())
    }

    /// Finalize Resolution Algorithm rev 1 and emit deterministic `PackLock` + `PackExportEnvelope`.
    pub fn finish(self) -> Result<ComposeOutput, ComposeError> {
        self.finish_with_directory(|_, _| {})
    }

    /// Retain optional instance lookup metadata locally, never in the lock.
    pub fn finish_with_directory(
        self,
        visit: impl FnMut(u32, &GraphEntryRow),
    ) -> Result<ComposeOutput, ComposeError> {
        if self.next_step() != ComposeStep::Ready {
            return Err(ComposeError::new(
                "INCOMPLETE_INPUTS",
                "Cannot finish composition before all descriptors and graphs are provided",
            ));
        }

        let ambient: Vec<_> = self.ambient().cloned().collect();
        let mut graphs_map = self.graphs;
        let mut leaves = Vec::with_capacity(self.planned_pkgs.len());
        for p in self.planned_pkgs.values() {
            let (desc, signer_key_id) = self.descriptors.get(&p.desc_sha).ok_or_else(|| {
                ComposeError::new("MISSING_DESCRIPTOR", format!("Missing descriptor {}", p.desc_sha))
            })?;
            let graph = graphs_map.remove(&p.file_sha).ok_or_else(|| {
                ComposeError::new("MISSING_GRAPH", format!("Missing graph {}", p.file_sha))
            })?;
            leaves.push(CoreLeafInput {
                coord: p.coord.clone(),
                descriptor_sha: p.desc_sha.clone(),
                signer_key_id: signer_key_id.clone(),
                desc: desc.clone(),
                is_root: p.is_root,
                depth: p.depth,
                graph,
            });
        }

        // Sort editions by (system, version, file_sha) per Resolution Algorithm rev 1 step 3.
        let mut editions = Vec::with_capacity(self.planned_editions.len());
        for e in &self.planned_editions {
            let (desc, signer_key_id) = self.descriptors.get(&e.row.desc_sha).ok_or_else(|| {
                ComposeError::new(
                    "MISSING_DESCRIPTOR",
                    format!("Missing edition descriptor {}", e.row.desc_sha),
                )
            })?;
            editions.push(CoreEditionSlotInput {
                descriptor_sha: e.row.desc_sha.clone(),
                signer_key_id: signer_key_id.clone(),
                desc: desc.clone(),
            });
        }
        editions.sort_by(|a, b| {
            a.desc.identity[0]
                .cmp(&b.desc.identity[0])
                .then_with(|| a.desc.identity[1].cmp(&b.desc.identity[1]))
                .then_with(|| a.desc.file_sha.cmp(&b.desc.file_sha))
        });

        let issued_at = match self.request.clock {
            ClockPolicy::Fixed { epoch } => epoch,
            ClockPolicy::Realtime => self.snapshot.generated_at,
        };
        let expires_at = issued_at.saturating_add(100_000_000);
        let registry_epoch = format!("snap:{}", &self.snapshot_sha[..16]);

        let core_in = CoreResolveInput {
            ordered_root_coords: self.ordered_root_coords.clone(),
            leaves,
            raw_dep_edges: self.raw_dep_edges,
            editions,
            engine_sha: self.engine_sha.clone(),
            release: self.request.release.clone(),
            channel: "local".to_string(),
            sequence: 1,
            issued_at,
            expires_at,
            registry_epoch,
            language: self.request.language.clone(),
        };

        let mut visit = visit;
        let mut resolved = resolve_with_directory(&core_in, &mut visit)?;
        for leaf in ambient {
            let slot = resolved.lock.slots.len() as u32 + 1;
            let (_, signer) = &self.descriptors[&leaf.desc_sha];
            resolved.lock.slots.push(SlotEntry {
                slot,
                descriptor_sha: leaf.desc_sha,
                signer_key_id: signer.clone(),
                required: true,
                master: false,
            });
            for (rid, kind, url, version, content) in leaf.entries {
                if kind == "CodeSystem"
                    && version.is_some()
                    && self
                        .snapshot
                        .ambient_tx
                        .as_ref()
                        .unwrap()
                        .default_code_system_versions
                        .get(&url)
                        == version.as_ref()
                    && !resolved
                        .lock
                        .policy
                        .system_defaults
                        .iter()
                        .any(|(s, _, _)| s == &url)
                {
                    resolved.lock.policy.system_defaults.push((
                        url.clone(),
                        version.clone().unwrap(),
                        slot,
                    ));
                }
                visit(
                    slot,
                    &GraphEntryRow {
                        rid,
                        kind,
                        url: Some(url),
                        version,
                        content,
                        supplements: None,
                    },
                );
            }
        }
        let lock_json = serde_json::to_string(&resolved.lock)
            .map_err(|e| ComposeError::new("SERIALIZE_ERROR", format!("serialize lock: {e}")))?;
        let lock_sha = sha256_hex(lock_json.as_bytes());

        // Build resolved identity summary for PackExportEnvelope
        let mut resolved_identities = Vec::with_capacity(resolved.lock.slots.len());
        for s in &resolved.lock.slots {
            let (desc, _) = &self.descriptors[&s.descriptor_sha];
            resolved_identities.push(ResolvedExportIdentity {
                slot: s.slot,
                format: desc.format.clone(),
                identity: desc.identity.clone(),
                descriptor_sha: s.descriptor_sha.clone(),
                file_sha: desc.file_sha.clone(),
                required: s.required,
            });
        }

        let req_value = serde_json::to_value(&self.request)
            .map_err(|e| ComposeError::new("SERIALIZE_ERROR", format!("serialize request: {e}")))?;
        let export = PackExportEnvelope {
            schema: SCHEMA_PACK_EXPORT.into(),
            request: req_value,
            resolved: resolved_identities,
            registry_sha: self.snapshot_sha,
            engine_sha: self.engine_sha,
            composer_revision: COMPOSER_REVISION,
            policy: resolved.lock.policy.clone(),
            lock: resolved.lock.clone(),
        };
        let export_envelope_json = serde_json::to_string(&export)
            .map_err(|e| ComposeError::new("SERIALIZE_ERROR", format!("serialize export: {e}")))?;

        Ok(ComposeOutput {
            lock: resolved.lock,
            lock_json,
            lock_sha,
            export_envelope_json,
            scoped_override_routes: resolved.scoped_override_routes,
        })
    }
}

fn select_editions(
    snap: &RegistrySnapshot,
    req: &ComposeRequest,
) -> Result<Vec<PlannedEdition>, ComposeError> {
    let mut selected: Vec<PlannedEdition> = Vec::new();
    match req.editions.mode.as_str() {
        "none" => {}
        "explicit" => {
            let mut seen_desc = BTreeSet::new();
            for sel in &req.editions.r#use {
                let row = snap
                    .editions
                    .iter()
                    .find(|e| {
                        (e.key == *sel
                            || e.desc_sha == *sel
                            || e.aliases.iter().any(|a| a == sel))
                            && (e.release == req.release || e.release == "*")
                    })
                    .ok_or_else(|| {
                        ComposeError::new(
                            "UNKNOWN_EDITION",
                            format!("Requested edition '{sel}' not found in registry snapshot"),
                        )
                    })?;
                if row.availability != "available" {
                    return Err(ComposeError::new(
                        "EDITION_UNAVAILABLE",
                        format!("Edition '{}' has availability '{}'", row.key, row.availability),
                    ));
                }
                if seen_desc.insert(row.desc_sha.clone()) {
                    selected.push(PlannedEdition { row: row.clone() });
                }
            }
        }
        "default" => {
            // Pick at most one highest-priority (lowest defaultRank) available default per system!
            let mut best_by_sys: BTreeMap<&str, (u32, &RegistryEditionRow)> = BTreeMap::new();
            for e in &snap.editions {
                if e.availability != "available" || (e.release != req.release && e.release != "*") {
                    continue;
                }
                let pinned = snap
                    .ambient_tx
                    .as_ref()
                    .and_then(|t| t.default_code_system_versions.get(&e.system));
                let Some(rank) = (if pinned == Some(&e.version) {
                    Some(0)
                } else {
                    e.default_rank.map(|v| v.saturating_add(1))
                }) else {
                    continue;
                };
                match best_by_sys.get(e.system.as_str()) {
                    Some(&(best_r, _)) if rank >= best_r => {}
                    _ => {
                        best_by_sys.insert(e.system.as_str(), (rank, e));
                    }
                }
            }
            for (_, (_, row)) in best_by_sys {
                selected.push(PlannedEdition { row: row.clone() });
            }
        }
        other => {
            return Err(ComposeError::new(
                "INVALID_EDITION_MODE",
                format!(
                    "Unsupported editions.mode '{other}' (expected 'none', 'explicit', or 'default')"
                ),
            ));
        }
    }
    selected.sort_by(|a, b| {
        a.row
            .system
            .cmp(&b.row.system)
            .then_with(|| a.row.version.cmp(&b.row.version))
            .then_with(|| a.row.file_sha.cmp(&b.row.file_sha))
    });
    Ok(selected)
}
