use pack_compose::{
    decode_compose_graph_parts, encode_compose_graph_parts, ClockPolicy, ComposeRequest,
    ComposeStep, ComposerSession, EditionSelection, GraphEdgeRow, GraphEntryRow, LeafGraphInput,
};
use pack_trust::{
    sha256_hex, LeafDescriptor, RegistryEditionRow, RegistryPackageRow, RegistrySnapshot,
    RegistryVersionRow, FORMAT_PKG_LEAF, FORMAT_TX_EDITION, SCHEMA_DESCRIPTOR,
    SCHEMA_REGISTRY_SNAPSHOT,
};
use std::collections::BTreeMap;

fn make_desc(
    format: &str,
    id: &str,
    ver: &str,
    release: &str,
    file_tag: &str,
    bytes: u64,
) -> (String, LeafDescriptor) {
    let desc = LeafDescriptor {
        schema: SCHEMA_DESCRIPTOR.into(),
        format: format.into(),
        identity: [id.into(), ver.into()],
        release: release.into(),
        source_kind: "tree-v1".into(),
        source_sha: Some(sha256_hex(format!("src:{file_tag}").as_bytes())),
        builder_sha: sha256_hex(b"builder-test"),
        file_sha: sha256_hex(format!("file:{file_tag}").as_bytes()),
        bytes,
        page_bytes: 4096,
        capabilities: vec![format.into()],
        rights: "test".into(),
        sqz: None,
    };
    let dsha = sha256_hex(&serde_json::to_vec(&desc).unwrap());
    (dsha, desc)
}

#[test]
fn compose_graph_roundtrip_and_negative_checks() {
    let graph = LeafGraphInput {
        entries: vec![
            GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://example.org/StructureDefinition/A".into()),
                version: Some("1.0.0".into()),
                supplements: None,
                content: None,
            },
            GraphEntryRow {
                rid: 2,
                kind: "CodeSystem".into(),
                url: Some("http://example.org/CodeSystem/CS".into()),
                version: Some("1.0.0".into()),
                supplements: None,
                content: Some("complete".into()),
            },
        ],
        edges: vec![GraphEdgeRow {
            rid: 1,
            seq: 0,
            kind: "base".into(),
            target: "http://hl7.org/fhir/StructureDefinition/Patient".into(),
            path: "StructureDefinition.baseDefinition".into(),
            flags: 0,
        }],
        deps: Some(vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]]),
        is_examples: false,
    };

    let parts = encode_compose_graph_parts(&graph).unwrap();
    assert_eq!(parts.len(), 1);
    let slices: Vec<(u32, &[u8])> = parts.iter().map(|(p, _, b)| (*p, b.as_slice())).collect();
    let decoded = decode_compose_graph_parts(&slices).unwrap();
    assert_eq!(decoded, graph);

    // Reject unsorted/duplicate rid
    let mut bad_graph = graph.clone();
    bad_graph.entries.push(bad_graph.entries[1].clone());
    assert_eq!(
        encode_compose_graph_parts(&bad_graph).unwrap_err().code,
        "GRAPH_INVALID_ORDER"
    );

    // Reject missing part 0
    assert_eq!(
        decode_compose_graph_parts(&[(1, parts[0].2.as_slice())])
            .unwrap_err()
            .code,
        "GRAPH_PART_ORDER"
    );

    // Reject empty parts
    assert_eq!(decode_compose_graph_parts(&[]).unwrap_err().code, "GRAPH_EMPTY");
}

#[test]
fn composer_session_tags_scoped_collision_fetch_order_invariance_and_negatives() {
    let (core_dsha, core_desc) =
        make_desc(FORMAT_PKG_LEAF, "hl7.fhir.r4.core", "4.0.1", "R4", "core", 1000);
    let (dep1_dsha, dep1_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.shared", "1.0.0", "R4", "sh1", 2000);
    let (dep2_dsha, dep2_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.shared", "2.0.0", "R4", "sh2", 2100);
    let (dep21_dsha, dep21_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.shared", "2.0.1", "R4", "sh21", 2101);
    let (root_a_dsha, root_a_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.root.a", "1.0.0", "R4", "ra", 3000);
    let (root_b_dsha, root_b_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.root.b", "1.0.0", "R4", "rb", 3100);
    let (root_b_ci_dsha, root_b_ci_desc) =
        make_desc(FORMAT_PKG_LEAF, "example.root.b", "1.1.0-cibuild", "R4", "rbci", 3105);
    let (sct_dsha, sct_desc) = make_desc(
        FORMAT_TX_EDITION,
        "http://snomed.info/sct",
        "http://snomed.info/sct/731000124108/version/20250901",
        "R4",
        "sct",
        99999,
    );

    let snap = RegistrySnapshot { artifacts: Default::default(), ambient_tx: None,
        schema: SCHEMA_REGISTRY_SNAPSHOT.into(),
        snapshot_revision: 2,
        generated_at: 1_750_000_000,
        composer_revision: 1,
        pkg_ids: vec![
            "example.root.a".into(),
            "example.root.b".into(),
            "example.shared".into(),
            "hl7.fhir.r4.core".into(),
        ],
        packages: vec![
            RegistryPackageRow {
                id_idx: 0,
                title: "Root A".into(),
                canonical: "http://example.org/a".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(4),
                current_idx: None,
            },
            RegistryPackageRow {
                id_idx: 1,
                title: "Root B".into(),
                canonical: "http://example.org/b".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(5),
                current_idx: Some(6),
            },
            RegistryPackageRow {
                id_idx: 2,
                title: "Shared".into(),
                canonical: "http://example.org/shared".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(3),
                current_idx: None,
            },
            RegistryPackageRow {
                id_idx: 3,
                title: "R4 Core".into(),
                canonical: "http://hl7.org/fhir".into(),
                releases: vec!["R4".into()],
                latest_idx: Some(0),
                current_idx: None,
            },
        ],
        versions: vec![
            RegistryVersionRow {
                id_idx: 3,
                version: "4.0.1".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(core_dsha.clone()),
                file_sha: Some(core_desc.file_sha.clone()),
                file_size: Some(core_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 2,
                version: "1.0.0".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(dep1_dsha.clone()),
                file_sha: Some(dep1_desc.file_sha.clone()),
                file_size: Some(dep1_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 2,
                version: "2.0.0".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(dep2_dsha.clone()),
                file_sha: Some(dep2_desc.file_sha.clone()),
                file_size: Some(dep2_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 2,
                version: "2.0.1".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(dep21_dsha.clone()),
                file_sha: Some(dep21_desc.file_sha.clone()),
                file_size: Some(dep21_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 0,
                version: "1.0.0".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(root_a_dsha.clone()),
                file_sha: Some(root_a_desc.file_sha.clone()),
                file_size: Some(root_a_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["example.shared".into(), "2.0.x".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 1,
                version: "1.0.0".into(),
                channel: "stable".into(),
                build_id: None,
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(root_b_dsha.clone()),
                file_sha: Some(root_b_desc.file_sha.clone()),
                file_size: Some(root_b_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["example.shared".into(), "1.0.0".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
            RegistryVersionRow {
                id_idx: 1,
                version: "1.1.0-cibuild".into(),
                channel: "ci".into(),
                build_id: Some("ci-20261224".into()),
                release: "R4".into(),
                status: "ok".into(),
                desc_sha: Some(root_b_ci_dsha.clone()),
                file_sha: Some(root_b_ci_desc.file_sha.clone()),
                file_size: Some(root_b_ci_desc.bytes),
                compose_graph_spans: vec![[0, 32768]],
                deps: vec![["example.shared".into(), "1.0.0".into()]],
                external_systems: vec![],
                edition_families_mask: 0,
                published_at: Some(1_700_000_000),
                failure_reason: None,
                ready: None,
                unresolvable_reason: None,
            },
        ],
        editions: vec![RegistryEditionRow {
            key: "sct-us".into(),
            system: "http://snomed.info/sct".into(),
            version: sct_desc.identity[1].clone(),
            edition_id: "731000124108".into(),
            release: "R4".into(),
            desc_sha: sct_dsha.clone(),
            file_sha: sct_desc.file_sha.clone(),
            file_size: sct_desc.bytes,
            chunk_bytes: 131_072,
            availability: "available".into(),
            default_rank: Some(1),
            aliases: vec!["sct".into()],
        }],
        presets: vec![],
    };

    let mut descs: BTreeMap<String, LeafDescriptor> = BTreeMap::new();
    for (dsha, d) in [
        (core_dsha, core_desc.clone()),
        (dep1_dsha, dep1_desc.clone()),
        (dep2_dsha, dep2_desc.clone()),
        (dep21_dsha, dep21_desc.clone()),
        (root_a_dsha, root_a_desc.clone()),
        (root_b_dsha, root_b_desc.clone()),
        (root_b_ci_dsha, root_b_ci_desc.clone()),
        (sct_dsha, sct_desc.clone()),
    ] {
        descs.insert(dsha, d);
    }

    let mut graphs: BTreeMap<String, LeafGraphInput> = BTreeMap::new();
    graphs.insert(
        core_desc.file_sha.clone(),
        LeafGraphInput {
            entries: vec![GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://hl7.org/fhir/StructureDefinition/Patient".into()),
                version: Some("4.0.1".into()),
                supplements: None,
                content: None,
            }],
            edges: vec![],
            deps: Some(vec![]),
            is_examples: false,
        },
    );
    // These are mentioned by instances only and must not widen the static lock.
    let core = graphs.get_mut(&core_desc.file_sha).unwrap();
    for (rid, kind) in [(2, "StructureDefinition"), (3, "Questionnaire")] {
        core.entries.push(GraphEntryRow {
            rid,
            kind: kind.into(),
            url: Some(format!("http://example.org/{kind}/instance-only")),
            version: Some("4.0.1".into()),
            supplements: None,
            content: None,
        });
    }
    // Both shared#1.0.0 and shared#2.0.1 define the same canonical URL with different versions!
    graphs.insert(
        dep1_desc.file_sha.clone(),
        LeafGraphInput {
            entries: vec![GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://example.org/StructureDefinition/SharedProfile".into()),
                version: Some("1.0.0".into()),
                supplements: None,
                content: None,
            }],
            edges: vec![GraphEdgeRow {
                rid: 1,
                seq: 0,
                kind: "base".into(),
                target: "http://hl7.org/fhir/StructureDefinition/Patient".into(),
                path: "StructureDefinition.baseDefinition".into(),
                flags: 0,
            }],
            deps: Some(vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]]),
            is_examples: false,
        },
    );
    graphs.insert(
        dep21_desc.file_sha.clone(),
        LeafGraphInput {
            entries: vec![GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://example.org/StructureDefinition/SharedProfile".into()),
                version: Some("2.0.1".into()),
                supplements: None,
                content: None,
            }],
            edges: vec![GraphEdgeRow {
                rid: 1,
                seq: 0,
                kind: "base".into(),
                target: "http://hl7.org/fhir/StructureDefinition/Patient".into(),
                path: "StructureDefinition.baseDefinition".into(),
                flags: 0,
            }],
            deps: Some(vec![["hl7.fhir.r4.core".into(), "4.0.1".into()]]),
            is_examples: false,
        },
    );
    graphs.insert(
        root_a_desc.file_sha.clone(),
        LeafGraphInput {
            entries: vec![GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://example.org/StructureDefinition/RootA".into()),
                version: Some("1.0.0".into()),
                supplements: None,
                content: None,
            }],
            edges: vec![GraphEdgeRow {
                rid: 1,
                seq: 0,
                kind: "base".into(),
                target: "http://example.org/StructureDefinition/SharedProfile".into(),
                path: "StructureDefinition.baseDefinition".into(),
                flags: 0,
            }],
            deps: Some(vec![["example.shared".into(), "2.0.x".into()]]),
            is_examples: false,
        },
    );
    graphs.insert(
        root_b_desc.file_sha.clone(),
        LeafGraphInput {
            entries: vec![GraphEntryRow {
                rid: 1,
                kind: "StructureDefinition".into(),
                url: Some("http://example.org/StructureDefinition/RootB".into()),
                version: Some("1.0.0".into()),
                supplements: None,
                content: None,
            }],
            edges: vec![GraphEdgeRow {
                rid: 1,
                seq: 0,
                kind: "base".into(),
                target: "http://example.org/StructureDefinition/SharedProfile".into(),
                path: "StructureDefinition.baseDefinition".into(),
                flags: 0,
            }],
            deps: Some(vec![["example.shared".into(), "1.0.0".into()]]),
            is_examples: false,
        },
    );

    let snap_sha = "1".repeat(64);
    let eng_sha = "2".repeat(64);
    let signer_kid = "3".repeat(64);

    // Stable published ranges, including caret's first-nonzero rule.
    let mut ranges = snap.clone();
    for ver in ["0.0.1", "0.0.2", "0.1.0", "0.1.2", "0.2.0", "2.1.0", "2.2.0-beta", "3.0.0"] {
        let mut row = ranges.versions[1].clone();
        row.version = ver.into();
        ranges.versions.push(row);
    }
    for (spec, expected) in [
        ("^2.0.0", "2.1.0"), ("~2.0.0", "2.0.1"),
        ("^0.0.1", "0.0.1"), ("^0.1.0", "0.1.2"), ("~0.0.1", "0.0.2"),
    ] {
        let (_, _, row) = pack_compose::resolve_dep_version_in_snapshot(
            &ranges, "example.shared", spec, "R4", false,
        ).unwrap();
        assert_eq!(row.version, expected);
    }
    assert!(pack_compose::resolve_tag_in_snapshot(
        &ranges, "example.shared", "~2.0.2", "R4", false,
    ).is_err());

    // 1. Reject `#current` when allowCI = false
    let ci_req = ComposeRequest {
        roots: vec!["example.root.b#current".into()],
        release: "R4".into(),
        editions: EditionSelection::default(),
        language: "en".into(),
        clock: ClockPolicy::Fixed { epoch: 1_750_000_000 },
        allow_ci: false,
    };
    assert_eq!(
        ComposerSession::begin(snap.clone(), snap_sha.clone(), eng_sha.clone(), ci_req)
            .err()
            .unwrap()
            .code,
        "CI_NOT_ALLOWED"
    );

    // 2. Reject unknown SemVer range `>=1.0.0`
    let bad_range_req = ComposeRequest {
        roots: vec!["example.shared#>=1.0.0".into()],
        release: "R4".into(),
        editions: EditionSelection::default(),
        language: "en".into(),
        clock: ClockPolicy::Fixed { epoch: 1_750_000_000 },
        allow_ci: false,
    };
    assert_eq!(
        ComposerSession::begin(snap.clone(), snap_sha.clone(), eng_sha.clone(), bad_range_req)
            .err()
            .unwrap()
            .code,
        "UNSUPPORTED_VERSION_RANGE"
    );

    // No ambient graph is supplied. Resolution must use the signed directory,
    // regardless of descriptor completion order.
    let (sha, state) = make_desc(FORMAT_PKG_LEAF, "tx.state", "1.0.0", "R4", "state", 4096);
    let mut snap = snap;
    snap.ambient_tx = Some(pack_trust::AmbientTx {
        default_code_system_versions: BTreeMap::from([("urn:state".into(), "2018".into())]),
        leaves: vec![pack_trust::AmbientLeaf {
            desc_sha: sha.clone(),
            identity: state.identity.clone(),
            entries: vec![(7, "CodeSystem".into(), "urn:state".into(), Some("2018".into()), Some("complete".into()))],
        }],
    });
    descs.insert(sha, state);

    // 3. Multi-root compose using `#latest` + `2.0.x` wildcard + `default` editions;
    //    verify byte-identical output regardless of forward vs reverse fetch completion order!
    let run_compose = |roots: Vec<String>, reverse_feed: bool| {
        let req = ComposeRequest {
            roots,
            release: "R4".into(),
            editions: EditionSelection {
                mode: "default".into(),
                r#use: vec![],
            },
            language: "en".into(),
            clock: ClockPolicy::Fixed { epoch: 1_750_000_000 },
            allow_ci: false,
        };
        let (mut sess, mut step) =
            ComposerSession::begin(snap.clone(), snap_sha.clone(), eng_sha.clone(), req).unwrap();
        while step != ComposeStep::Ready {
            match step.clone() {
                ComposeStep::NeedDescriptors(mut shas) => {
                    if reverse_feed {
                        shas.reverse();
                    }
                    for sha in shas {
                        step = sess
                            .provide_descriptor(&sha, descs[&sha].clone(), signer_kid.clone())
                            .unwrap();
                    }
                }
                ComposeStep::NeedGraphs(mut needs) => {
                    if reverse_feed {
                        needs.reverse();
                    }
                    for n in needs {
                        step = sess
                            .provide_graph(&n.file_sha, graphs[&n.file_sha].clone())
                            .unwrap();
                    }
                }
                ComposeStep::Ready => break,
            }
        }
        let mut extra = vec![];
        let out = sess.finish_with_directory(|_, e| extra.push(e.rid)).unwrap();
        assert_eq!(extra, [2, 3, 7]);
        assert!(out.lock.policy.system_defaults.contains(&("urn:state".into(),"2018".into(),7)));
        assert!(!out.lock_json.contains("instance-only"));
        out
    };

    let out_fwd = run_compose(
        vec!["example.root.a#latest".into(), "example.root.b#latest".into()],
        false,
    );
    let out_rev_feed = run_compose(
        vec!["example.root.a#latest".into(), "example.root.b#latest".into()],
        true,
    );
    assert_eq!(out_fwd.lock_json, out_rev_feed.lock_json);
    assert_eq!(out_fwd.lock_sha, out_rev_feed.lock_sha);
    assert_eq!(out_fwd.export_envelope_json, out_rev_feed.export_envelope_json);
    // Both shared#1.0.0 AND shared#2.0.1 coexist + scoped override emitted!
    assert_eq!(out_fwd.lock.slots.len(), 7); // ambient + core + shared#1.0.0 + shared#2.0.1 + root.b + root.a + sct-us
    assert!(out_fwd.scoped_override_routes >= 1);

    // Reversed root order changes default scope-0 winner deterministically!
    let out_swapped = run_compose(
        vec!["example.root.b#latest".into(), "example.root.a#latest".into()],
        false,
    );
    assert_ne!(out_fwd.lock_sha, out_swapped.lock_sha);

    // 4. Reject leaf manifest deps disagreement with registry deps!
    let req_a = ComposeRequest {
        roots: vec!["example.root.a#1.0.0".into()],
        release: "R4".into(),
        editions: EditionSelection::default(),
        language: "en".into(),
        clock: ClockPolicy::Fixed { epoch: 1_750_000_000 },
        allow_ci: false,
    };
    let (mut sess, step) =
        ComposerSession::begin(snap.clone(), snap_sha.clone(), eng_sha.clone(), req_a).unwrap();
    let ComposeStep::NeedDescriptors(shas) = step else {
        panic!("expected NeedDescriptors");
    };
    for sha in shas {
        sess.provide_descriptor(&sha, descs[&sha].clone(), signer_kid.clone())
            .unwrap();
    }
    let mut bad_g = graphs[&root_a_desc.file_sha].clone();
    bad_g.deps = Some(vec![["example.shared".into(), "9.9.9".into()]]);
    let err = sess
        .provide_graph(&root_a_desc.file_sha, bad_g)
        .unwrap_err();
    assert_eq!(err.code, "MANIFEST_DEPS_MISMATCH");
}

#[test]
fn historical_tho_and_ballot_references_keep_real_versions() {
    use pack_compose::{resolve_core, CoreLeafInput, CoreResolveInput};
    let cs = "http://terminology.hl7.org/CodeSystem/example";
    let sd = "http://hl7.org/fhir/StructureDefinition/example";
    let entry = |rid, kind: &str, url: &str, version: &str| GraphEntryRow {
        rid,
        kind: kind.into(),
        url: Some(url.into()),
        version: Some(version.into()),
        supplements: None,
        content: (kind == "CodeSystem").then(|| "complete".into()),
    };
    let edge = |seq, kind: &str, target: String| GraphEdgeRow {
        rid: 1, seq, kind: kind.into(), target, path: "test".into(), flags: 0,
    };
    let leaf = |id: &str, ver: &str, root, entries, edges| {
        let (descriptor_sha, desc) = make_desc(FORMAT_PKG_LEAF, id, ver, "R4", id, 4096);
        CoreLeafInput {
            coord: (id.into(), ver.into()), descriptor_sha,
            signer_key_id: "1".repeat(64), desc, is_root: root, depth: 1,
            graph: LeafGraphInput { entries, edges, deps: None, is_examples: false },
        }
    };
    let core = leaf("hl7.fhir.r4.core", "4.0.1", false,
        vec![entry(1, "CodeSystem", cs, "2.9")], vec![]);
    let tho = leaf("hl7.terminology.r4", "6.2.0", false,
        vec![entry(1, "CodeSystem", cs, "5.0.0")], vec![]);
    let ext = leaf("hl7.fhir.uv.extensions.r4", "5.2.0", false,
        vec![entry(1, "StructureDefinition", sd, "5.2.0")], vec![]);
    let root = leaf("example.ig", "1.0.0", true,
        vec![entry(1, "StructureDefinition", "urn:example", "1.0.0")],
        vec![edge(1, "system", cs.into()), edge(2, "system", format!("{cs}|2.9")),
             edge(3, "type", format!("{sd}|5.2.0-ballot")), edge(4, "type", format!("{sd}|5.3.0-ballot"))]);
    let mut input = CoreResolveInput {
        ordered_root_coords: vec![root.coord.clone()],
        raw_dep_edges: vec![(root.coord.clone(), "hl7.fhir.r4.core#4.0.1".into(), core.coord.clone())],
        leaves: vec![core, tho, ext, root], editions: vec![], engine_sha: "2".repeat(64),
        release: "R4".into(), channel: "stable".into(), sequence: 1, issued_at: 1, expires_at: 2,
        registry_epoch: "test".into(), language: "en".into(),
    };
    let out = resolve_core(&input).unwrap();
    let route = |url: &str, v: Option<&str>| out.lock.routes.iter().find(|r|
        r.scope == 0 && r.url == url && r.version.as_deref() == v).map(|r| r.slot);
    assert_eq!(route(cs, None), Some(out.coord_to_slot[&input.leaves[1].coord]));
    assert_eq!(route(cs, Some("2.9")), Some(out.coord_to_slot[&input.leaves[0].coord]));
    assert!(route(sd, Some("5.2.0")).is_some());
    assert!(route(sd, Some("5.2.0-ballot")).is_none());
    assert!(out.lock.gaps.iter().any(|g| g.target.ends_with("|5.3.0-ballot")));
    input.leaves[1].graph.entries[0].content = Some("fragment".into());
    let out = resolve_core(&input).unwrap();
    assert!(!out.lock.routes.iter().any(|r|r.slot==out.coord_to_slot[&input.leaves[1].coord]));
}
