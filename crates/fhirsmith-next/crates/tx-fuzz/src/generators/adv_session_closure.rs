//! Seeded stateful scenario generator for cross-release & XML `$closure` and deep `X-Cache-Id`
//! session shadowing/overwrite/closed-session probes (`session_closure_xrel_deep`, alias `scx`).
//!
//! Exercises:
//! 1. **Multi-system `$closure` (`SNOMED + LOINC + inline CS + ICD-11`)** across all active
//!    releases (`r3`, `r4`, `r5`): full replay (`version=0`), incremental deltas (`version=1`,
//!    `version=2`), re-submitted duplicate codes, unknown codes, empty updates, invalid version /
//!    `concept`+`version` errors, `reset=true`, and `dispose=true`.
//! 2. **XML `$closure` (`application/fhir+xml` ↔ `application/fhir+xml`)** on `r3`, `r4`, and `r5`:
//!    init with inline XML `CodeSystem` in `tx-resource`, multi-system XML `<valueCoding>` batches,
//!    duplicate re-submissions, incremental `version=1`, full `version=0` replay, empty update,
//!    and XML `dispose=true`.
//! 3. **Deep `X-Cache-Id` session lifecycle**: upload CS `v1.0` -> validate without resending
//!    `tx-resource` -> upload CS `v2.0` (version shadowing) + supplement + ValueSet ->
//!    `mode=check` -> `$expand` & `$validate-code` across pinned/unpinned versions ->
//!    overwrite CS `v2.0` in-session -> `mode=end` -> probe closed session across `mode=check`,
//!    `$validate-code`, `$expand`, and `mode=end`.
//! 4. **Cross-release `/r4` + `/r5` `X-Cache-Id` probes**: distinct sessions on `/r4` vs `/r5`
//!    holding different versions of the same canonical CodeSystem URL, plus shared cache-ID
//!    cross-release probe from `/r5` using an `/r4`-created session ID.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::stateful::{StatefulScenario, StatefulStep};
use crate::types::{FuzzCorpus, Rng};

use super::{
    EXT_VS_SUPP, ICD11_MMS, LOINC, SCT, derive_seed, first_edition, p_bool, p_code, p_coding,
    p_res, p_str, p_uri, params, pick, qs, rand_tok,
};

pub const FAM: &str = "session_closure_xrel_deep";
pub const ALIAS: &str = "scx";

fn det_uuid(rng: &mut Rng) -> String {
    let a = rng.next_u64();
    let b = rng.next_u64();
    let p1 = (a >> 32) as u32;
    let p2 = ((a >> 16) & 0xffff) as u16;
    let p3 = (0x4000 | (a & 0x0fff)) as u16;
    let p4 = (0x8000 | ((b >> 48) & 0x3fff)) as u16;
    let p5 = b & 0xffff_ffff_ffff;
    format!("{p1:08x}-{p2:04x}-{p3:04x}-{p4:04x}-{p5:012x}")
}

fn xml_headers() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("Content-Type".into(), "application/fhir+xml".into()),
        ("Accept".into(), "application/fhir+xml".into()),
    ])
}

fn cache_headers(var_name: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("X-Cache-Id".into(), format!("{{{{{var_name}}}}}"))])
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_closure_params(inner: &str) -> String {
    format!(r#"<Parameters xmlns="http://hl7.org/fhir">{inner}</Parameters>"#)
}

fn xml_p_str(name: &str, val: &str) -> String {
    format!(
        r#"<parameter><name value="{}"/><valueString value="{}"/></parameter>"#,
        xml_escape(name),
        xml_escape(val)
    )
}

fn xml_p_bool(name: &str, val: bool) -> String {
    format!(
        r#"<parameter><name value="{}"/><valueBoolean value="{val}"/></parameter>"#,
        xml_escape(name)
    )
}

fn xml_p_coding(name: &str, system: &str, code: &str) -> String {
    format!(
        r#"<parameter><name value="{}"/><valueCoding><system value="{}"/><code value="{}"/></valueCoding></parameter>"#,
        xml_escape(name),
        xml_escape(system),
        xml_escape(code)
    )
}

fn xml_inline_cs_param(url: &str, id: &str) -> String {
    format!(
        r#"<parameter><name value="tx-resource"/><resource><CodeSystem xmlns="http://hl7.org/fhir"><id value="{id}"/><url value="{url}"/><version value="1.0.0"/><name value="ScxXmlClosureCS"/><status value="active"/><content value="complete"/><hierarchyMeaning value="is-a"/><concept><code value="ROOT"/><display value="XML Closure Root"/><concept><code value="MID_A"/><display value="XML Mid Alpha"/><concept><code value="LEAF_1"/><display value="XML Leaf One"/></concept></concept><concept><code value="MID_B"/><display value="XML Mid Beta"/><concept><code value="LEAF_2"/><display value="XML Leaf Two"/></concept></concept></concept></CodeSystem></resource></parameter>"#,
        id = xml_escape(id),
        url = xml_escape(url)
    )
}

fn inline_hierarchy_cs(url: &str, version: &str) -> Value {
    json!({
        "resourceType": "CodeSystem",
        "id": format!("scx-cs-{}", version.replace('.', "-")),
        "url": url,
        "version": version,
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "concept": [{
            "code": "TOP",
            "display": format!("Top Node {version}"),
            "concept": [
                {
                    "code": "BRANCH_A",
                    "display": format!("Branch A {version}"),
                    "concept": [
                        {"code": "TIP_1", "display": format!("Tip One {version}")},
                        {"code": "TIP_2", "display": format!("Tip Two {version}")}
                    ]
                },
                {
                    "code": "BRANCH_B",
                    "display": format!("Branch B {version}"),
                    "concept": [
                        {"code": "TIP_3", "display": format!("Tip Three {version}")}
                    ]
                }
            ]
        }]
    })
}

fn pick_pair(corpus: &FuzzCorpus, rng: &mut Rng, system: &str) -> Option<(String, String)> {
    let ed = first_edition(corpus, system)?;
    if !ed.parent_child.is_empty() {
        let (p, c) = pick(rng, &ed.parent_child);
        return Some((p.clone(), c.clone()));
    }
    if ed.active_codes.len() >= 2 {
        let a = pick(rng, &ed.active_codes).0.clone();
        let b = pick(rng, &ed.active_codes).0.clone();
        return Some((a, b));
    }
    None
}

/// Build all deterministic stateful scenarios for `session_closure_xrel_deep` (alias `scx`).
pub(crate) fn build_session_closure_xrel_deep_scenarios(
    corpus: &FuzzCorpus,
    seed: u64,
    scale: usize,
    releases: &[String],
) -> Vec<StatefulScenario> {
    let eff_scale = scale.max(1);
    let mut rng = Rng::seed(derive_seed(seed, FAM, "all"));
    let mut scenarios = Vec::new();
    let mut seq = 0usize;
    let mut next_id = |tag: &str, rel: &str| {
        seq += 1;
        format!("{ALIAS}-{rel}-{tag}-{seq:04}")
    };

    for iter in 0..eff_scale {
        let tok = rand_tok(&mut rng);
        let sct_pair = pick_pair(corpus, &mut rng, SCT);
        let loinc_pair = pick_pair(corpus, &mut rng, LOINC);
        let icd_pair = pick_pair(corpus, &mut rng, ICD11_MMS);

        // -------------------------------------------------------------------
        // 1. Multi-system JSON `$closure` (SNOMED + LOINC + inline CS + ICD-11)
        //    on EVERY active release (`r3`, `r4`, `r5`)
        // -------------------------------------------------------------------
        for rel in releases {
            let tname = det_uuid(&mut rng);
            let cs_url = format!("urn:scx:cl:multi:{rel}:{tok}:{iter}");
            let inline_cs = inline_hierarchy_cs(&cs_url, "1.0.0");

            let mut batch1 = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": cs_url, "code": "TOP"})),
                p_coding("concept", json!({"system": cs_url, "code": "BRANCH_A"})),
            ];
            if let Some((ref p, _)) = sct_pair {
                batch1.push(p_coding("concept", json!({"system": SCT, "code": p})));
            }
            if let Some((ref p, _)) = loinc_pair {
                batch1.push(p_coding("concept", json!({"system": LOINC, "code": p})));
            }
            if let Some((ref p, _)) = icd_pair {
                batch1.push(p_coding("concept", json!({"system": ICD11_MMS, "code": p})));
            }

            let mut batch2 = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": cs_url, "code": "TIP_1"})),
                p_coding("concept", json!({"system": cs_url, "code": "TIP_3"})),
                p_coding("concept", json!({"system": cs_url, "code": "BRANCH_B"})),
            ];
            if let Some((_, ref c)) = sct_pair {
                batch2.push(p_coding("concept", json!({"system": SCT, "code": c})));
            }
            if let Some((_, ref c)) = loinc_pair {
                batch2.push(p_coding("concept", json!({"system": LOINC, "code": c})));
            }
            if let Some((_, ref c)) = icd_pair {
                batch2.push(p_coding("concept", json!({"system": ICD11_MMS, "code": c})));
            }

            // Duplicate / re-submitted existing codes + 1 new leaf
            let mut batch3_dups = vec![
                p_str("name", &tname),
                p_coding("concept", json!({"system": cs_url, "code": "TOP"})),
                p_coding("concept", json!({"system": cs_url, "code": "TIP_1"})),
                p_coding("concept", json!({"system": cs_url, "code": "TIP_2"})),
            ];
            if let Some((ref p, _)) = sct_pair {
                batch3_dups.push(p_coding("concept", json!({"system": SCT, "code": p})));
            }

            scenarios.push(StatefulScenario {
                scenario_id: next_id("clmulti", rel),
                family: FAM.to_string(),
                subkind: "closure_multisys_replay_dups".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "init-multisys",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_res("tx-resource", inline_cs)]),
                    ),
                    StatefulStep::post("add-batch1-parents", rel, "/$closure", params(batch1)),
                    StatefulStep::post("add-batch2-children", rel, "/$closure", params(batch2)),
                    StatefulStep::post(
                        "resync-version-1",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "1")]),
                    ),
                    StatefulStep::post(
                        "add-batch3-duplicates-and-new",
                        rel,
                        "/$closure",
                        params(batch3_dups),
                    ),
                    StatefulStep::post(
                        "resync-version-2",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "2")]),
                    ),
                    StatefulStep::post(
                        "replay-version-0-full",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "0")]),
                    ),
                    // Unknown code mixed in
                    StatefulStep::post(
                        "add-unknown-code",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_coding(
                                "concept",
                                json!({"system": cs_url, "code": format!("NO_SUCH_{tok}")}),
                            ),
                        ]),
                    ),
                    // Error edge: concept + version together -> CLOSURE_CONCEPT_AND_VERSION
                    StatefulStep::post(
                        "err-concept-and-version",
                        rel,
                        "/$closure",
                        params(vec![
                            p_str("name", &tname),
                            p_str("version", "0"),
                            p_coding("concept", json!({"system": cs_url, "code": "TOP"})),
                        ]),
                    ),
                    // Error edge: non-numeric version -> CLOSURE_VERSION_INVALID
                    StatefulStep::post(
                        "err-invalid-version",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_str("version", "not-a-num")]),
                    ),
                    // Empty update (re-init existing table -> CLOSURE_TABLE_EXISTS or empty update check)
                    StatefulStep::post(
                        "empty-update-name-only",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname)]),
                    ),
                    // Reset table then replay version=0
                    StatefulStep::post(
                        "reset-table",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("reset", true)]),
                    ),
                    StatefulStep::post(
                        "dispose-table",
                        rel,
                        "/$closure",
                        params(vec![p_str("name", &tname), p_bool("dispose", true)]),
                    ),
                ],
            });

            // ---------------------------------------------------------------
            // 2. XML `$closure` (`application/fhir+xml` <-> `application/fhir+xml`)
            //    on EVERY active release (`r3`, `r4`, `r5`)!
            // ---------------------------------------------------------------
            let xml_tname = det_uuid(&mut rng);
            let xml_cs_url = format!("urn:scx:cl:xml:{rel}:{tok}:{iter}");
            let xml_init = xml_closure_params(&format!(
                "{}{}",
                xml_p_str("name", &xml_tname),
                xml_inline_cs_param(&xml_cs_url, &format!("scx-xml-{iter}"))
            ));
            let mut xml_b1 = format!(
                "{}{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_coding("concept", &xml_cs_url, "ROOT"),
                xml_p_coding("concept", &xml_cs_url, "MID_A"),
            );
            if let Some((ref p, _)) = sct_pair {
                xml_b1.push_str(&xml_p_coding("concept", SCT, p));
            }
            if let Some((ref p, _)) = loinc_pair {
                xml_b1.push_str(&xml_p_coding("concept", LOINC, p));
            }

            let mut xml_b2 = format!(
                "{}{}{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_coding("concept", &xml_cs_url, "LEAF_1"),
                xml_p_coding("concept", &xml_cs_url, "MID_B"),
                xml_p_coding("concept", &xml_cs_url, "LEAF_2"),
            );
            if let Some((_, ref c)) = sct_pair {
                xml_b2.push_str(&xml_p_coding("concept", SCT, c));
            }
            if let Some((_, ref c)) = icd_pair {
                xml_b2.push_str(&xml_p_coding("concept", ICD11_MMS, c));
            }

            let xml_dups = format!(
                "{}{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_coding("concept", &xml_cs_url, "ROOT"),
                xml_p_coding("concept", &xml_cs_url, "LEAF_1"),
            );
            let xml_v1 = format!(
                "{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_str("version", "1"),
            );
            let xml_v0 = format!(
                "{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_str("version", "0"),
            );
            let xml_empty = xml_p_str("name", &xml_tname);
            let xml_dispose = format!(
                "{}{}",
                xml_p_str("name", &xml_tname),
                xml_p_bool("dispose", true),
            );

            scenarios.push(StatefulScenario {
                scenario_id: next_id("clxml", rel),
                family: FAM.to_string(),
                subkind: "closure_xml_wire".to_string(),
                steps: vec![
                    StatefulStep::post_raw("xml-init", rel, "/$closure", xml_init)
                        .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-add-batch1",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_b1),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-add-batch2",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_b2),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-resubmit-dups",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_dups),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-resync-v1",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_v1),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-replay-v0",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_v0),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-empty-update",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_empty),
                    )
                    .with_headers(xml_headers()),
                    StatefulStep::post_raw(
                        "xml-dispose",
                        rel,
                        "/$closure",
                        xml_closure_params(&xml_dispose),
                    )
                    .with_headers(xml_headers()),
                ],
            });
        }

        // -------------------------------------------------------------------
        // 3. Multi-step `X-Cache-Id` session: CS v1 -> validate -> CS v2
        //    (version shadowing) + supplement + VS -> mode=check -> expand/
        //    validate -> overwrite CS v2 -> mode=end -> closed-session probes
        // -------------------------------------------------------------------
        let cache_releases: Vec<&String> = releases
            .iter()
            .filter(|r| !r.eq_ignore_ascii_case("r3"))
            .collect();
        for rel in &cache_releases {
            let cs_url = format!("urn:scx:sess:cs:{rel}:{tok}:{iter}");
            let supp_url = format!("urn:scx:sess:supp:{rel}:{tok}:{iter}");
            let vs_url = format!("urn:scx:sess:vs:{rel}:{tok}:{iter}");
            let vs_v1_url = format!("urn:scx:sess:vsv1:{rel}:{tok}:{iter}");

            let cs_v1 = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-v1-{iter}"),
                "url": cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "A", "display": "Alpha V1"},
                    {"code": "B", "display": "Beta V1"}
                ]
            });
            let cs_v2 = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-v2-{iter}"),
                "url": cs_url,
                "version": "2.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "A", "display": "Alpha V2 Shadowed"},
                    {"code": "B", "display": "Beta V2"},
                    {"code": "C", "display": "Gamma V2 Added"}
                ]
            });
            let cs_v2_overwrite = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-v2-ow-{iter}"),
                "url": cs_url,
                "version": "2.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "A", "display": "Alpha V2 Overwritten"},
                    {"code": "B", "display": "Beta V2"},
                    {"code": "C", "display": "Gamma V2 Added"},
                    {"code": "D", "display": "Delta V2 Overwrite"}
                ]
            });
            let supp = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-supp-{iter}"),
                "url": supp_url,
                "version": "1.0.0",
                "status": "active",
                "content": "supplement",
                "supplements": format!("{cs_url}|2.0.0"),
                "concept": [
                    {
                        "code": "A",
                        "designation": [
                            {"language": "de", "value": "Alpha Deutsch V2"},
                            {"language": "nl", "value": "Alpha Nederlands V2"}
                        ]
                    }
                ]
            });
            let vs_latest = json!({
                "resourceType": "ValueSet",
                "id": format!("scx-vs-{iter}"),
                "url": vs_url,
                "version": "1.0.0",
                "status": "active",
                "extension": [{"url": EXT_VS_SUPP, "valueCanonical": supp_url}],
                "compose": { "include": [{"system": cs_url}] }
            });
            let vs_pin_v1 = json!({
                "resourceType": "ValueSet",
                "id": format!("scx-vsv1-{iter}"),
                "url": vs_v1_url,
                "version": "1.0.0",
                "status": "active",
                "compose": { "include": [{"system": cs_url, "version": "1.0.0"}] }
            });

            scenarios.push(StatefulScenario {
                scenario_id: next_id("sessow", rel),
                family: FAM.to_string(),
                subkind: "session_shadow_overwrite_closed".to_string(),
                steps: vec![
                    StatefulStep::post(
                        "start-session",
                        rel,
                        qs("/$cache-control", [("mode", "start")]),
                        params(vec![]),
                    )
                    .with_capture("cache-id", "cid"),
                    // Upload CS v1.0
                    StatefulStep::post(
                        "upload-cs-v1",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", "A"),
                            p_str("display", "Alpha V1"),
                            p_res("tx-resource", cs_v1),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Validate against CS v1.0 from session cache (no tx-resource!)
                    StatefulStep::post(
                        "validate-v1-cached",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", "B"),
                            p_str("display", "Beta V1"),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Upload CS v2.0 + supplement + ValueSets into the same session
                    StatefulStep::post(
                        "upload-v2-supp-vs",
                        rel,
                        "/ValueSet/$validate-code",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_uri("system", &cs_url),
                            p_code("code", "C"),
                            p_res("tx-resource", cs_v2),
                            p_res("tx-resource", supp),
                            p_res("tx-resource", vs_latest),
                            p_res("tx-resource", vs_pin_v1),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // mode=check while active
                    StatefulStep::get(
                        "check-active",
                        rel,
                        qs("/$cache-control", [("mode", "check")]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Expand latest VS from session (no tx-resource!) with German displayLanguage from supplement
                    StatefulStep::post(
                        "expand-latest-with-supp",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![
                            p_uri("url", &vs_url),
                            p_code("displayLanguage", "de"),
                            p_bool("includeDesignations", true),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Expand pinned v1 VS from session (verifies v1 still coexists alongside v2)
                    StatefulStep::post(
                        "expand-pinned-v1",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_uri("url", &vs_v1_url)]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Validate code A against unpinned CS (must shadow to v2.0) and pinned v1.0
                    StatefulStep::post(
                        "validate-shadowed-latest",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_code("code", "A"),
                            p_str("display", "Alpha V2 Shadowed"),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    StatefulStep::post(
                        "validate-pinned-v1",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "1.0.0"),
                            p_code("code", "A"),
                            p_str("display", "Alpha V1"),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Overwrite CS v2.0 in-session (same URL + version, new concept D + modified display A)
                    StatefulStep::post(
                        "overwrite-cs-v2",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "2.0.0"),
                            p_code("code", "D"),
                            p_res("tx-resource", cs_v2_overwrite),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Probe overwritten concept D from cache without tx-resource
                    StatefulStep::post(
                        "validate-after-overwrite",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &cs_url),
                            p_str("version", "2.0.0"),
                            p_code("code", "A"),
                            p_str("display", "Alpha V2 Overwritten"),
                        ]),
                    )
                    .with_headers(cache_headers("cid")),
                    // End session
                    StatefulStep::post(
                        "end-session",
                        rel,
                        qs("/$cache-control", [("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(cache_headers("cid")),
                    // Closed-session probes: mode=check, $validate-code, $expand, mode=end again
                    StatefulStep::get(
                        "probe-closed-check",
                        rel,
                        qs("/$cache-control", [("mode", "check")]),
                    )
                    .with_headers(cache_headers("cid")),
                    StatefulStep::post(
                        "probe-closed-validate",
                        rel,
                        "/CodeSystem/$validate-code",
                        params(vec![p_uri("url", &cs_url), p_code("code", "A")]),
                    )
                    .with_headers(cache_headers("cid")),
                    StatefulStep::post(
                        "probe-closed-expand",
                        rel,
                        "/ValueSet/$expand",
                        params(vec![p_uri("url", &vs_url)]),
                    )
                    .with_headers(cache_headers("cid")),
                    StatefulStep::post(
                        "probe-closed-end-again",
                        rel,
                        qs("/$cache-control", [("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(cache_headers("cid")),
                ],
            });
        }

        // -------------------------------------------------------------------
        // 4. Cross-release `/r4` + `/r5` `X-Cache-Id` probes (distinct vs shared cache IDs)
        // -------------------------------------------------------------------
        let has_r4 = releases.iter().any(|r| r.eq_ignore_ascii_case("r4"));
        let has_r5 = releases.iter().any(|r| r.eq_ignore_ascii_case("r5"));
        if has_r4 && has_r5 {
            let shared_cs_url = format!("urn:scx:xrel:cs:{tok}:{iter}");
            let r4_cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-xr4-{iter}"),
                "url": shared_cs_url,
                "version": "1.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "SHARED", "display": "R4 Version Display"},
                    {"code": "ONLY_R4", "display": "Only In R4 Session"}
                ]
            });
            let r5_cs = json!({
                "resourceType": "CodeSystem",
                "id": format!("scx-xr5-{iter}"),
                "url": shared_cs_url,
                "version": "2.0.0",
                "status": "active",
                "content": "complete",
                "concept": [
                    {"code": "SHARED", "display": "R5 Version Display"},
                    {"code": "ONLY_R5", "display": "Only In R5 Session"}
                ]
            });

            scenarios.push(StatefulScenario {
                scenario_id: next_id("xrel", "r4r5"),
                family: FAM.to_string(),
                subkind: "session_cross_release_distinct_and_shared".to_string(),
                steps: vec![
                    // Start distinct sessions on /r4 and /r5
                    StatefulStep::post(
                        "start-r4",
                        "r4",
                        qs("/$cache-control", [("mode", "start")]),
                        params(vec![]),
                    )
                    .with_capture("cache-id", "cid_r4"),
                    StatefulStep::post(
                        "start-r5",
                        "r5",
                        qs("/$cache-control", [("mode", "start")]),
                        params(vec![]),
                    )
                    .with_capture("cache-id", "cid_r5"),
                    // Seed /r4 session with v1.0 and /r5 session with v2.0
                    StatefulStep::post(
                        "seed-r4-cs",
                        "r4",
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &shared_cs_url),
                            p_code("code", "ONLY_R4"),
                            p_res("tx-resource", r4_cs),
                        ]),
                    )
                    .with_headers(cache_headers("cid_r4")),
                    StatefulStep::post(
                        "seed-r5-cs",
                        "r5",
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &shared_cs_url),
                            p_code("code", "ONLY_R5"),
                            p_res("tx-resource", r5_cs),
                        ]),
                    )
                    .with_headers(cache_headers("cid_r5")),
                    // Distinct isolation checks: /r4 session sees ONLY_R4 not ONLY_R5; /r5 sees ONLY_R5 not ONLY_R4
                    StatefulStep::post(
                        "r4-sees-own-only",
                        "r4",
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &shared_cs_url),
                            p_code("code", "ONLY_R5"),
                        ]),
                    )
                    .with_headers(cache_headers("cid_r4")),
                    StatefulStep::post(
                        "r5-sees-own-only",
                        "r5",
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &shared_cs_url),
                            p_code("code", "ONLY_R4"),
                        ]),
                    )
                    .with_headers(cache_headers("cid_r5")),
                    // Shared cache-ID cross-release probe: send cid_r4 to /r5 (tests release scoping parity!)
                    StatefulStep::get(
                        "probe-r4-cid-on-r5-check",
                        "r5",
                        qs("/$cache-control", [("mode", "check")]),
                    )
                    .with_headers(cache_headers("cid_r4")),
                    StatefulStep::post(
                        "probe-r4-cid-on-r5-validate",
                        "r5",
                        "/CodeSystem/$validate-code",
                        params(vec![
                            p_uri("url", &shared_cs_url),
                            p_code("code", "ONLY_R4"),
                        ]),
                    )
                    .with_headers(cache_headers("cid_r4")),
                    // Cleanup both sessions
                    StatefulStep::post(
                        "end-r4",
                        "r4",
                        qs("/$cache-control", [("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(cache_headers("cid_r4")),
                    StatefulStep::post(
                        "end-r5",
                        "r5",
                        qs("/$cache-control", [("mode", "end")]),
                        params(vec![]),
                    )
                    .with_headers(cache_headers("cid_r5")),
                ],
            });
        }
    }

    scenarios
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::EditionSample;

    fn corpus_with_editions() -> FuzzCorpus {
        let mut corpus = FuzzCorpus::default();
        for (name, sys, pair) in [
            ("sct-intl", SCT, ("404684003", "73211009")),
            ("loinc", LOINC, ("LP14559-6", "2345-7")),
            ("icd11-mms", ICD11_MMS, ("1A00", "1A00.0")),
        ] {
            let ed = EditionSample {
                name: name.into(),
                system: sys.into(),
                version: Some("2026".into()),
                active_codes: vec![
                    (pair.0.into(), "Parent".into()),
                    (pair.1.into(), "Child".into()),
                ],
                parent_child: vec![(pair.0.into(), pair.1.into())],
                ..Default::default()
            };
            corpus.editions.insert(name.into(), ed.clone());
            corpus.by_system.entry(sys.into()).or_default().push(ed);
        }
        corpus
    }

    fn serialize_scenarios(scens: &[StatefulScenario]) -> String {
        let mut out = String::new();
        for sc in scens {
            out.push_str(&format!(
                "{}:{}:{}\n",
                sc.scenario_id, sc.family, sc.subkind
            ));
            for st in &sc.steps {
                out.push_str(&format!(
                    "  {} {} {} {:?} {:?} {:?}\n",
                    st.release, st.method, st.path, st.headers, st.body, st.raw_body
                ));
            }
        }
        out
    }

    #[test]
    fn test_scx_determinism_and_seed_sensitivity() {
        let corpus = corpus_with_editions();
        let rels = vec!["r3".into(), "r4".into(), "r5".into()];
        let s1 = build_session_closure_xrel_deep_scenarios(&corpus, 20261207, 2, &rels);
        let s2 = build_session_closure_xrel_deep_scenarios(&corpus, 20261207, 2, &rels);
        let s3 = build_session_closure_xrel_deep_scenarios(&corpus, 99999999, 2, &rels);

        assert_eq!(serialize_scenarios(&s1), serialize_scenarios(&s2));
        assert_ne!(serialize_scenarios(&s1), serialize_scenarios(&s3));
    }

    #[test]
    fn test_scx_scale_monotonicity_and_coverage() {
        let corpus = corpus_with_editions();
        let rels = vec!["r3".into(), "r4".into(), "r5".into()];
        let s1 = build_session_closure_xrel_deep_scenarios(&corpus, 42, 1, &rels);
        let s2 = build_session_closure_xrel_deep_scenarios(&corpus, 42, 2, &rels);

        let steps1: usize = s1.iter().map(|s| s.steps.len()).sum();
        let steps2: usize = s2.iter().map(|s| s.steps.len()).sum();
        assert!(
            steps1 >= 80,
            "expected >=80 stateful steps at scale=1 on r3+r4+r5, got {steps1}"
        );
        assert!(steps2 > steps1);

        // Verify XML $closure exists on r3, r4, and r5
        for rel in ["r3", "r4", "r5"] {
            assert!(
                s1.iter().any(|sc| sc.subkind == "closure_xml_wire"
                    && sc.steps.iter().all(|st| st.release == rel
                        && st.headers.get("Content-Type").map(String::as_str)
                            == Some("application/fhir+xml")
                        && st
                            .raw_body
                            .as_deref()
                            .is_some_and(|b| b.contains("<Parameters")))),
                "missing XML $closure scenario for {rel}"
            );
            assert!(
                s1.iter()
                    .any(|sc| sc.subkind == "closure_multisys_replay_dups"
                        && sc.steps.iter().all(|st| st.release == rel)),
                "missing multi-system JSON $closure scenario for {rel}"
            );
        }

        // Verify session shadowing/overwrite/closed and cross-release scenarios exist
        assert!(
            s1.iter()
                .any(|sc| sc.subkind == "session_shadow_overwrite_closed")
        );
        assert!(
            s1.iter()
                .any(|sc| sc.subkind == "session_cross_release_distinct_and_shared")
        );

        // Verify every XML payload in XML $closure is well-formed XML via roxmltree!
        for sc in &s1 {
            if sc.subkind == "closure_xml_wire" {
                for st in &sc.steps {
                    let xml = st.raw_body.as_deref().expect("xml raw_body");
                    roxmltree::Document::parse(xml)
                        .unwrap_or_else(|e| panic!("invalid XML in {}: {e}\n{xml}", st.step_name));
                }
            }
        }
    }

    #[test]
    fn test_task252_aliases_registration_and_generate_all_unique_ids() {
        use crate::generators::{all_stateless_families, generate_all, resolve_family_alias};
        use std::collections::HashSet;

        assert_eq!(resolve_family_alias("i18np"), "i18n_procedural_deep");
        assert_eq!(resolve_family_alias("jtp"), "json_text_postcoord_deep");
        assert_eq!(resolve_family_alias("scx"), "session_closure_xrel_deep");

        let fams: HashSet<&str> = all_stateless_families()
            .into_iter()
            .map(|s| s.family)
            .collect();
        assert!(fams.contains("i18n_procedural_deep"));
        assert!(fams.contains("json_text_postcoord_deep"));

        let corpus = corpus_with_editions();
        let rels = vec!["r3".into(), "r4".into(), "r5".into()];
        let only = vec!["i18np".into(), "jtp".into()];
        let cases = generate_all(&corpus, 20261207, 2, &rels, Some(&only));
        let ids: HashSet<&str> = cases.iter().map(|c| c.case_id.as_str()).collect();
        assert_eq!(
            ids.len(),
            cases.len(),
            "all generated case_ids must be unique"
        );
        for rel in ["r3", "r4", "r5"] {
            assert!(
                cases
                    .iter()
                    .any(|c| c.family == "i18n_procedural_deep" && c.release == rel),
                "missing i18np cases for {rel}"
            );
            assert!(
                cases
                    .iter()
                    .any(|c| c.family == "json_text_postcoord_deep" && c.release == rel),
                "missing jtp cases for {rel}"
            );
        }
    }
}
