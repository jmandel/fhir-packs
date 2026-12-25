//! Run these against the pinned four-file catalog with
//! cargo test --test editions -- --ignored
use crate::common::editions as edition_files;
use fhirsmith_next::edition::Edition;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

fn edition_path(file: &str) -> PathBuf {
    let dir = edition_files::fixtures_dir();
    dir.join(format!("{file}.db"))
}

fn open(file: &str) -> Edition {
    Edition::open(&edition_path(file)).unwrap()
}
fn filter(property: &str, op: &str, value: &str) -> Value {
    json!({"property":property,"op":op,"value":value})
}
fn oracle_hash(row: &Value, all: bool) -> String {
    let mut projection = Vec::new();
    for p in row["property"].as_array().unwrap() {
        if !all && p["_namedOnly"] == true {
            continue;
        }
        // (a property the file reports never, a filter only: no lookup lists it)
        if p["_filterOnly"] == true {
            continue;
        }
        let (kind, v) = p
            .as_object()
            .unwrap()
            .iter()
            .find(|(key, _)| key.starts_with("value"))
            .unwrap();
        let mut value = json!({"name":"value"});
        value[kind] = v.clone();
        let mut parts = vec![json!({"name":"code","valueCode":p["code"]}), value];
        parts.extend(p["_parts"].as_array().into_iter().flatten().cloned());
        projection.push(json!({"name":"property","part":parts}));
    }
    let mut p = Value::Array(projection);
    p.sort_all_objects();
    format!("{:x}", Sha256::digest(serde_json::to_vec(&p).unwrap()))
}

#[test]
#[ignore = "requires the pinned SNOMED CT edition"]
fn flat_wire_expansion_matches_value_bytes() {
    use fhirsmith_next::{
        edition::{SCT, typed::RequestScope},
        engine,
        release::Release,
    };
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20250201-lo")]);
    let params = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":format!("{SCT}?fhir_vs=isa/64572001")},
        {"name":"count","valueInteger":1000}
    ]});
    let view = catalog.view(vec![], &params);
    let _scope = RequestScope::start(false);
    let wire =
        engine::execute_release_wire(Release::R4, &view, "ValueSet", "expand", &params, true)
            .unwrap();
    assert_eq!(
        wire.resource["expansion"].get("contains"),
        Some(&Value::Null)
    );
    let mut baseline =
        engine::execute_release(Release::R4, &view, "ValueSet", "expand", &params).unwrap();
    assert_eq!(
        baseline["expansion"]["contains"].as_array().unwrap().len(),
        1000
    );
    // Request-dependent fields vary independently of which writer is used.
    for key in ["identifier", "timestamp"] {
        baseline["expansion"][key] = wire.resource["expansion"][key].clone();
    }
    // (as is the implicit value set's date, the time it is made)
    baseline["date"] = wire.resource["date"].clone();
    assert_eq!(
        serde_json::to_vec(&wire).unwrap(),
        serde_json::to_vec(&baseline).unwrap(),
    );
}

#[test]
#[ignore = "requires pinned edition databases"]
fn provider_lookup_projections_equal_pinned_fhirsmith() {
    // SHA-256 of canonicalized provider.extendLookup Parameters property arrays
    // at upstream d03ebc17dd39a4933923f008042be0a7ce3c3dd4.
    for (db, code, default, all) in [
        (
            "loinc-2.83-ko",
            "72287-6",
            "5cba62b248c75745f62b6b0b97e11a04d6d8c966826e5aa8e7ad23f82235a589",
            "5cba62b248c75745f62b6b0b97e11a04d6d8c966826e5aa8e7ad23f82235a589",
        ),
        (
            "rxnorm-03022026-disp",
            "44",
            "f867905f537f5ef4c1b2d8d800f2dae597de8e8c7c220bb37f65cd0ded011c48",
            "8f3c2b9a733deef2c436ee90d126dff9f1d427d62010704f3aebb4333a6d6592",
        ),
        (
            "sct-intl-20250201-lo",
            "404684003",
            "c9d4e27aed97588d0eecbef5958a4a0d4086d33b9815e081c04538f0059fd1a5",
            "b8b2c70d8ccfafce5ea5950c70ecdfc7e5f870a2787c23807d5ef52dcc234f33",
        ),
    ] {
        let ed = open(db);
        let row = ed.lookup(code).unwrap().unwrap();
        assert_eq!(oracle_hash(&row, false), default);
        assert_eq!(oracle_hash(&row, true), all);
        let batch = ed
            .bulk(&[code.into(), code.into(), "absent-code".into()])
            .unwrap();
        assert_eq!(batch.len(), 1);
        assert_eq!(batch[code], row);
    }
}
#[test]
#[ignore = "requires pinned edition databases"]
fn pages_and_clause_intersections() {
    for (file, total, first) in [
        ("loinc-2.83-ko", 257266, "LP266161-1"),
        ("rxnorm-03022026-disp", 228042, "380880"),
        ("sct-intl-20250201-lo", 371737, "31692006"),
    ] {
        let e = open(file);
        assert_eq!(
            e.page(&[], false, None, 200000, 1).unwrap(),
            (total, vec![first.to_string()])
        );
        assert_eq!(
            e.page(&[], false, None, usize::MAX, 0).unwrap(),
            (total, vec![])
        );
    }
    let sct = open("sct-intl-20250201-lo");
    let wildcard = [filter("constraint", "=", "*")];
    for (offset, total, active_only, first) in [
        // every concept in concept id order (sqlite-v2 orders.js); active ones in the walk
        (200000, 519624, false, "208924008"),
        (200000, 371737, true, "31692006"),
        (371747, 519624, false, "423408009"),
        (519619, 519624, false, "994941101000119104"),
    ] {
        assert_eq!(
            sct.page(&wildcard, active_only, None, offset, 1).unwrap(),
            (total, vec![first.to_owned()])
        );
    }
    let l = open("loinc-2.83-ko");
    let f = filter("COMPONENT", "=", "LP14082-9");
    let by_name = filter("COMPONENT", "=", "Bacteria");
    let page = l
        .page(std::slice::from_ref(&f), false, None, 0, 10)
        .unwrap();
    assert_eq!(page.0, 219);
    assert_eq!(page.1[0], "100906-7");
    assert_eq!(page, l.page(&[by_name], false, None, 0, 10).unwrap());
    let hits = l
        .filter_codes(
            &["72287-6".into(), "100906-7".into()],
            [f].as_slice(),
            false,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits.contains("100906-7"));
    for text in ["glyukoza", "qon", "glucose"] {
        assert_eq!(
            l.page_in_language(&[], false, Some(text), 0, 10, Some("uz"))
                .unwrap(),
            (0, vec![])
        );
    }
    let us = open("sct-us-20250901-lo");
    assert_eq!(
        us.version,
        "http://snomed.info/sct/731000124108/version/20250901"
    );
    let s = open("sct-intl-20250201-lo");
    assert_eq!(
        s.page(
            &[filter(
                "constraint",
                "=",
                "<<404684003 : 363698007 = <<91723000"
            )],
            false,
            None,
            0,
            0
        )
        .unwrap()
        .0,
        84653
    );
    // Both attributes are present in this concept, but the second device
    // belongs to a different relationship group.
    for (expression, count) in [
        ("10075000 : {260686004=360270004,424244007=56242006}", 1),
        ("10075000 : {260686004=360270004,424244007=41355003}", 0),
        ("10075000 : 260686004=360270004,424244007=41355003", 1),
        ("(10075000 OR 404684003) MINUS 10075000", 1),
    ] {
        assert_eq!(
            s.page(&[filter("constraint", "=", expression)], false, None, 0, 0)
                .unwrap()
                .0,
            count
        );
    }
    let simple = filter("constraint", "=", "<<404684003");
    assert_eq!(
        s.page(&[simple], false, None, 0, 1).unwrap().1,
        ["404684003"]
    );
    assert!(
        s.page(
            &[filter(
                "constraint",
                "=",
                "<<404684003 {{ D nonexistentDescriptionField = \"finding\" }}"
            )],
            false,
            None,
            0,
            1
        )
        .is_err()
    );
}

#[test]
#[ignore = "requires pinned LOINC database, word index and recorded main379 corpus"]
fn ranked_loinc_pages_match_recorded_oracle() {
    let root = edition_files::scratch_dir();
    let ed = Edition::open(&edition_files::fixtures_dir().join("loinc-2.83-ko.db")).unwrap();
    let source = std::fs::File::open(root.join("engine-1116b/ts/main379.json")).unwrap();
    let recorded: Value = serde_json::from_reader(source).unwrap();
    let mut checked = 0;
    for (label, row) in recorded.as_object().unwrap() {
        let q = &row["q"];
        if q["vs"] != "http://loinc.org/vs"
            || q.get("al").is_some()
            || q["extra"]
                .as_object()
                .is_some_and(|extra| extra.keys().any(|k| k != "displayLanguage"))
        {
            continue;
        }
        let lang = q["extra"]["displayLanguage"].as_str();
        let text = q["filter"].as_str().unwrap();
        if lang == Some("uz") && matches!(text, "glyukoza" | "qon") {
            continue;
        } // supplement supplies these members
        let count = q["count"].as_u64().unwrap_or(10) as usize;
        let expected: Vec<_> = row["main"]["codes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item[0].as_str().unwrap())
            .collect();
        let actual = ed
            .page_in_language(&[], false, Some(text), 0, count, lang)
            .unwrap();
        assert_eq!(actual.1, expected, "{label}");
        checked += 1;
    }
    assert_eq!(checked, 128);
}

#[test]
#[ignore = "requires pinned LOINC edition"]
fn cold_block_pages_equal_independent_sql_order() {
    let path = edition_path("loinc-2.83-ko");
    let raw =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    // the stored walk, decoded here from its ix_order blocks
    let walk: Vec<u32> = raw
        .prepare("SELECT data FROM ix_order WHERE name='walk' ORDER BY block")
        .unwrap()
        .query_map([], |r| r.get::<_, Vec<u8>>(0))
        .unwrap()
        .flat_map(|b| {
            b.unwrap()
                .chunks(4)
                .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                .collect::<Vec<_>>()
        })
        .collect();
    for active in [false, true] {
        let mut query = raw
            .prepare("SELECT code,active FROM concept WHERE id=?")
            .unwrap();
        let expected: Vec<String> = walk
            .iter()
            .filter_map(|id| {
                let (code, on): (String, bool) = query
                    .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap();
                (!active || on).then_some(code)
            })
            .collect();
        let mut rand = 2654435761u32;
        for (offset, count) in [
            (0, 1),
            (1, 0),
            (1023, 2),
            (200000, 50),
            (expected.len() - 1, 50),
            (expected.len(), 50),
        ]
        .into_iter()
        .chain((0..18).map(|_| {
            rand = rand.wrapping_mul(1664525).wrapping_add(1013904223);
            (
                (rand as usize) % expected.len(),
                1 + ((rand >> 16) as usize % 1500),
            )
        })) {
            // A new reader for each offset cannot reuse a preceding page or a result cache.
            let ed = Edition::open(&path).unwrap();
            let (total, page) = ed.page(&[], active, None, offset, count).unwrap();
            assert_eq!(total, expected.len());
            assert_eq!(page, expected[offset..(offset + count).min(total)]);
        }
    }
}

#[test]
#[ignore = "requires pinned LOINC 2.83 edition"]
fn loinc_order_obs_last_page() {
    let edition = open("loinc-2.83-ko");
    let both = [filter("ORDER_OBS", "=", "Both")];
    let case_insensitive = [filter("ORDER_OBS", "in", "order,BOTH")];
    assert_eq!(
        edition.page(&case_insensitive, false, None, 0, 0).unwrap(),
        (61_770, vec![])
    );
    assert_eq!(
        edition.page(&both, false, None, 0, 1).unwrap(),
        (56_304, vec!["100018-1".to_owned()])
    );
    let (total, last) = edition.page(&both, false, None, 56_301, 50).unwrap();
    assert_eq!(total, 56_304);
    assert_eq!(last, ["99970-6", "99971-4", "99972-2"]);
    assert_eq!(
        edition.page(&both, false, None, total, 50).unwrap(),
        (total, vec![])
    );
}

#[test]
#[ignore = "requires pinned SNOMED International database"]
fn broad_native_page_timing() {
    let f = [filter("constraint", "=", "<<404684003")];
    let mut elapsed = Vec::new();
    for _ in 0..9 {
        let e = open("sct-intl-20250201-lo");
        let start = std::time::Instant::now();
        let (total, page) = e.page(&f, false, None, 60000, 30).unwrap();
        elapsed.push(start.elapsed());
        assert!(total > 60030);
        assert_eq!(&page[..10], e.page(&f, false, None, 60000, 10).unwrap().1);
        assert_eq!(&page[10..], e.page(&f, false, None, 60010, 20).unwrap().1);
        assert_eq!(e.page(&f, false, None, 0, 1).unwrap().1, ["404684003"]);
    }
    elapsed.sort();
    eprintln!("cold connection, warm filesystem median {:?}", elapsed[4]);
}

#[test]
#[ignore = "requires pinned SNOMED International database"]
fn broad_filtered_offsets_match_independent_sql() {
    let path = edition_path("sct-intl-20250201-lo");
    let raw =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let select = [filter("inactive", "=", "false")];
    for offset in [0, 4096, 120000, 300000] {
        let mut sql = raw
            .prepare("SELECT code FROM concept WHERE active=1 ORDER BY id LIMIT 29 OFFSET ?")
            .unwrap();
        let expected = sql
            .query_map([offset], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        let reader = Edition::open(&path).unwrap();
        let (_, actual) = reader.page(&select, false, None, offset, 29).unwrap();
        assert_eq!(actual, expected);
    }
}

#[test]
#[ignore = "requires pinned SNOMED International and US editions"]
fn native_listed_expansion_reports_one_warning_per_edition_and_code() {
    use fhirsmith_next::{Catalog, engine::execute};
    let system = "http://snomed.info/sct";
    let intl = format!("{system}/900000000000207008/version/20250201");
    let us = format!("{system}/731000124108/version/20250901");
    let missing = "658171000005102";
    let concepts = json!([{"code":missing},{"code":"404684003"},{"code":missing}]);
    let child = json!({"resourceType":"ValueSet","url":"urn:test:import","status":"active","compose":{"include":[{"system":system,"version":intl,"concept":concepts}]}});
    let vs = json!({"resourceType":"ValueSet","status":"active","url":"urn:test:root","contained":[{"resourceType":"ValueSet","id":"oo1","status":"active"}],"compose":{"include":[
        {"valueSet":["urn:test:import"]},{"system":system,"version":intl,"concept":concepts},
        {"system":system,"version":us,"concept":concepts}
    ]}});
    let catalog = std::sync::Arc::new(
        Catalog::load(
            vec![
                edition_path("sct-intl-20250201-lo"),
                edition_path("sct-us-20250901-lo"),
            ],
            vec![child.clone()],
        )
        .unwrap(),
    );
    let params = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs},{"name":"offset","valueInteger":1},{"name":"count","valueInteger":1},{"name":"includeDefinition","valueBoolean":true}]});
    let view = catalog.view(vec![], &params);
    let response = execute(&view, "ValueSet", "expand", &params).unwrap();
    let exp = &response["expansion"];
    assert_eq!(exp["total"], 2);
    assert_eq!(exp["contains"][0]["code"], "404684003");
    assert_eq!(exp["contains"][0]["version"], us);
    let oo = &response["contained"][1];
    assert_eq!(oo["id"], "oo2");
    assert_eq!(
        exp["extension"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/expansion-issue")
            .unwrap()["valueReference"]["reference"],
        "#oo2"
    );
    assert_eq!(oo["issue"].as_array().unwrap().len(), 2);
    for (issue, version) in oo["issue"].as_array().unwrap().iter().zip([&intl, &us]) {
        assert_eq!(issue["severity"], "warning");
        assert_eq!(issue["code"], "code-invalid");
        assert_eq!(
            issue["extension"][0]["valueString"],
            "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE"
        );
        assert_eq!(
            issue["details"]["text"],
            format!(
                "The value set includes the code '{missing}', which is not in the code system '{system}|{version}', so it is not in the expansion"
            )
        );
    }
    // With errors_for_invalid_codes the first of them fails the expansion, on the direct
    // path for one listed include as on the general one.
    let strict = std::sync::Arc::new(
        Catalog::load(
            vec![
                edition_path("sct-intl-20250201-lo"),
                edition_path("sct-us-20250901-lo"),
            ],
            vec![child],
        )
        .unwrap()
        .with_errors_for_invalid_codes(true),
    );
    let one = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":system,"version":intl,"concept":concepts}]}});
    for vs in [&vs, &one] {
        let params =
            json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs}]});
        let e = execute(&strict.view(vec![], &params), "ValueSet", "expand", &params).unwrap_err();
        assert_eq!(e.status, 422);
        assert_eq!(
            e.message,
            format!(
                "The value set includes the code '{missing}', which is not in the code system '{system}|{intl}', so the value set can't be expanded"
            )
        );
        assert_eq!(
            e.outcome()["issue"][0]["extension"][0]["valueString"],
            "VALUESET_EXPANSION_INCLUDE_UNKNOWN_CODE_ERROR"
        );
    }
    let validation = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs},{"name":"coding","valueCoding":{"system":system,"version":intl,"code":missing}}]});
    let result = execute(&view, "ValueSet", "validate-code", &validation).unwrap();
    assert!(
        result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "result" && p["valueBoolean"] == false)
    );
}

#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn snomed_in_unions_refset_members_and_rejects_unknown_operands() {
    use fhirsmith_next::{Catalog, engine::execute};
    let edition = open("sct-intl-20250201-lo");
    let system = "http://snomed.info/sct";
    let known = filter("concept", "in", " 404684003,723563008,404684003,, ");
    let (total, mut codes) = edition
        .page(std::slice::from_ref(&known), false, None, 0, 10)
        .unwrap();
    codes.sort();
    assert_eq!(total, 2);
    assert_eq!(codes, ["404684003", "900000000000207008"]);
    assert!(
        edition
            .matches("900000000000207008", std::slice::from_ref(&known))
            .unwrap()
    );
    assert!(!edition.matches("723563008", &[known]).unwrap());

    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20250201-lo")]);
    for property in ["concept", "code"] {
        // FHIRsmith understands no `not-in` on SNOMED CT concepts (cs-snomed.js
        // SNOMED_CONCEPT_FILTER_OPS, sqlite-v2 dialects.js): refused before its operands are read
        let not_in = filter(property, "not-in", "404684003,41000147108");
        assert_eq!(
            edition
                .page(std::slice::from_ref(&not_in), false, None, 0, 0)
                .unwrap_err(),
            format!(
                "The filter \"{property} not-in 404684003,41000147108\" is not understood or supported"
            )
        );
        let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":system,"filter":[not_in]}]}});
        let expand =
            json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs}]});
        let refused = execute(
            &catalog.view(vec![], &expand),
            "ValueSet",
            "expand",
            &expand,
        )
        .unwrap_err();
        assert_eq!(refused.status, 422);
        assert_eq!(
            refused.outcome()["issue"][0]["extension"][0]["valueString"],
            "FILTER_NOT_UNDERSTOOD"
        );
        for op in ["in"] {
            let bad = filter(property, op, "404684003,41000147108");
            assert_eq!(
                edition
                    .page(std::slice::from_ref(&bad), false, None, 0, 0)
                    .unwrap_err(),
                "The SNOMED CT Concept 41000147108 is not known"
            );
            // As for an unknown is-a operand: the value set cannot be expanded, and a
            // validation against it fails, saying why the value set is not valid
            // (tx-ecosystem snomed-expand-in-invalid, snomed-validate-in-invalid).
            let reason = format!(
                "The value set include filter '{property} {op} 404684003,41000147108' refers to a code that is not in the code system '{system}|http://snomed.info/sct/900000000000207008/version/20250201', so the value set can't be expanded"
            );
            let vs = json!({"resourceType":"ValueSet","url":"urn:vs:bad-list","status":"active","compose":{"include":[{"system":system,"filter":[bad]}]}});
            let p = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs},{"name":"coding","valueCoding":{"system":system,"code":"723563008"}}]});
            let view = catalog.view(vec![], &p);
            let expand = json!({"resourceType":"Parameters","parameter":[{"name":"valueSet","resource":vs}]});
            // `in` is checked as FHIRsmith checks it (errors_for_invalid_codes): by default the
            // filter selects nothing and the expansion warns; with the setting, 422.
            if op == "in" {
                let answer = execute(&view, "ValueSet", "expand", &expand).unwrap();
                assert_eq!(answer["expansion"]["total"], 0);
                let issue = &answer["contained"][0]["issue"][0];
                assert_eq!(issue["severity"], "warning");
                assert_eq!(
                    issue["extension"][0]["valueString"],
                    "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE"
                );
                assert_eq!(
                    issue["details"]["text"],
                    reason.replace(
                        "so the value set can't be expanded",
                        "so the filter matches no codes"
                    )
                );
            }
            let strict = std::sync::Arc::new(
                Catalog::load(vec![edition_path("sct-intl-20250201-lo")], vec![])
                    .unwrap()
                    .with_errors_for_invalid_codes(true),
            );
            for view in [strict.view(vec![], &p), catalog.view(vec![], &p)]
                .into_iter()
                .take(if op == "in" { 1 } else { 2 })
            {
                let exp = execute(&view, "ValueSet", "expand", &expand).unwrap_err();
                assert_eq!(exp.status, 422);
                assert_eq!(exp.message, reason);
                assert_eq!(
                    exp.outcome()["issue"][0]["extension"][0]["valueString"],
                    "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR"
                );
            }
            let out = execute(&view, "ValueSet", "validate-code", &p).unwrap();
            let params = out["parameter"].as_array().unwrap();
            assert!(
                params
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == false)
            );
            let issues = params.iter().find(|p| p["name"] == "issues").unwrap();
            assert!(
                issues["resource"]["issue"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|i| {
                        i["details"]["coding"][0]["code"] == "vs-invalid"
                            && i["details"]["text"]
                                == format!(
                                    "The value set 'urn:vs:bad-list' is not valid: {}",
                                    reason.replace(", so the value set can't be expanded", "")
                                )
                    })
            );
        }
    }
}

#[test]
#[ignore = "requires pinned SNOMED edition database"]
fn snomed_expression_closure_is_independent_of_page_offset() {
    let s = "http://snomed.info/sct";
    let layer = json!({"resourceType":"CodeSystem","url":"urn:local-snomed","language":"en","status":"active","content":"supplement","supplements":s,"property":[{"code":"local","type":"boolean"}],"concept":[{"code":"404684003","property":[{"code":"local","valueBoolean":true}]}]});
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20250201-lo")]);
    let v = catalog.view(
        vec![layer],
        &json!({"parameter":[{"name":"useSupplement","valueCanonical":"urn:local-snomed"}]}),
    );
    let hierarchy = filter("concept", "is-a", "404684003");
    let local = filter("local", "=", "true");
    for (offset, count) in [(0, 2), (91, 5), (111, 0), (usize::MAX, 1)] {
        let p = v
            .page(
                s,
                None,
                std::slice::from_ref(&hierarchy),
                false,
                None,
                offset,
                count,
            )
            .unwrap();
        assert!(!p.closed);
        for literal in ["true", "false"] {
            let filters = [hierarchy.clone(), filter("expressions", "=", literal)];
            let q = v
                .page(s, None, &filters, false, None, offset, count)
                .unwrap();
            assert_eq!((q.total, &q.codes), (p.total, &p.codes));
            assert_eq!(q.closed, literal == "false");
            assert!(v.matches(s, None, "404684003", &filters).unwrap());
        }
    }
    let supplement = v
        .page(s, None, std::slice::from_ref(&local), false, None, 0, 10)
        .unwrap();
    assert!(supplement.closed);
    assert_eq!(supplement.codes, ["404684003"]);
    let both = v
        .page(s, None, &[hierarchy, local], false, None, 0, 10)
        .unwrap();
    assert!(!both.closed);
    assert_eq!(both.codes, supplement.codes);
}

#[test]
#[ignore = "requires pinned LOINC edition database"]
fn code_only_batch_matches_single_validation_and_preserves_full_lookup() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let s = "http://loinc.org";
    let global = json!({"name":"url","valueUri":s});
    let codes = ["8480-6", "62259-7", "absent", "8480-6"];
    let mut params = vec![global.clone()];
    for code in codes {
        params.push(json!({"name":"validation","resource":{"resourceType":"Parameters","parameter":[{"name":"code","valueCode":code}]}}));
    }
    let batch = json!({"resourceType":"Parameters","parameter":params});
    let view = catalog.view(vec![], &batch);
    let result = execute(&view, "CodeSystem", "batch-validate-code", &batch).unwrap();
    for (entry, code) in result["parameter"].as_array().unwrap().iter().zip(codes) {
        let single = json!({"resourceType":"Parameters","parameter":[global,{"name":"code","valueCode":code}]});
        let expected = execute(&view, "CodeSystem", "validate-code", &single).unwrap();
        assert_eq!(entry["resource"], expected, "{code}");
    }
    let fact = view.lookup(s, None, "8480-6").unwrap().unwrap();
    assert!(!fact["designation"].as_array().unwrap().is_empty());
    assert!(
        fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "STATUS")
    );
}

#[test]
#[ignore = "requires pinned LOINC edition database"]
fn validating_an_inactive_loinc_code_reports_its_loinc_status() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let s = "http://loinc.org";
    let code = json!({"name":"code","valueCode":"94144-3"});
    let single =
        json!({"resourceType":"Parameters","parameter":[{"name":"url","valueUri":s},code]});
    let view = catalog.view(vec![], &single);
    let answer = execute(&view, "CodeSystem", "validate-code", &single).unwrap();
    let message =
        "The concept '94144-3' has a status of DISCOURAGED and its use should be reviewed";
    let has_message = |answer: &Value| {
        answer["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "message" && p["valueString"] == message)
    };
    assert!(has_message(&answer), "{answer}");
    let batch = json!({"resourceType":"Parameters","parameter":[{"name":"url","valueUri":s},
        {"name":"validation","resource":{"resourceType":"Parameters","parameter":[code]}}]});
    let view = catalog.view(vec![], &batch);
    let answers = execute(&view, "CodeSystem", "batch-validate-code", &batch).unwrap();
    assert!(
        has_message(&answers["parameter"][0]["resource"]),
        "{answers}"
    );
}

#[test]
#[ignore = "requires pinned SNOMED International edition database"]
fn publisher_hierarchy_windows_and_complete_membership() {
    // Complete result from the pinned SQLite-v2 factory's compiler.selection
    // + engine.runAsync(count:-1), translated from concept IDs to code strings.
    let ed = open("sct-intl-20250201-lo");
    for (op, code, n, digest) in [
        (
            "descendent-of",
            "404684003",
            124411,
            "b8c6a31c49b6d28cb27f663bb3c5414f6ffb2ca6534543d6f69057b4f972394b",
        ),
        (
            "descendent-of",
            "243796009",
            5004,
            "17e8d796e90862afd634dd94a86f2e5436c62cde4d0e5e052434f56b6facac40",
        ),
        (
            "is-a",
            "442083009",
            37543,
            "3e9eded9bf39740076147016acc6b6ea7f286e389bf9b32a05b117c7e5f6f0e5",
        ),
        (
            "is-a",
            "260419006",
            277,
            "6276df35102f661e83d575388177970b45262e71f0285db104fa43240f279c27",
        ),
    ] {
        let f = [filter("concept", op, code)];
        let start = n / 2;
        let (narrow_total, narrow) = ed.page(&f, false, None, start, 50).unwrap();
        let (_, overlap) = ed.page(&f, false, None, start - 11, 79).unwrap();
        assert_eq!(narrow, overlap[11..61]);
        let (total, complete) = ed.page(&f, false, None, 0, usize::MAX).unwrap();
        assert_eq!((total, narrow_total, complete.len()), (n, n, n));
        assert_eq!(narrow, complete[start..start + 50]);
        let mut sorted = complete;
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), n);
        assert_eq!(format!("{:x}", Sha256::digest(sorted.join("\n"))), digest);
    }
}

#[test]
#[ignore = "requires pinned SNOMED test edition"]
fn ecl_cardinality_matches_stored_values_and_complements() {
    let ed = open("sct-test-20250909-lo");
    let codes = |query: &str| {
        ed.page(&[filter("constraint", "=", query)], false, None, 0, 3000)
            .unwrap()
            .1
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
    };
    let all = codes("< 64572001");
    let some = codes("< 64572001 : [1..*] { [1..1] 363698007=<<10200004 }");
    let none = codes("< 64572001 : [0..0] { [1..1] 363698007=<<10200004 }");
    assert!(!some.is_empty() && !none.is_empty());
    assert!(some.is_disjoint(&none));
    assert_eq!(&some | &none, all);
    let parents = codes(">! 10200004");
    assert!(!parents.is_empty());
    for parent in parents {
        assert!(codes(&format!("<! {parent}")).contains("10200004"))
    }
    let narrow = codes("<763158003:1142135004 > #3999.99");
    assert!(!narrow.is_empty());
    assert!(narrow.is_subset(&codes("<763158003:1142135004 >= #3999.99")));
    assert!(codes("<763158003:1142135004 = \"4000\"").is_empty());
    let groups = filter("constraint", "=", "<64572001:{363698007=<<10200004}");
    let (_, first) = ed
        .page(std::slice::from_ref(&groups), false, None, 0, 10)
        .unwrap();
    let (_, overlap) = ed.page(&[groups], false, None, 3, 5).unwrap();
    assert_eq!(overlap, &first[3..8]);
}

#[test]
#[ignore = "requires pinned SNOMED and LOINC editions"]
fn native_validation_distinguishes_sibling_locales_and_default_language_synonyms() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([
        edition_path("sct-intl-20250201-lo"),
        edition_path("loinc-2.83-ko"),
    ]);
    let sct = "http://snomed.info/sct";
    for (system, code, lang, input, issue_id) in [
        (
            sct,
            "66754008",
            "nl",
            "appendix",
            "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_OK",
        ),
        (
            sct,
            "66754008",
            "nl",
            "Misspelled appendix",
            "NO_VALID_DISPLAY_FOUND_NONE_FOR_LANG_ERR",
        ),
        (
            "http://loinc.org",
            "11369-6",
            "de-CH",
            "Hx of Immunization",
            "Display_Name_for__should_be_one_of__instead_of",
        ),
        (
            "http://loinc.org",
            "11369-6",
            "de-CH",
            "Immunisierungsstatus",
            "",
        ),
    ] {
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":system,"concept":[{"code":code}]}]}}},
            {"name":"coding","valueCoding":{"system":system,"code":code,"display":input}},
            {"name":"displayLanguage","valueCode":lang},
            {"name":"lenient-display-validation","valueBoolean":true}
        ]});
        let view = catalog.view(vec![], &params);
        let response = execute(&view, "ValueSet", "validate-code", &params).unwrap();
        let issue = response["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|parameter| parameter["name"] == "issues")
            .map(|parameter| &parameter["resource"]["issue"][0]);
        assert_eq!(
            issue
                .and_then(|issue| issue["extension"][0]["valueString"].as_str())
                .unwrap_or(""),
            issue_id,
            "{response}"
        );
        if system == "http://loinc.org" && !issue_id.is_empty() {
            let message = issue.unwrap()["details"]["text"].as_str().unwrap();
            assert!(message.contains("'Impfanamnese - Dokumentation' (de-DE)"));
            assert!(message.contains("'Immunisierungsstatus' (de-AT)"));
        }
    }
}

#[test]
fn validation_reports_status_of_the_import_used_for_membership() {
    use fhirsmith_next::{Catalog, engine::execute};
    let system = "urn:test:release-status";
    let imported = "urn:test:release-status-import";
    let catalog = std::sync::Arc::new(
        Catalog::load(vec![], vec![
            json!({"resourceType":"CodeSystem","url":system,"status":"active","content":"complete","concept":[{"code":"direct"},{"code":"imported"}]}),
            json!({"resourceType":"ValueSet","url":imported,"status":"draft","version":"1","compose":{"include":[{"system":system,"concept":[{"code":"imported"}]}]}}),
        ]).unwrap()
    );
    for (code, expected_warning) in [("direct", false), ("imported", true)] {
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","url":"urn:test:release-status-parent","status":"active","compose":{"include":[{"system":system,"concept":[{"code":"direct"}]},{"valueSet":[imported]}]}}},
            {"name":"coding","valueCoding":{"system":system,"code":code}}
        ]});
        let view = catalog.view(vec![], &params);
        let response = execute(&view, "ValueSet", "validate-code", &params).unwrap();
        let entries = response["parameter"].as_array().unwrap();
        assert!(
            entries
                .iter()
                .any(|p| p["name"] == "result" && p["valueBoolean"] == true)
        );
        assert_eq!(
            entries
                .iter()
                .filter(|p| p["name"] == "issues")
                .flat_map(|p| p["resource"]["issue"].as_array().unwrap())
                .any(|issue| issue["extension"][0]["valueString"] == "MSG_DRAFT_SRC_STATUS"),
            expected_warning
        );
    }
}

fn icd11_edition(system: &str) -> PathBuf {
    edition_files::edition_dir().join(format!("icd11-{system}-2026-01-t1.db"))
}

/// FHIRsmith's two names of each WHO edition: the catalog resource's `name` is the factory
/// name (`resource.name`), `$lookup`'s is the title in the requested language
/// (`lookup.name` = `title`).
#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn icd11_editions_name_the_resource_and_the_lookup_as_fhirsmith() {
    use fhirsmith_next::engine::execute;
    for (system, file, code, resource, english, french) in [
        (
            "http://id.who.int/icd/release/11/mms",
            "mms",
            "1A00",
            "ICD-11 MMS",
            "ICD-11 for Mortality and Morbidity Statistics",
            "CIM-11 pour les statistiques de mortalité et de morbidité",
        ),
        (
            "http://id.who.int/icd/release/11/icf",
            "icf",
            "b198",
            "ICD-11 ICF",
            "International Classification of Functioning, Disability and Health (ICF)",
            "Classification internationale du fonctionnement, du handicap et de la santé",
        ),
        (
            "http://id.who.int/icd/entity",
            "foundation",
            "http://id.who.int/icd/entity/257068234",
            "ICD-11 Foundation",
            "WHO Family of International Classifications Foundation",
            "Fondation de la famille des classifications internationales de l'OMS",
        ),
    ] {
        let catalog = edition_files::shared_catalog([icd11_edition(file)]);
        let none = json!({"resourceType":"Parameters","parameter":[]});
        let listed = catalog.view(vec![], &none).resources("CodeSystem");
        let listed = listed.iter().find(|r| r["url"] == system).unwrap();
        assert_eq!(listed["name"], resource);
        for (language, expected) in [(None, english), (Some("fr"), french)] {
            let mut parameter = vec![
                json!({"name":"system","valueUri":system}),
                json!({"name":"code","valueCode":code}),
            ];
            if let Some(language) = language {
                parameter.push(json!({"name":"displayLanguage","valueCode":language}));
            }
            let p = json!({"resourceType":"Parameters","parameter":parameter});
            let answer = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
            let name = answer["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == "name")
                .unwrap();
            assert_eq!(name["valueString"], expected, "{system} {language:?}");
        }
    }
}

/// Several includes of one edition combined as one union page (`page_union`) are the whole
/// answer exactly when each include would be on its own (`page`): a whole open-grammar system
/// (ICD-11 MMS) or a SNOMED CT selection without `expressions = false` leaves the expansion
/// open, as FHIRsmith `b0cea4fa` marks it (task 88: ICD-11 whole system plus a filter was
/// closed here, open in FHIRsmith). A SNOMED CT union with one `expressions = false` include
/// and one without is open, as upstream FHIRsmith main marks it (task 95; task 90 had closed
/// it as the sqlite-v2 engine did). An exclude whose filters are open opens the expansion too.
#[test]
#[ignore = "requires the converted ICD-11 MMS edition and the SNOMED CT fixture"]
fn union_of_includes_is_closed_only_when_every_include_is() {
    use fhirsmith_next::engine::execute;
    let icd = "http://id.who.int/icd/release/11/mms";
    let sct = "http://snomed.info/sct";
    let catalog =
        edition_files::shared_catalog([icd11_edition("mms"), edition_path("sct-intl-20250201-lo")]);
    let expand = |include: Value| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":include}}},
            {"name":"count","valueInteger":5}]});
        let body = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        let extensions = body["expansion"]["extension"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let unclosed = extensions
            .iter()
            .any(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed");
        let reasons = extensions
            .iter()
            .filter(|e| {
                e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed-reason"
            })
            .count();
        (unclosed, reasons, body["expansion"]["total"].as_u64())
    };
    let block = |code: &str| json!({"system":icd,"filter":[filter("concept", "is-a", code)]});
    let grammar = (true, 1, None);
    assert_eq!(expand(json!([{"system":icd}])), grammar);
    assert_eq!(expand(json!([block("135352227")])), (false, 0, Some(25)));
    assert_eq!(expand(json!([{"system":icd}, block("135352227")])), grammar);
    assert_eq!(
        expand(json!([block("135352227"), block("2072728114")])),
        (false, 0, Some(61))
    );
    let isa = |code: &str, closed: bool| {
        let mut filters = vec![filter("concept", "is-a", code)];
        if closed {
            filters.push(filter("expressions", "=", "false"));
        }
        json!({"system":sct,"filter":filters})
    };
    assert!(!expand(json!([isa("22253000", true), isa("64572001", true)])).0);
    // Open: the second include admits expressions (FHIRsmith main fba0dcd3, run: task 95).
    assert!(expand(json!([isa("22253000", true), isa("64572001", false)])).0);
    assert!(expand(json!([isa("22253000", false), isa("404684003", false)])).0);
    // A whole-system include in the union: open, with the grammar reason.
    let whole = expand(json!([isa("22253000", true), {"system":sct}]));
    assert!(whole.0 && whole.1 == 1, "{whole:?}");
    // Excludes: one whose filters admit expressions opens the expansion.
    let expand_excluding = |include: Value, exclude: Value| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":include,"exclude":exclude}}},
            {"name":"count","valueInteger":5}]});
        let body = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        body["expansion"]["extension"].as_array().is_some_and(|e| {
            e.iter()
                .any(|e| e["url"] == "http://hl7.org/fhir/StructureDefinition/valueset-unclosed")
        })
    };
    assert!(expand_excluding(
        json!([isa("404684003", true)]),
        json!([isa("64572001", false)])
    ));
    assert!(!expand_excluding(
        json!([isa("404684003", true)]),
        json!([isa("64572001", true)])
    ));
}

/// The converted WHO editions (tools/convert_icd11_editions.py) against the WHO database
/// they were made from: preorder pages, short codes as aliases, closures and stored scales.
#[test]
#[ignore = "requires the converted ICD-11 editions and the WHO ICD-11 database"]
fn icd11_editions_page_resolve_and_nest_like_the_who_database() {
    use rusqlite::{Connection, OpenFlags};
    let path = std::env::var_os("FHIRSMITH_ICD11_DB")
        .map(PathBuf::from)
        .unwrap_or_else(|| edition_files::scratch_dir().join("chaos-data/src/icd11-2026-01-b.db"));
    let source = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let e = Edition::open(&icd11_edition("mms")).unwrap();
    assert_eq!(
        (e.system.as_str(), e.version.as_str(), e.name.as_str()),
        (
            "http://id.who.int/icd/release/11/mms",
            "2026-01",
            "ICD11MMS"
        )
    );
    let mut query=source.prepare("SELECT entity_id,code FROM concept WHERE system=(SELECT id FROM system WHERE code='mms') ORDER BY lft").unwrap();
    let entries = query
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let expected = entries.iter().map(|r| r.0.clone()).collect::<Vec<_>>();
    assert_eq!(expected.len(), 37211);
    for off in (0..expected.len())
        .step_by(997)
        .chain([1, 2, 127, 37210, 37211, usize::MAX])
    {
        let (total, page) = e.page(&[], false, None, off, 7).unwrap();
        assert_eq!(total, expected.len());
        let start = off.min(total);
        assert_eq!(page, expected[start..(start + 7).min(total)]);
    }
    let (id, classification) = &entries[0];
    let short = classification.as_ref().unwrap();
    let fact = e.lookup(short).unwrap().unwrap();
    assert_eq!(fact["code"], id.as_str());
    assert!(
        fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "notSelectable" && p["valueBoolean"] == true)
    );
    assert!(
        fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["code"] == "classificationCode" && p["valueCode"] == short.as_str())
    );
    assert_eq!(e.lookup(id).unwrap().unwrap(), fact);
    let probe = e.probe_codes(&[short.clone(), id.clone()]).unwrap();
    assert_eq!((&probe[short], &probe[id]), (id, id));
    for op in ["is-a", "descendent-of"] {
        let filters = [filter("concept", op, short)];
        let descendants:usize=source.query_row("SELECT (rgt-lft+1)/2 FROM concept WHERE system=(SELECT id FROM system WHERE code='mms') AND code=?",[short],|r|r.get(0)).unwrap();
        let skip = usize::from(op == "descendent-of");
        assert_eq!(
            e.page(&filters, false, None, 1000, 5).unwrap(),
            (
                descendants - skip,
                expected[1000 + skip..1005 + skip].to_vec()
            )
        );
        assert_eq!(e.matches(short, &filters).unwrap(), skip == 0);
        assert!(e.matches(&expected[7], &filters).unwrap());
        assert!(!e.matches(expected.last().unwrap(), &filters).unwrap());
        let listed = [short.clone(), expected[7].clone(), "1A00".into()];
        let hits = e.filter_codes(&listed, &filters, false).unwrap();
        assert_eq!(hits.contains(short), skip == 0);
        assert!(hits.contains(&expected[7]) && hits.contains("1A00"));
    }
    // 1A00 Cholera: its parent, its children, and an infectious-agent axis whose scale is stored
    let cholera = e.lookup("1A00").unwrap().unwrap();
    assert_eq!(cholera["code"], "257068234");
    let values = |code: &str| -> Vec<String> {
        cholera["property"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["code"] == code)
            .map(|p| p["valueCode"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(values("parent"), ["135352227"]);
    let children: usize = source
        .query_row(
            "SELECT count(*) FROM concept_parent p JOIN concept c ON c.id=p.parent WHERE c.system=1 AND c.entity_id='257068234'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(values("child").len(), children);
    let scale = e
        .stored_value_set(
            "http://id.who.int/icd/release/11/mms/257068234/postcoordinationScale/infectiousAgent",
            None,
        )
        .unwrap()
        .unwrap();
    assert_eq!(scale["name"], "ICD11_mms_257068234_infectiousAgent");
    let roots: Vec<_> = scale["compose"]["include"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["filter"][0]["value"].as_str().unwrap())
        .collect();
    assert_eq!(roots, ["194483911", "802386629", "21927667"]);
    for code in [
        "http://id.who.int/icd/release/11/mms/257068234",
        "1A00 & XN8P1",
        "1A00&XXXX9",
        "999999999999/unspecified",
        "1a00",
    ] {
        assert!(e.lookup(code).unwrap().is_none(), "{code}");
    }
    assert!(
        e.matches("1A00", &[filter("concept", "descendent-of", "135352227")])
            .unwrap()
    );
    let icf = Edition::open(&icd11_edition("icf")).unwrap();
    assert_eq!(
        icf.lookup("b198").unwrap().unwrap()["code"],
        "1363559646/other"
    );
    assert!(e.lookup("b198").unwrap().is_none());
    let foundation = Edition::open(&icd11_edition("foundation")).unwrap();
    let uri = "http://id.who.int/icd/entity/257068234";
    assert_eq!(foundation.lookup(uri).unwrap().unwrap()["code"], uri);
    assert!(foundation.lookup("257068234").unwrap().is_none());
    let parents: Vec<i64> = source
        .prepare("SELECT count(*) FROM concept_parent p JOIN concept c ON c.id=p.child WHERE c.system=3 GROUP BY p.child HAVING count(*)>1 LIMIT 1")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(parents[0] > 1);
    let (total, _) = foundation.page(&[], false, None, 0, 0).unwrap();
    assert_eq!(total, 71565);
}

/// Postcoordinated expressions (src/edition/postcoordination.rs) in the converted editions,
/// with the cases of the tx-ecosystem `icd-11` suite.
#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn icd11_expressions_bind_normalise_and_describe_their_axes() {
    let e = Edition::open(&icd11_edition("mms")).unwrap();
    let property = |fact: &Value, code: &str| -> Vec<Value> {
        fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["code"] == code)
            .cloned()
            .collect()
    };
    let fact = e.lookup("1A00&XN8P1").unwrap().unwrap();
    assert_eq!(fact["code"], "257068234&194483911");
    assert_eq!(
        fact["display"],
        "Cholera [Vibrio cholerae O1, biovar cholerae]"
    );
    assert_eq!(
        property(&fact, "classificationCode")[0]["valueCode"],
        "1A00&XN8P1"
    );
    assert_eq!(
        property(&fact, "stem")[0]["valueCoding"]["code"],
        "257068234"
    );
    // one entry per axis of the stem; only the valued one is shown without the metadata
    let axes = property(&fact, "postcoordination");
    assert_eq!(axes.len(), 2);
    assert_eq!(axes.iter().filter(|a| a["_metadata"] != true).count(), 1);
    assert_eq!(
        (fact["_inputNormal"].clone(), fact["_reportAlias"].clone()),
        (json!(false), json!(false))
    );
    // qualifiers in the order the root defines its axes; the written order changes nothing
    let id_form = e
        .lookup("2110065613&2040998541&271422288")
        .unwrap()
        .unwrap();
    assert_eq!(id_form["code"], "2110065613&271422288&2040998541");
    assert_eq!(
        (
            id_form["_inputNormal"].clone(),
            id_form["_reportAlias"].clone()
        ),
        (json!(false), json!(true))
    );
    let short = e
        .lookup("NA00.2&XJ9NV&XK8G/PG50&XE266&XE3HC")
        .unwrap()
        .unwrap();
    assert_eq!(
        short["code"],
        "2110065613&271422288&2040998541/1847586521&1021954298&1670965842"
    );
    // the syntax is kept, and duplicates are deleted
    assert_eq!(
        e.lookup("257068234/194483911").unwrap().unwrap()["code"],
        "257068234/194483911"
    );
    assert_eq!(
        e.lookup("1A00&XN8P1&XN8P1").unwrap().unwrap()["code"],
        "257068234&194483911"
    );
    // two values on an axis that takes one, and a required axis left empty: warnings
    let ids = |fact: &Value| -> Vec<String> {
        fact["_issues"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids(&e.lookup("2110065613&271422288&627678743").unwrap().unwrap()),
        ["ICD11_PC_AXIS_NOT_MULTIPLE"]
    );
    assert_eq!(
        ids(&e.lookup("1258650683/684930313/other").unwrap().unwrap()),
        ["ICD11_PC_REQUIRED_AXIS_EMPTY"]
    );
    let plain = e.lookup("1D01.0Y").unwrap().unwrap();
    assert_eq!(ids(&plain), ["ICD11_PC_REQUIRED_AXIS_EMPTY"]);
    assert!(
        plain["_issues"][0]["text"]
            .as_str()
            .unwrap()
            .contains("'1D01.0Y'")
    );
    assert!(
        property(&plain, "postcoordination")
            .iter()
            .all(|p| p["_metadata"] == true)
    );
    // a value on no axis of its stem is an error, not an unknown code
    assert_eq!(
        e.lookup("1A00&XE729").unwrap().unwrap()["_codeError"]["id"],
        "ICD11_PC_VALUE_NOT_ON_AXIS"
    );
    // the whole code system holds an expression; no filtered part of it does
    assert_eq!(
        e.probe_codes(&["1A00&XN8P1".into()]).unwrap()["1A00&XN8P1"],
        "257068234&194483911"
    );
    assert!(e.matches("1A00&XN8P1", &[]).unwrap());
    assert!(
        !e.matches("1A00&XN8P1", &[filter("concept", "is-a", "1A00")])
            .unwrap()
    );
    assert!(!e.matches("1A00&XE729", &[]).unwrap());
    // the Foundation entity as `source`, and WHO's designation uses
    let cholera = e.lookup("257068234").unwrap().unwrap();
    assert_eq!(
        property(&cholera, "source")[0]["valueCoding"],
        json!({"system":"http://id.who.int/icd/entity","code":"http://id.who.int/icd/entity/257068234","display":"Cholera"})
    );
    let uses: Vec<_> = cholera["designation"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            (
                d["language"].as_str().unwrap(),
                d["use"]["code"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(uses.contains(&("fr", "preferredForLanguage")) && uses.contains(&("en", "inclusion")));
    // ICF writes a qualifier with a dot, and keeps it
    let icf = Edition::open(&icd11_edition("icf")).unwrap();
    let dot = icf
        .lookup("1860600370/unspecified.992904195")
        .unwrap()
        .unwrap();
    assert_eq!(dot["code"], "1860600370/unspecified.992904195");
    assert_eq!(
        property(&dot, "classificationCode")[0]["valueCode"],
        "d5409.qp3"
    );
    assert!(icf.lookup("d5409.3").unwrap().is_none());
}

#[test]
#[ignore = "requires the International 20260701 edition"]
fn implicit_snomed_map_translates_real_associations_in_both_directions() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20260701-lo")]);
    let system = fhirsmith_next::edition::SCT;
    let version = format!("{system}/900000000000207008/version/20260701");
    let cases = [
        (
            "900000000000523009",
            "157000",
            vec!["422189002"],
            "inexact",
            "related-to",
        ),
        (
            "900000000000526001",
            "225983005",
            vec!["441207001"],
            "equivalent",
            "equivalent",
        ),
        (
            "900000000000527005",
            "106004",
            vec!["182262007"],
            "equal",
            "equivalent",
        ),
        (
            "900000000000530003",
            "109006",
            // (in the reference set's row order: snomed.js getTranslations, refsetRows)
            vec!["53467004", "37868008"],
            "inexact",
            "related-to",
        ),
    ];
    for (refset, source, targets, r4_rel, r5_rel) in cases {
        let url = format!("{version}?fhir_cm={refset}");
        for (release, r5) in [(Release::R4, false), (Release::R5, true)] {
            for reverse in [false, true] {
                let input = if reverse { targets[0] } else { source };
                let name = if !r5 {
                    "coding"
                } else if reverse {
                    "targetCoding"
                } else {
                    "sourceCoding"
                };
                let mut parts = vec![
                    json!({"name":"url","valueUri":url}),
                    json!({"name":name,"valueCoding":{"system":system,"code":input,"version":version}}),
                ];
                if !r5 && reverse {
                    parts.push(json!({"name":"reverse","valueBoolean":true}));
                }
                let p = json!({"resourceType":"Parameters","parameter":parts});
                let response = execute_release(
                    release,
                    &catalog.view(vec![], &p),
                    "ConceptMap",
                    "translate",
                    &p,
                )
                .unwrap();
                let params = response["parameter"].as_array().unwrap();
                // an association map does not translate backwards (sqlite-v2 snomed.js
                // getTranslations: `reverse` gives no translation)
                assert_eq!(
                    params
                        .iter()
                        .any(|p| p["name"] == "result" && p["valueBoolean"] == true),
                    !reverse
                );
                let mut actual = Vec::new();
                for m in params.iter().filter(|p| p["name"] == "match") {
                    let field = |name| {
                        m["part"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .find(|p| p["name"] == name)
                            .unwrap()
                    };
                    // In reverse the concept found is the source side.
                    let result =
                        &field(if reverse { "sourceConcept" } else { "concept" })["valueCoding"];
                    assert_eq!(result["version"], version);
                    assert_eq!(result["system"], system);
                    assert_eq!(
                        field(if r5 { "relationship" } else { "equivalence" })["valueCode"],
                        if r5 { r5_rel } else { r4_rel }
                    );
                    actual.push(result["code"].as_str().unwrap());
                }
                if reverse {
                    assert!(actual.is_empty());
                } else {
                    assert_eq!(actual, targets);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires the International 20250201 and 20260701 editions"]
fn implicit_snomed_replacement_follows_the_pinned_edition() {
    use fhirsmith_next::{edition::SCT, engine::execute};
    let catalog = edition_files::shared_catalog([
        edition_path("sct-intl-20250201-lo"),
        edition_path("sct-intl-20260701-lo"),
    ]);
    let version = |date| format!("{SCT}/900000000000207008/version/{date}");
    let call = |date, coding_version: String| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":format!("{}?fhir_cm=900000000000526001",version(date))},
            {"name":"coding","valueCoding":{"system":SCT,"version":coding_version,"code":"10892008"}}
        ]});
        execute(&catalog.view(vec![], &p), "ConceptMap", "translate", &p)
    };
    for (date, target) in [
        ("20250201", "107758008"),
        ("20260701", "112725002"),
        ("20250201", "107758008"),
    ] {
        let response = call(date, version(date)).unwrap();
        let targets: Vec<_> = response["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "match")
            .flat_map(|p| p["part"].as_array().unwrap().iter())
            .filter(|p| p["name"] == "concept")
            .map(|p| {
                let mut coding = p["valueCoding"].clone();
                // the concept's preferred term (FHIRsmith reports the display)
                assert!(coding["display"].is_string());
                coding.as_object_mut().unwrap().remove("display");
                coding
            })
            .collect();
        assert_eq!(
            targets,
            vec![json!({"system":SCT,"version":version(date),"code":target})]
        );
        let used = |name| {
            response["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == name)
                .map(|p| p["valueUri"].clone())
        };
        assert_eq!(
            used("used-conceptmap"),
            Some(json!(format!(
                "{SCT}?fhir_cm=900000000000526001|{}",
                version(date)
            )))
        );
        assert_eq!(
            used("used-system"),
            Some(json!(format!("{SCT}|{}", version(date))))
        );
    }
    // the map is the edition its url names, whatever version the coding gives
    // (findImplicitConceptMap; the coding's version is echoed in sourceConcept)
    let other = call("20260701", version("20250201")).unwrap();
    assert!(other.to_string().contains("112725002"), "{other}");
}

#[test]
#[ignore = "requires pinned International SNOMED"]
fn installed_list_text_windows_are_scoped_to_definition_and_request() {
    use fhirsmith_next::{Catalog, engine};
    use std::sync::Arc;
    let file = edition_path("sct-intl-20250201-lo");
    let edition = Edition::open(&file).unwrap();
    let codes = edition.page(&[], true, None, 0, 1024).unwrap().1;
    assert_eq!(codes.len(), 1024);
    let make_list = |url: &str, position: usize| {
        let mut entries: Vec<_> = codes.iter().map(|c| json!({"code":c})).collect();
        entries[position]["display"] = json!("zzcachetest");
        json!({"resourceType":"ValueSet","url":url,"language":"en","status":"active",
            "compose":{"include":[{"system":"http://snomed.info/sct","concept":entries}]}})
    };
    let a = "urn:test:cached-list-a";
    let b = "urn:test:cached-list-b";
    let catalog =
        Arc::new(Catalog::load(vec![file], vec![make_list(a, 1), make_list(b, 17)]).unwrap());
    let call = |url: &str, offset: usize, count: usize, extra: Vec<Value>, supplement: bool| {
        let mut params = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":url},{"name":"filter","valueString":"zzcachetest"},
            {"name":"offset","valueInteger":offset},{"name":"count","valueInteger":count}]});
        if supplement {
            params["parameter"].as_array_mut().unwrap().push(
                json!({"name":"useSupplement","valueCanonical":"urn:test:private-list-supplement"}),
            );
        }
        let view = catalog.view(extra, &params);
        let response = engine::execute(&view, "ValueSet", "expand", &params).unwrap();
        let result = &response["expansion"];
        (
            result["total"].as_u64().unwrap(),
            result["contains"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| c["code"].as_str().unwrap().to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(call(a, 0, 0, vec![], false), (1, vec![]));
    assert_eq!(call(a, 0, 1, vec![], false), (1, vec![codes[1].clone()]));
    assert_eq!(call(a, 1, 3, vec![], false), (1, vec![]));
    assert_eq!(call(b, 0, 2, vec![], false), (1, vec![codes[17].clone()]));
    let private = json!({"resourceType":"CodeSystem","url":"urn:test:private-list-supplement",
        "status":"active","content":"supplement","supplements":"http://snomed.info/sct",
        "concept":[{"code":codes[0],"designation":[{"language":"en","value":"zzcachetest"}]}]});
    assert_eq!(
        call(a, 0, 3, vec![private], true),
        (2, vec![codes[0].clone(), codes[1].clone()])
    );
    assert_eq!(
        call(a, 0, 3, vec![make_list(a, 31)], false),
        (1, vec![codes[31].clone()])
    );
    assert_eq!(call(a, 0, 3, vec![], false), (1, vec![codes[1].clone()]));
}

#[test]
#[ignore = "requires pinned LOINC 2.83 edition"]
fn expansion_prefers_native_english_display_over_supplement_copy() {
    use fhirsmith_next::{Catalog, engine::execute};
    use std::sync::Arc;

    let system = "http://loinc.org";
    let code = "100756-6";
    let current =
        "Oligoclonal bands [Interpretation] in Cerebrospinal Fluid by Isoelectric focusing";
    let old = "Oligoclonal bands [Interpretation] in Cerebral spinal fluid by Isoelectric focusing";
    let uzbek = "Likvorda oligoklonal bantlar natijasi talqini";
    let layer = json!({"resourceType":"CodeSystem","url":"urn:local:uz","version":"2.82",
        "status":"active","content":"supplement","language":"en","supplements":system,
        "concept":[{"code":code,"display":old,"designation":[{"language":"uz","value":uzbek}]}]});
    for global in [false, true] {
        let mut catalog =
            Catalog::load(vec![edition_path("loinc-2.83-ko")], vec![layer.clone()]).unwrap();
        if global {
            catalog = catalog
                .with_global_supplements(&["urn:local:uz|2.82".into()])
                .unwrap();
        }
        let catalog = Arc::new(catalog);
        for (param, lang, expected) in [
            ("defaultDisplayLanguage", "en", current),
            ("displayLanguage", "en-US", current),
            ("displayLanguage", "uz", uzbek),
        ] {
            let mut p = json!({"resourceType":"Parameters","parameter":[
                {"name":"valueSet","resource":{"resourceType":"ValueSet","compose":{"include":[
                    {"system":system,"concept":[{"code":code}]}]}}},
                {"name":param,"valueCode":lang},
                {"name":"includeDesignations","valueBoolean":true}]});
            if !global {
                p["parameter"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"useSupplement","valueCanonical":"urn:local:uz|2.82"}));
            }
            let view = catalog.view(vec![], &p);
            let body = execute(&view, "ValueSet", "expand", &p).unwrap();
            let row = &body["expansion"]["contains"][0];
            assert_eq!(row["display"], expected, "global={global} {param}={lang}");
            // the Uzbek designation is listed, except where it is the display (FHIRsmith
            // tx/workers/expand.js: the designation chosen as display is not listed again)
            assert_eq!(
                row["designation"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|d| d["value"] == uzbek),
                expected != uzbek
            );
        }
    }
}

#[test]
#[ignore = "requires the International 20250201/20260701 and US 20250901/20240301 editions"]
fn snomed_edition_choice_follows_library_order() {
    // FHIRsmith tx/library.js registerProvider: no version -> first edition listed;
    // edition URI without a release -> the edition of that module listed last.
    // default-to-latest-version does not change either choice.
    use fhirsmith_next::{Catalog, edition::SCT, engine::execute};
    use std::sync::Arc;
    let catalog = Arc::new(
        Catalog::load(
            [
                "sct-intl-20250201-lo",
                "sct-us-20250901-lo",
                "sct-intl-20260701-lo",
                "sct-us-20240301-lo",
            ]
            .map(edition_path)
            .to_vec(),
            vec![],
        )
        .unwrap(),
    );
    let validate = |code: &str, extra: Vec<Value>| {
        let mut parameter = vec![
            json!({"name":"url","valueUri":SCT}),
            json!({"name":"code","valueCode":code}),
        ];
        parameter.extend(extra);
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let response =
            execute(&catalog.view(vec![], &p), "CodeSystem", "validate-code", &p).unwrap();
        let value = |name: &str| {
            response["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|part| part["name"] == name)
                .and_then(|part| {
                    part.as_object()?
                        .iter()
                        .find(|(k, _)| k.starts_with("value"))
                })
                .map(|(_, v)| v.clone())
                .unwrap_or(Value::Null)
        };
        (value("result"), value("version"), value("message"))
    };
    let latest = json!({"name":"default-to-latest-version","valueBoolean":true});
    // 1119441009 exists in International 20260701 but not in 20250201.
    for extra in [vec![], vec![latest.clone()]] {
        let (result, _, message) = validate("1119441009", extra);
        assert_eq!(result, false);
        assert_eq!(
            message,
            format!(
                "Unknown code '1119441009' in the CodeSystem '{SCT}' version '{SCT}/900000000000207008/version/20250201' (International Edition)"
            )
        );
    }
    let us = |release: &str| json!(format!("{SCT}/731000124108/version/{release}"));
    for extra in [vec![], vec![latest]] {
        let mut params = vec![
            json!({"name":"system-version","valueCanonical":format!("{SCT}|{SCT}/731000124108")}),
        ];
        params.extend(extra);
        let (result, version, _) = validate("404684003", params);
        assert_eq!((result, version), (json!(true), us("20240301")));
    }
    let exact = json!({"name":"version","valueString":us("20250901")});
    assert_eq!(validate("404684003", vec![exact]).1, us("20250901"));
}

#[test]
#[ignore = "requires pinned staged editions"]
fn wrong_snomed_display_lists_retired_descriptions_too() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("sct-intl-20250201-lo")]);
    let message = |display: &str| {
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"coding","valueCoding":{"system":"http://snomed.info/sct","code":"394761003","display":display}},
            {"name":"displayLanguage","valueString":"en"},
            {"name":"lenient-display-validation","valueBoolean":true}
        ]});
        let out = execute(
            &catalog.view(vec![], &params),
            "CodeSystem",
            "validate-code",
            &params,
        )
        .unwrap();
        out.to_string()
    };
    // FHIRsmith's list of valid displays has every description of the concept,
    // retired ones included (tx/library/designations.js present()).
    let wrong = message("almen praksis");
    assert!(wrong.contains("8 choices"), "{wrong}");
    for term in [
        "'GP practice site' (en)",
        "'GP practice site (environment)' (en)",
        "'General practitioner practice site' (en)",
    ] {
        assert!(wrong.contains(term), "{wrong}");
    }
    // A retired description is accepted with a note naming only current terms.
    let retired = message("GP practice site");
    assert!(
        retired.contains("is no longer considered a correct display")
            && retired.contains("The correct display is one of GP (general practitioner) site,General practitioner practice site,General practitioner practice site (environment),GP (general practitioner) surgery\""),
        "{retired}"
    );
}

fn snomed_displays(file: &str, code: &str, language: Option<&str>) -> [String; 3] {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path(file)]);
    let sct = "http://snomed.info/sct";
    let with_language = |mut parameters: Vec<Value>| {
        if let Some(language) = language {
            parameters.push(json!({"name":"displayLanguage","valueCode":language}));
        }
        json!({"resourceType":"Parameters","parameter":parameters})
    };
    let named = |out: &Value, name: &str| {
        out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .and_then(|p| p["valueString"].as_str())
            .unwrap_or_else(|| panic!("{name} missing in {out}"))
            .to_string()
    };
    let params = with_language(vec![json!({"name":"valueSet","resource":{
        "resourceType":"ValueSet","status":"active",
        "compose":{"include":[{"system":sct,"concept":[{"code":code}]}]}}})]);
    let out = execute(
        &catalog.view(vec![], &params),
        "ValueSet",
        "expand",
        &params,
    )
    .unwrap();
    let expand = out["expansion"]["contains"][0]["display"]
        .as_str()
        .unwrap_or_else(|| panic!("{out}"))
        .to_string();
    let params = with_language(vec![
        json!({"name":"system","valueUri":sct}),
        json!({"name":"code","valueCode":code}),
    ]);
    let out = execute(
        &catalog.view(vec![], &params),
        "CodeSystem",
        "lookup",
        &params,
    )
    .unwrap();
    let lookup = named(&out, "display");
    let out = execute(
        &catalog.view(vec![], &params),
        "CodeSystem",
        "validate-code",
        &params,
    )
    .unwrap();
    [expand, lookup, named(&out, "display")]
}

// The display of a SNOMED CT concept follows the requested English dialect
// and is the same from $expand, $lookup and $validate-code: no language,
// plain en and en-US give the edition's default display, en-GB gives the
// term the GB language reference set prefers.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn snomed_display_follows_the_requested_english_dialect() {
    let us = "National Wilms' tumor study staging system";
    let gb = "National Wilms' tumour study staging system";
    for (language, expected) in [
        (None, us),
        (Some("en"), us),
        (Some("en-US"), us),
        (Some("en-GB"), gb),
    ] {
        let got = snomed_displays("sct-intl-20250201-lo", "254364004", language);
        assert_eq!(got, [expected; 3], "displayLanguage {language:?}");
    }
}

// A text filter over listed SNOMED CT concepts tests the names FHIRsmith's
// expansion carries: display, FSN, and the preferred term of each dialect
// (cs-snomed.js designations, significantOnly). 61715008 and 91867008 match
// "co" only through their GB preferred terms ("Coeliac ..."), which have a
// higher description id than the US ones. 61738006 has "co" only in an
// acceptable synonym ("Collagenous sprue"), which is not tested.
#[test]
#[ignore = "requires pinned SNOMED International edition"]
fn listed_snomed_text_matches_the_preferred_term_of_each_dialect() {
    use fhirsmith_next::engine::execute;

    let edition = edition_path("sct-intl-20250201-lo");
    let catalog = edition_files::shared_catalog([edition]);
    let listed = json!({"system":"http://snomed.info/sct","concept":[
        {"code":"61715008"},{"code":"91867008"},{"code":"396331005"},{"code":"61738006"}]});
    let params = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[listed]}}},
        {"name":"filter","valueString":"co"},{"name":"count","valueInteger":10}
    ]});
    let view = catalog.view(vec![], &params);
    let answer = execute(&view, "ValueSet", "expand", &params).unwrap();
    let mut codes: Vec<_> = answer["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["code"].as_str().unwrap())
        .collect();
    codes.sort_unstable();
    assert_eq!(codes, ["396331005", "61715008", "91867008"]);
    assert_eq!(answer["expansion"]["total"], 3);
}

// A national edition that ships the International English descriptions gives
// the same answers for the English dialects.
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn snomed_national_edition_display_follows_the_requested_english_dialect() {
    let us = "National Wilms' tumor study staging system";
    let gb = "National Wilms' tumour study staging system";
    for (language, expected) in [
        (None, us),
        (Some("en"), us),
        (Some("en-US"), us),
        (Some("en-GB"), gb),
    ] {
        let got = snomed_displays("sct-nl-20260930-lo", "254364004", language);
        assert_eq!(got, [expected; 3], "displayLanguage {language:?}");
    }
}

#[test]
#[ignore = "requires pinned 20260701 International SNOMED edition"]
fn inline_text_expansion_preserves_graph_projection_paging_and_unknown_operands() {
    use fhirsmith_next::{Catalog, engine::execute};
    use std::sync::Arc;

    let dir = edition_files::fixtures_dir();
    for order in [false, true] {
        let catalog = Arc::new(
            Catalog::load(vec![dir.join("sct-intl-20260701-lo.db")], vec![])
                .unwrap()
                .with_fhirsmith_expansion_order(order),
        );
        catalog.reuse().configure("off").unwrap();
        let expand = |f: Value, text: &str, offset: usize, count: usize| {
            let p = json!({"resourceType":"Parameters", "parameter":[
                {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{
                    "include":[{"system":"http://snomed.info/sct","filter":[f]}]}}},
                {"name":"filter","valueString":text}, {"name":"displayLanguage","valueCode":"en"},
                {"name":"excludeNested","valueBoolean":true},
                {"name":"offset","valueInteger":offset},{"name":"count","valueInteger":count}]});
            execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p)
        };
        let dotted = filter(
            "constraint",
            "=",
            "(58491000087106) . 363702006 . 363714003",
        );
        let projection = expand(dotted, "body temp", 0, 5).unwrap();
        assert_eq!(projection["expansion"]["total"], 1);
        assert_eq!(projection["expansion"]["contains"][0]["code"], "386725007");

        let same_name = filter(
            "constraint",
            "=",
            r#"<< 73211009 {{ D term = "diabetes", language = en, typeId = 900000000000013009 }}"#,
        );
        let all = expand(same_name.clone(), "diabetes", 0, 200).unwrap();
        let rows = all["expansion"]["contains"].as_array().unwrap();
        assert_eq!(rows.len(), 112);
        for (offset, count) in [(0, 0), (0, 5), (5, 5), (56, 1), (111, 4), (130, 8)] {
            let page = expand(same_name.clone(), "diabetes", offset, count).unwrap();
            let ex = &page["expansion"];
            assert_eq!(ex["total"], 112);
            assert_eq!(ex["offset"], offset);
            assert_eq!(
                ex["contains"].as_array().map(Vec::as_slice).unwrap_or(&[]),
                &rows[offset.min(rows.len())..(offset + count).min(rows.len())]
            );
        }

        // An is-a filter on an unknown concept selects nothing, with a warning, unless the
        // server has errors_for_invalid_codes; an unknown concept in ECL is an error.
        let unknown = filter("concept", "is-a", "999999999999999999");
        let answer = expand(unknown.clone(), "temperature", 0, 5).unwrap();
        assert_eq!(answer["expansion"]["total"], 0);
        assert_eq!(
            answer["contained"][0]["issue"][0]["extension"][0]["valueString"],
            "VALUESET_EXPANSION_FILTER_UNKNOWN_CODE"
        );
        let strict = Arc::new(
            Catalog::load(vec![dir.join("sct-intl-20260701-lo.db")], vec![])
                .unwrap()
                .with_fhirsmith_expansion_order(order)
                .with_errors_for_invalid_codes(true),
        );
        let p = json!({"resourceType":"Parameters", "parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{
                "include":[{"system":"http://snomed.info/sct","filter":[unknown]}]}}},
            {"name":"filter","valueString":"temperature"}]});
        let outcome = execute(&strict.view(vec![], &p), "ValueSet", "expand", &p).unwrap_err();
        assert_eq!(outcome.code, "code-invalid");
        assert!(outcome.message.contains("999999999999999999"));
        let outcome = expand(
            filter("constraint", "=", "<< 999999999999999999"),
            "temperature",
            0,
            5,
        )
        .unwrap_err();
        assert_eq!(outcome.code, "invalid");
        assert!(outcome.message.contains("999999999999999999"));
    }
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn listed_inactive_rxnorm_codes_match_their_extended_release_synonyms() {
    use fhirsmith_next::engine::execute;

    let system = "http://www.nlm.nih.gov/research/umls/rxnorm";
    let edition = edition_path("rxnorm-03022026-disp");
    let catalog = edition_files::shared_catalog([edition]);
    // The authored displays and preferred edition displays lack "release".
    // Both concepts have active English SY designations containing that word.
    let listed = json!({"system":system,"concept":[{"code":"895977"},{"code":"895980"}]});
    for (active, offset, count, total, expected) in [
        (false, 0, 2, 2, vec!["895977", "895980"]),
        (false, 1, 1, 2, vec!["895980"]),
        (false, 0, 0, 2, vec![]),
        (true, 0, 2, 0, vec![]),
    ] {
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[listed]}}},
            {"name":"filter","valueString":"rele"},{"name":"activeOnly","valueBoolean":active},
            {"name":"count","valueInteger":count},{"name":"offset","valueInteger":offset}
        ]});
        let view = catalog.view(vec![], &params);
        let answer = execute(&view, "ValueSet", "expand", &params).unwrap();
        let expansion = &answer["expansion"];
        let codes: Vec<_> = expansion["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| row["code"].as_str().unwrap())
            .collect();
        assert_eq!(expansion["total"], total);
        assert_eq!(codes, expected);
    }
    // Whole-system discovery still applies RxNorm's source-atom rule. A code
    // match would otherwise include these concepts even without a designation hit.
    let ed = open("rxnorm-03022026-disp");
    for code in ["895977", "895980"] {
        let (_, hits) = ed.page(&[], false, Some(code), 0, 10).unwrap();
        assert!(!hits.iter().any(|hit| hit == code));
    }
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn listed_rxnorm_stop_word_prefix_matches_active_and_historical_names() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("rxnorm-03022026-disp")]);
    // Both FHIRsmith engines return these codes for "th": the only matching
    // word in each concept's names is "the". 104884 is active, the rest archived.
    for (codes, active, expected) in [
        (vec!["104884", "207263"], false, vec!["104884", "207263"]),
        (vec!["104884", "207263"], true, vec!["104884"]),
        (
            vec!["207263", "314138", "542989", "966525"],
            false,
            vec!["207263", "314138", "542989", "966525"],
        ),
        (vec!["207263", "314138", "542989", "966525"], true, vec![]),
    ] {
        let concepts: Vec<_> = codes.iter().map(|code| json!({"code":code})).collect();
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[{
                "system":fhirsmith_next::edition::RXN,"version":"03022026","concept":concepts
            }]}}},
            {"name":"filter","valueString":"th"},{"name":"activeOnly","valueBoolean":active}
        ]});
        let answer = execute(
            &catalog.view(vec![], &params),
            "ValueSet",
            "expand",
            &params,
        )
        .unwrap();
        let rows: Vec<_> = answer["expansion"]["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| r["code"].as_str().unwrap())
            .collect();
        assert_eq!(answer["expansion"]["total"], expected.len());
        assert_eq!(rows, expected);
    }
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn listed_rxnorm_text_matches_native_names_and_supplement_names_in_the_requested_language() {
    use fhirsmith_next::{edition::RXN, engine::execute};
    let catalog = edition_files::shared_catalog([edition_path("rxnorm-03022026-disp")]);
    let supplement = json!({"resourceType":"CodeSystem","status":"active","content":"supplement",
        "url":"urn:rx:french","version":"1","supplements":format!("{RXN}|03022026"),
        "concept":[{"code":"104884","designation":[{"language":"fr","value":"Choix local"}]}]});
    let value_set = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
        {"system":RXN,"version":"03022026","concept":[{"code":"104884"}]}]}});
    for (lang, term, visible, expected) in [
        ("en", "metoclopramide", true, 1),
        // The edition's own names are searched whether or not a supplement adds French.
        ("fr-CA", "metoclopramide", true, 1),
        ("fr-CA", "choix", true, 1),
        ("en", "choix", true, 0),
        ("fr-CA", "1048", true, 1),
        ("fr-CA", "metoclopramide", false, 1),
    ] {
        let mut params = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":value_set}, {"name":"filter","valueString":term},
            {"name":"displayLanguage","valueCode":lang}
        ]});
        let mut supplied = vec![];
        if visible {
            supplied.push(supplement.clone());
            params["parameter"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":"useSupplement","valueCanonical":"urn:rx:french|1"}));
        }
        let answer = execute(
            &catalog.view(supplied, &params),
            "ValueSet",
            "expand",
            &params,
        )
        .unwrap();
        assert_eq!(
            answer["expansion"]["total"], expected,
            "{lang} {term} {visible}"
        );
        if expected == 1 {
            assert_eq!(answer["expansion"]["contains"][0]["code"], "104884");
        }
    }
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn rxnorm_expansion_projects_native_retirement_status_in_both_releases() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let catalog = edition_files::shared_catalog([edition_path("rxnorm-03022026-disp")]);
    let include = json!({"system":fhirsmith_next::edition::RXN,"concept":[
        {"code":"103927"},{"code":"895977"},{"code":"1049502"}]});
    for release in [Release::R4, Release::R5] {
        for detailed in [false, true] {
            let mut parameter = vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[include]}}}),
                json!({"name":"excludeNested","valueBoolean":true}),
            ];
            if detailed {
                parameter.push(json!({"name":"includeDesignations","valueBoolean":true}));
                parameter.push(json!({"name":"property","valueCode":"status"}));
            }
            let p = json!({"resourceType":"Parameters","parameter":parameter});
            let result =
                execute_release(release, &catalog.view(vec![], &p), "ValueSet", "expand", &p)
                    .unwrap();
            let ex = &result["expansion"];
            assert_eq!(ex["total"], 3);
            let rows = ex["contains"].as_array().unwrap();
            assert_eq!(rows.len(), 3);
            for ((code, expected), row) in [
                ("103927", Some("obsolete")),
                ("895977", Some("archived")),
                ("1049502", None),
            ]
            .into_iter()
            .zip(rows)
            {
                assert_eq!(row["code"], code);
                assert_eq!(
                    row["inactive"].as_bool().unwrap_or(false),
                    expected.is_some()
                );
                let statuses: Vec<_> = match release {
                    Release::R5 | Release::R6 => row["property"].as_array().into_iter().flatten()
                        .filter(|p| p["code"]=="status").filter_map(|p|p["valueCode"].as_str()).collect(),
                    Release::R3 | Release::R4 => row["extension"].as_array().into_iter().flatten()
                        .filter(|e| e["url"]=="http://hl7.org/fhir/5.0/StructureDefinition/extension-ValueSet.expansion.contains.property"
                            && e["extension"][0]["valueCode"]=="status")
                        .filter_map(|e| e["extension"][1]["valueCode"].as_str()).collect()
                };
                assert_eq!(statuses, expected.into_iter().collect::<Vec<_>>());
            }
        }
    }
}

#[test]
#[ignore = "requires pinned RxNorm edition"]
fn large_inline_lists_keep_their_own_ordinals_and_annotations() {
    use fhirsmith_next::{Catalog, edition::RXN, engine::execute};
    let path = edition_path("rxnorm-03022026-disp");
    let db =
        rusqlite::Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let codes: Vec<String> = db
        .prepare("SELECT code FROM concept ORDER BY id LIMIT 1024")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(codes.len(), 1024);
    let definition = |reverse: bool| {
        let mut members = codes
            .iter()
            .map(|code| json!({"code":code}))
            .collect::<Vec<_>>();
        if reverse {
            members.reverse();
        }
        members[0]["display"] = json!("Zqxorchard");
        members.push(json!({"code":"unknown-trial-code"}));
        json!({"resourceType":"ValueSet","url":"urn:rx-test-list","version":"1","status":"active","compose":{
            "include":[{"system":RXN,"version":"03022026","concept":members}]
        }})
    };
    let catalog = std::sync::Arc::new(Catalog::load(vec![path], vec![definition(false)]).unwrap());
    let expand = |source: Value, query: &str| {
        let params = json!({"resourceType":"Parameters","parameter":[source,
            {"name":"filter","valueString":query},{"name":"count","valueInteger":1}]});
        execute(
            &catalog.view(vec![], &params),
            "ValueSet",
            "expand",
            &params,
        )
        .unwrap()
    };
    for reuse in ["off", "on"] {
        catalog.reuse().configure(reuse).unwrap();
        let canonical = json!({"name":"url","valueUri":"urn:rx-test-list"});
        for (source, index) in [
            (canonical.clone(), 0),
            (json!({"name":"valueSet","resource":definition(true)}), 1023),
            (canonical, 0),
        ] {
            let result = expand(source, "zqxorch");
            let page = &result["expansion"];
            assert_eq!(page["total"], 1);
            assert_eq!(page["contains"][0]["code"], codes[index]);
            assert!(
                result["contained"]
                    .to_string()
                    .contains("unknown-trial-code")
            );
        }
    }
}

/// FHIRsmith reads every RxNorm selection grouped by RXCUI, a text column, so the rows come in
/// the order of the codes as strings (tx/cs/cs-rxnorm.js `#conceptQuery`): "2178272" before
/// "316072". With `fhirsmith_expansion_order` the whole system, one filter and several
/// filters are listed that way, page by page.
#[test]
#[ignore = "requires pinned RxNorm edition"]
fn rxnorm_selections_follow_fhirsmith_code_string_order_when_asked() {
    use fhirsmith_next::{Catalog, engine::execute};
    let expand = |catalog: &std::sync::Arc<Catalog>,
                  filters: Value,
                  offset: usize,
                  count: usize| {
        let mut include = json!({"system":fhirsmith_next::edition::RXN});
        if !filters.as_array().unwrap().is_empty() {
            include["filter"] = filters;
        }
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[include]}}},
            {"name":"offset","valueInteger":offset},
            {"name":"count","valueInteger":count}]});
        let result = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        result["expansion"]["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| row["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let load = |order: bool| {
        edition_files::shared_catalog_ordered([edition_path("rxnorm-03022026-disp")], order)
    };
    let two = json!([
        filter("TTY", "=", "SCDC"),
        filter("has_ingredient", "=", "CUI:5640")
    ]);
    let on = load(true);
    // FHIRsmith d07b3133 (built-in), RxNorm 03022026, the whole 25-row answer.
    let fhirsmith = [
        "2178272", "2387531", "2675759", "316072", "316073", "316074", "316075", "316076",
        "316077", "316078", "317388", "333642", "333683", "334998", "334999", "335000", "335001",
        "335002", "379847", "380845", "393432", "440446", "583404", "637192", "854182",
    ];
    assert_eq!(expand(&on, two.clone(), 0, 100), fhirsmith);
    assert_eq!(expand(&on, two.clone(), 0, 10), fhirsmith[..10]);
    assert_eq!(expand(&on, two.clone(), 7, 10), fhirsmith[7..17]);
    // First rows of FHIRsmith's answers to one filter and to the whole system.
    assert_eq!(
        expand(
            &on,
            json!([filter("has_ingredient", "=", "CUI:5640")]),
            0,
            4
        ),
        ["1100064", "1151399", "1151400", "1151405"]
    );
    assert_eq!(
        expand(&on, json!([filter("TTY", "=", "SCDC")]), 5000, 3),
        ["1805006", "1805032", "1805154"]
    );
    assert_eq!(
        expand(&on, json!([]), 0, 4),
        ["1000000", "1000001", "1000003", "1000005"]
    );
    assert_eq!(
        expand(&on, json!([]), 50000, 3),
        ["1297277", "1297278", "1297279"]
    );
    for filters in [
        json!([]),
        json!([filter("TTY", "in", "IN,PIN")]),
        json!([filter("STY", "=", "T200")]),
        json!([filter("TTY", "=", "SBD"), filter("STY", "=", "T200")]),
    ] {
        let page = expand(&on, filters.clone(), 300, 500);
        assert_eq!(page.len(), 500, "{filters}");
        assert!(page.is_sorted(), "{filters}");
    }
    // Without the setting the order is the stored one and costs no sort; the members agree.
    let off = load(false);
    let mut stored = expand(&off, two, 0, 100);
    assert_eq!(stored[0], "316072");
    stored.sort();
    assert_eq!(stored, fhirsmith);
}

#[test]
#[ignore = "requires pinned LOINC 2.83 and SNOMED editions"]
fn loinc_implicit_concept_maps_translate_both_ways() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let catalog = edition_files::shared_catalog([
        edition_path("sct-intl-20250201-lo"),
        edition_path("loinc-2.83-ko"),
    ]);
    let translate = |release, parts: Value| {
        let p = json!({"resourceType":"Parameters","parameter":parts});
        execute_release(
            release,
            &catalog.view(vec![], &p),
            "ConceptMap",
            "translate",
            &p,
        )
        .unwrap()
    };
    let named = |out: &Value, name: &str| -> Vec<Value> {
        out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == name)
            .cloned()
            .collect()
    };
    let get = |m: &Value, name: &str| -> Value {
        m["part"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .cloned()
            .unwrap_or(Value::Null)
    };
    // By URL: LOINC says the SNOMED CT concept is narrower than the part.
    for (release, rel) in [
        (Release::R5, "source-is-broader-than-target"),
        (Release::R4, "narrower"),
    ] {
        let out = translate(
            release,
            json!([{"name":"url","valueUri":"http://loinc.org/cm/sct"},
                {"name":"sourceCoding","valueCoding":{"system":"http://loinc.org","version":"2.83","code":"LP14355-9"}}]),
        );
        let matches = named(&out, "match");
        assert_eq!(matches.len(), 1, "{out}");
        assert_eq!(
            get(&matches[0], "concept")["valueCoding"]["code"],
            "15373003"
        );
        let key = if release == Release::R5 {
            "relationship"
        } else {
            "equivalence"
        };
        assert_eq!(get(&matches[0], key)["valueCode"], rel);
        assert_eq!(
            get(&matches[0], "originMap")["valueCanonical"],
            "http://loinc.org/cm/sct"
        );
        assert_eq!(
            get(&matches[0], "sourceConcept")["valueCoding"]["version"],
            "2.83"
        );
        assert_eq!(
            named(&out, "used-system")[0]["valueUri"],
            "http://loinc.org|2.83"
        );
        assert_eq!(
            named(&out, "used-conceptmap")[0]["valueUri"],
            "http://loinc.org/cm/sct"
        );
    }
    // Found by the target system, used the other way: three parts map to 409822003.
    let out = translate(
        Release::R5,
        json!([{"name":"sourceCoding","valueCoding":{"system":"http://snomed.info/sct","code":"409822003"}},
            {"name":"targetSystem","valueUri":"http://loinc.org"}]),
    );
    let found: Vec<(Value, Value)> = named(&out, "match")
        .iter()
        .map(|m| {
            (
                get(m, "concept")["valueCoding"]["code"].clone(),
                get(m, "relationship")["valueCode"].clone(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (json!("LP14082-9"), json!("equivalent")),
            (json!("LP172705-8"), json!("source-is-narrower-than-target")),
            (json!("LP37205-9"), json!("equivalent")),
        ]
    );
    // A code the map says nothing about: the map is not offered.
    let out = translate(
        Release::R5,
        json!([{"name":"sourceCoding","valueCoding":{"system":"http://loinc.org","code":"8480-6"}},
            {"name":"targetSystem","valueUri":"urn:iso:std:iso:11073:10101"}]),
    );
    assert!(named(&out, "match").is_empty(), "{out}");
    assert!(named(&out, "used-system").is_empty(), "{out}");
}

/// FHIRsmith (tx/workers/translate.js, main 84d41223), asked to translate with a target scope
/// and neither a map nor a target system, finds the maps to the code systems the scope draws
/// on (systemsOfScope), an implicit value set (SNOMED CT `?fhir_vs`, LOINC) as an installed
/// one, and the code systems' own maps among them:
/// `ConceptMap/$translate?system=http://loinc.org&code=LA14274-7&target=http://snomed.info/sct?fhir_vs=isa/404684003`
/// answers 22298006 by `http://loinc.org/cm/sct`, held to the scope.
#[test]
#[ignore = "requires pinned LOINC 2.83 and SNOMED CT 20260701 editions"]
fn target_scope_alone_finds_the_code_system_maps_of_an_implicit_scope() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let catalog = edition_files::shared_catalog([
        edition_path("loinc-2.83-ko"),
        edition_path("sct-intl-20260701-lo"),
    ]);
    for release in [Release::R4, Release::R5] {
        let r4 = release == Release::R4;
        let ask = |system: &str, code: &str, scope: &str| {
            let p = json!({"resourceType":"Parameters","parameter":[
                {"name":"system","valueUri":system},
                {"name":if r4 {"code"} else {"sourceCode"},"valueCode":code},
                {"name":if r4 {"target"} else {"targetScope"},"valueUri":scope}]});
            execute_release(
                release,
                &catalog.view(vec![], &p),
                "ConceptMap",
                "translate",
                &p,
            )
            .unwrap()
        };
        let summary = |out: &Value| {
            let params = out["parameter"].as_array().unwrap();
            let codes: Vec<String> = params
                .iter()
                .filter(|p| p["name"] == "match")
                .map(|m| {
                    let parts = m["part"].as_array().unwrap();
                    let c = &parts.iter().find(|p| p["name"] == "concept").unwrap()["valueCoding"];
                    c["code"].as_str().unwrap().to_owned()
                })
                .collect();
            let map = params
                .iter()
                .find(|p| p["name"] == "used-conceptmap")
                .map(|p| p["valueUri"].clone());
            let result =
                params.iter().find(|p| p["name"] == "result").unwrap()["valueBoolean"].clone();
            (codes, map, result)
        };
        let cm = Some(json!("http://loinc.org/cm/sct"));
        let finding = "http://snomed.info/sct?fhir_vs=isa/404684003";
        let out = ask("http://loinc.org", "LA14274-7", finding);
        assert_eq!(
            summary(&out),
            (vec!["22298006".to_owned()], cm.clone(), json!(true)),
            "{out}"
        );
        // the whole of SNOMED CT as the scope
        let out = ask(
            "http://loinc.org",
            "LA14274-7",
            "http://snomed.info/sct?fhir_vs",
        );
        assert_eq!(
            summary(&out),
            (vec!["22298006".to_owned()], cm, json!(true)),
            "{out}"
        );
        // not a procedure: left out by the scope, with FHIRsmith's message
        let out = ask(
            "http://loinc.org",
            "LA14274-7",
            "http://snomed.info/sct?fhir_vs=isa/71388002",
        );
        assert_eq!(summary(&out).0, Vec::<String>::new(), "{out}");
        assert!(out.to_string().contains("not in the target scope"), "{out}");
        // and back, to the implicit value set of all of LOINC
        let out = ask("http://snomed.info/sct", "22298006", "http://loinc.org/vs");
        assert_eq!(summary(&out).0, ["LA14274-7"], "{out}");
    }
}

/// FHIRsmith (tx/workers/translate.js holdToTargetScope), asked
/// `ConceptMap/$translate?url=http://loinc.org/cm/sct&system=http://loinc.org&code=LA14274-7&target=http://snomed.info/sct?fhir_vs=isa/404684003`
/// with SNOMED CT 20260701 loaded, answers 22298006 as LOINC states it (version 20260101),
/// checked against the scope as a code of the International Edition, with a note; a target
/// whose version the server has in no form (the US Edition) is kept unchecked, with a note.
#[test]
#[ignore = "requires pinned LOINC 2.83 and SNOMED CT 20260701 editions"]
fn target_scope_checks_a_target_version_the_server_lacks_as_its_edition() {
    use fhirsmith_next::{engine::execute_release, release::Release};
    let catalog = edition_files::shared_catalog([
        edition_path("loinc-2.83-ko"),
        edition_path("sct-intl-20260701-lo"),
    ]);
    let sct = |isa: &str| format!("http://snomed.info/sct?fhir_vs=isa/{isa}");
    let ask = |release: Release, system: &str, code: &str, scope: &str| {
        let r4 = release == Release::R4;
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"url","valueUri":"http://loinc.org/cm/sct"},
            {"name":"system","valueUri":system},
            {"name":if r4 {"code"} else {"sourceCode"},"valueCode":code},
            {"name":if r4 {"target"} else {"targetScope"},"valueUri":scope}]});
        let out = execute_release(
            release,
            &catalog.view(vec![], &p),
            "ConceptMap",
            "translate",
            &p,
        )
        .unwrap();
        let mut kept = vec![];
        for m in out["parameter"].as_array().unwrap() {
            if m["name"] != "match" {
                continue;
            }
            let parts = m["part"].as_array().unwrap();
            let concept = &parts.iter().find(|p| p["name"] == "concept").unwrap()["valueCoding"];
            let notes: Vec<String> = parts
                .iter()
                .filter(|p| p["name"] == "note")
                .map(|p| p["valueString"].as_str().unwrap().to_owned())
                .collect();
            kept.push((concept["code"].as_str().unwrap().to_owned(), notes));
        }
        (kept, out)
    };
    let intl = "http://snomed.info/sct/900000000000207008";
    for release in [Release::R4, Release::R5] {
        // 20260101 is not loaded; the edition is: a finding, so in the scope
        let scope = sct("404684003");
        let (kept, _) = ask(release, "http://loinc.org", "LA14274-7", &scope);
        assert_eq!(
            kept,
            [(
                "22298006".to_owned(),
                vec![format!(
                    "Checked against the target scope '{scope}' as a code of '{intl}': '{intl}/version/20260101' is not available on this server"
                )]
            )]
        );
        // ...and not a procedure
        let (kept, out) = ask(release, "http://loinc.org", "LA14274-7", &sct("71388002"));
        assert!(kept.is_empty(), "{out}");
        // of two targets, the one in the scope is kept
        let (kept, _) = ask(release, "http://loinc.org", "LA6751-7", &sct("6736007"));
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "6736007");
        // the US Edition is not loaded in any form: kept, unchecked
        let scope = sct("71388002");
        let (kept, _) = ask(release, "http://loinc.org", "LA18565-4", &scope);
        assert_eq!(
            kept,
            [(
                "119691000119106".to_owned(),
                vec![format!(
                    "'http://snomed.info/sct#119691000119106' could not be checked against the target scope '{scope}': 'http://snomed.info/sct/731000124108/version/20260301' is not available on this server"
                )]
            )]
        );
        // a target version the server has is checked as it is, with no note
        let (kept, out) = ask(
            release,
            "http://snomed.info/sct",
            "22298006",
            "http://loinc.org/vs/LL360-9",
        );
        assert!(kept.is_empty(), "{out}");
        let (kept, _) = ask(
            release,
            "http://snomed.info/sct",
            "22298006",
            "http://loinc.org/vs",
        );
        assert_eq!(kept, [("LA14274-7".to_owned(), vec![])]);
    }
}

#[test]
#[ignore = "requires the SNOMED CT test edition 20250909"]
fn snomed_module_identifiers_imply_a_map_both_ways() {
    use fhirsmith_next::{edition::SCT, engine::execute};
    let catalog = edition_files::shared_catalog([edition_path("sct-test-20250909-lo")]);
    let edition = "http://snomed.info/xsct/31000003106/version/20250909";
    let map = format!("{edition}?fhir_cm=11010000107");
    let translate = |parameter: Value| {
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        execute(&catalog.view(vec![], &p), "ConceptMap", "translate", &p).unwrap()
    };
    let targets = |r: &Value| -> Vec<(String, String)> {
        r["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "match")
            .flat_map(|p| p["part"].as_array().unwrap().iter())
            .filter(|p| p["name"] == "concept")
            .map(|p| {
                (
                    p["valueCoding"]["system"].as_str().unwrap().to_owned(),
                    p["valueCoding"]["code"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let used = |r: &Value, name: &str| {
        r["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == name)
            .map(|p| p["valueUri"].clone())
    };
    // named by url, SNOMED CT to LOINC
    let r = translate(json!([
        {"name":"url","valueUri":map},
        {"name":"coding","valueCoding":{"system":SCT,"version":edition,"code":"254381010000105"}}
    ]));
    assert_eq!(targets(&r), [("http://loinc.org".into(), "2823-3".into())]);
    assert_eq!(used(&r, "used-conceptmap"), Some(json!(map)));
    // found from the target system, LOINC to SNOMED CT
    let r = translate(json!([
        {"name":"coding","valueCoding":{"system":"http://loinc.org","code":"2823-3"}},
        {"name":"targetSystem","valueUri":format!("{SCT}|{edition}")}
    ]));
    assert_eq!(targets(&r), [(SCT.into(), "254381010000105".into())]);
    assert_eq!(
        used(&r, "used-system"),
        Some(json!(format!("{SCT}|{edition}")))
    );
}

fn ndc_path(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| edition_files::scratch_dir().join(format!("fhirsmith-next/{default}")))
}

fn ndc_edition() -> PathBuf {
    edition_files::edition_dir().join("ndc-20261117-t1.db")
}

/// The converted NDC edition (tools/convert_ndc_edition.py) against the FHIRsmith NDC database
/// it was made from: an 11 digit code is a code of its own (answered as written, with its own
/// code-type and synonym), and with `fhirsmith_expansion_order` a filtered selection of any
/// size is listed as tx/cs/cs-ndc.js lists it: products, then packages, each in NDCKey order.
#[test]
#[ignore = "requires the converted NDC edition and FHIRsmith's NDC database"]
fn ndc_edition_answers_eleven_digit_codes_and_lists_in_fhirsmith_order() {
    use fhirsmith_next::engine::execute;
    use rusqlite::{Connection, OpenFlags};
    let edition = ndc_edition();
    let source = Connection::open_with_flags(
        ndc_path("FHIRSMITH_NDC_DB", "runs/task74/dl/ndc/ndc-20261117.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let e = Edition::open(&edition).unwrap();
    assert_eq!(
        (e.system.as_str(), e.version.as_str()),
        ("http://hl7.org/fhir/sid/ndc", "20261117")
    );
    let property = |fact: &Value, code: &str| -> Vec<String> {
        fact["property"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["code"] == code)
            .map(|p| p["valueString"].as_str().unwrap().to_owned())
            .collect()
    };
    // 49799000101 belongs to two packages: 49799-001-01 (listed) owns it.
    let eleven = e.lookup("49799000101").unwrap().unwrap();
    assert_eq!(eleven["code"], "49799000101");
    assert_eq!(property(&eleven, "code-type"), ["11-digit"]);
    assert_eq!(property(&eleven, "synonym"), ["49799-001-01"]);
    let winner = e.lookup("49799-001-01").unwrap().unwrap();
    assert_eq!(property(&winner, "code-type"), ["10-digit"]);
    assert_eq!(property(&winner, "synonym"), ["49799000101"]);
    assert_eq!(winner["display"], eleven["display"]);
    let loser = e.lookup("49799-0001-1").unwrap().unwrap();
    assert!(property(&loser, "synonym").is_empty());
    assert_eq!(loser["inactive"], true);
    assert!(property(&e.lookup("0006-5084").unwrap().unwrap(), "kind") == ["product"]);
    let probe = e
        .probe_codes(&["00006508401".into(), "0006-5084-01".into()])
        .unwrap();
    assert_eq!(probe["00006508401"], "00006508401");
    assert_eq!(probe["0006-5084-01"], "0006-5084-01");

    let catalog = edition_files::shared_catalog_ordered([&edition], true);
    let expand = |filters: Value, offset: usize, count: usize| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                {"system":"http://hl7.org/fhir/sid/ndc","filter":filters}]}}},
            {"name":"offset","valueInteger":offset},
            {"name":"count","valueInteger":count}]});
        let result = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        result["expansion"]["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| row["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let listed = |products: &str, packages: &str, offset: usize, count: usize| -> Vec<String> {
        let sql = format!(
            "SELECT code FROM (SELECT 0 s, p.NDCKey k, p.Code code FROM NDCProducts p WHERE {products} \
             UNION ALL SELECT 1, pkg.NDCKey, pkg.Code FROM NDCPackages pkg JOIN NDCProducts p ON p.NDCKey=pkg.ProductKey WHERE {packages}) \
             ORDER BY s, k LIMIT {count} OFFSET {offset}"
        );
        let mut q = source.prepare(&sql).unwrap();
        q.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    for (filters, products, packages) in [
        (json!([filter("kind", "=", "product")]), "1", "0"),
        (json!([filter("kind", "=", "package")]), "0", "1"),
        (
            json!([filter("category", "=", "BLA")]),
            "p.Category='BLA'",
            "p.Category='BLA'",
        ),
        (
            json!([filter("category", "in", "BLA,NDA")]),
            "p.Category IN ('BLA','NDA')",
            "p.Category IN ('BLA','NDA')",
        ),
        (
            json!([filter("inactive", "=", "true")]),
            "p.Active=0",
            "pkg.Active=0",
        ),
        (
            json!([filter("inactive", "=", "false")]),
            "p.Active=1",
            "pkg.Active=1",
        ),
    ] {
        for offset in [0, 4_999, 100_000, 359_990] {
            assert_eq!(
                expand(filters.clone(), offset, 20),
                listed(products, packages, offset, 20),
                "{filters} at {offset}"
            );
        }
    }
}

/// `code-type = 11-digit` lists the 11 digit codes, as aliases answered as written, in the order
/// and number tx/cs/cs-ndc.js lists them (each package that owns its 11 digit code, in NDCKey
/// order); a filter on an alias literal is decided by the alias's own value, any other filter by
/// its package. `10-digit` and `product` are unchanged.
#[test]
#[ignore = "requires the converted NDC edition and FHIRsmith's NDC database"]
fn ndc_code_type_filters_list_and_check_eleven_digit_codes() {
    use fhirsmith_next::engine::execute;
    use rusqlite::{Connection, OpenFlags};
    let edition = ndc_edition();
    let source = Connection::open_with_flags(
        ndc_path("FHIRSMITH_NDC_DB", "runs/task74/dl/ndc/ndc-20261117.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let catalog = edition_files::shared_catalog_ordered([&edition], true);
    let value_set = |filters: &Value| {
        json!({"resourceType":"ValueSet","status":"active","compose":{"include":[
            {"system":"http://hl7.org/fhir/sid/ndc","filter":filters}]}})
    };
    let expand = |filters: &Value, offset: usize, count: usize| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":value_set(filters)},
            {"name":"offset","valueInteger":offset},
            {"name":"count","valueInteger":count}]});
        let result = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        let codes = result["expansion"]["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| row["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        (result["expansion"]["total"].as_u64(), codes)
    };
    let member = |filters: &Value, code: &str| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":value_set(filters)},
            {"name":"coding","valueCoding":{"system":"http://hl7.org/fhir/sid/ndc","code":code}}]});
        let result = execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
        result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            == true
    };
    // cs-ndc.js #filterSpec and #fillFilterPage
    let listed = |sql: &str| -> Vec<String> {
        let mut q = source.prepare(sql).unwrap();
        q.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let owner = "pkg.NDCKey = (SELECT o.NDCKey FROM NDCPackages o WHERE o.Code11 = pkg.Code11 \
                 ORDER BY o.Active DESC, o.LastSeen DESC, o.NDCKey LIMIT 1)";
    let packages = |column: &str, wher: &str| {
        listed(&format!(
            "SELECT pkg.{column} FROM NDCPackages pkg JOIN NDCProducts p ON pkg.ProductKey = p.NDCKey \
             WHERE {wher} ORDER BY pkg.NDCKey"
        ))
    };
    let eleven = filter("code-type", "=", "11-digit");
    let active = filter("inactive", "=", "false");
    for (filters, expected) in [
        (json!([eleven]), packages("Code11", owner)),
        (
            json!([eleven, active]),
            packages("Code11", &format!("{owner} AND pkg.Active = 1")),
        ),
        (
            json!([active, eleven]),
            packages("Code11", &format!("{owner} AND pkg.Active = 1")),
        ),
        (
            json!([eleven, filter("category", "=", "BLA")]),
            packages("Code11", &format!("{owner} AND p.Category = 'BLA'")),
        ),
        (
            json!([filter("code-type", "=", "10-digit")]),
            packages("Code", "1"),
        ),
        (
            json!([filter("code-type", "=", "product")]),
            listed("SELECT Code FROM NDCProducts ORDER BY NDCKey"),
        ),
    ] {
        let total = expected.len();
        assert_eq!(expand(&filters, 0, 0).0, Some(total as u64), "{filters}");
        for offset in [0, 1, 4_999, total / 2, total.saturating_sub(7), total] {
            let end = (offset + 20).min(total);
            assert_eq!(
                expand(&filters, offset, 20).1,
                expected[offset.min(total)..end],
                "{filters} at {offset}"
            );
        }
    }
    // 00006508401 is package 0006-5084-01 of product 0006-5084; 49799000101 belongs to two
    // packages and means 49799-001-01.
    for (filters, eleven_digit, ten_digit, product) in [
        (json!([eleven]), true, false, false),
        (
            json!([filter("code-type", "=", "10-digit")]),
            false,
            true,
            false,
        ),
        (
            json!([filter("code-type", "=", "product")]),
            false,
            false,
            true,
        ),
        (json!([filter("kind", "=", "package")]), true, true, false),
        (
            json!([eleven, filter("kind", "=", "product")]),
            false,
            false,
            false,
        ),
        (json!([active, eleven]), true, false, false),
    ] {
        assert_eq!(member(&filters, "00006508401"), eleven_digit, "{filters}");
        assert_eq!(member(&filters, "0006-5084-01"), ten_digit, "{filters}");
        assert_eq!(member(&filters, "0006-5084"), product, "{filters}");
    }
    assert!(member(&json!([eleven]), "49799000101"));
    assert!(!member(&json!([eleven]), "49799-0001-1"));
    // The same through the edition's set read of listed codes (`filter_codes`).
    let e = Edition::open(&edition).unwrap();
    let codes: Vec<String> = ["00006508401", "0006-5084-01", "0006-5084", "49799000101"]
        .map(String::from)
        .into();
    for (filters, kept) in [
        (vec![eleven.clone()], vec!["00006508401", "49799000101"]),
        (
            vec![eleven.clone(), active.clone()],
            vec!["00006508401", "49799000101"],
        ),
        (
            vec![filter("code-type", "=", "10-digit")],
            vec!["0006-5084-01"],
        ),
        (
            vec![filter("kind", "=", "package")],
            vec!["00006508401", "0006-5084-01", "49799000101"],
        ),
    ] {
        let mut found: Vec<String> = e
            .filter_codes(&codes, &filters, false)
            .unwrap()
            .into_iter()
            .collect();
        found.sort();
        let mut kept: Vec<String> = kept.into_iter().map(String::from).collect();
        kept.sort();
        assert_eq!(found, kept, "{filters:?}");
    }
    // An include that lists codes and has filters selects both (as FHIRsmith and
    // tx.fhir.org do): the listed codes whatever the filter says, and the codes the
    // filters select. 0002-0013-03 is a package that is not listed.
    for (filters, ten_digit_unlisted) in [
        (json!([eleven]), false),
        (json!([filter("code-type", "=", "10-digit")]), true),
        (json!([filter("kind", "=", "package")]), true),
        (json!([filter("code-type", "=", "product")]), false),
    ] {
        let p = |code: &str| {
            json!({"resourceType":"Parameters","parameter":[
                {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                    {"system":"http://hl7.org/fhir/sid/ndc","filter":filters,"concept":[
                        {"code":"00006508401"},{"code":"0006-5084-01"},{"code":"0006-5084"}]}]}}},
                {"name":"coding","valueCoding":{"system":"http://hl7.org/fhir/sid/ndc","code":code}}]})
        };
        for (code, expected) in [
            ("00006508401", true),
            ("0006-5084-01", true),
            ("0006-5084", true),
            ("0002-0013-03", ten_digit_unlisted),
        ] {
            let p = p(code);
            let result =
                execute(&catalog.view(vec![], &p), "ValueSet", "validate-code", &p).unwrap();
            let found = result["parameter"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["name"] == "result")
                .unwrap()["valueBoolean"]
                == true;
            assert_eq!(found, expected, "{filters} {code}");
        }
    }
}

/// The NDC edition understands only cs-ndc.js's filters (`filter.supported`): any other
/// property, operator or value is FILTER_NOT_UNDERSTOOD (422), for `$expand` and
/// `$validate-code` alike, instead of a selection of no codes.
#[test]
#[ignore = "requires the converted NDC edition"]
fn ndc_filters_it_does_not_understand_are_errors() {
    use fhirsmith_next::engine::execute;
    let edition = ndc_edition();
    let catalog = edition_files::shared_catalog([edition]);
    let run = |filter: Value, operation: &str| {
        let mut p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                {"system":"http://hl7.org/fhir/sid/ndc","filter":[filter]}]}}},
            {"name":"count","valueInteger":0}]});
        if operation == "validate-code" {
            p["parameter"][1] = json!({"name":"coding",
                "valueCoding":{"system":"http://hl7.org/fhir/sid/ndc","code":"0006-5084-01"}});
        }
        execute(&catalog.view(vec![], &p), "ValueSet", operation, &p)
    };
    for (property, op, value) in [
        ("description", "=", "x"),
        ("synonym", "=", "00006508401"),
        ("trade-name", "=", "LIPFENDRA"),
        ("foo", "=", "x"),
        ("kind", "in", "package"),
        ("code-type", "=", "12-digit"),
        ("inactive", "=", "maybe"),
        ("category", "regex", "B.*"),
        ("concept", "is-a", "0006-5084"),
        ("code", "=", "0006-5084-01"),
    ] {
        for operation in ["expand", "validate-code"] {
            let e = run(filter(property, op, value), operation)
                .expect_err(&format!("{operation} {property} {op} {value}"));
            assert_eq!(e.status, 422);
            assert_eq!(
                e.message,
                format!("The filter \"{property} {op} {value}\" is not understood or supported")
            );
            assert!(
                e.outcome().to_string().contains("FILTER_NOT_UNDERSTOOD"),
                "{}",
                e.outcome()
            );
        }
    }
    for (property, op, value, total) in [
        ("category", "in", "BLA, NDA,", 95_215),
        ("kind", "=", "package", 689_213),
        ("inactive", "=", "true", 653_541),
        ("code-type", "=", "11-digit", 689_093),
    ] {
        let result = run(filter(property, op, value), "expand").unwrap();
        assert_eq!(
            result["expansion"]["total"], total,
            "{property} {op} {value}"
        );
        assert!(run(filter(property, op, value), "validate-code").is_ok());
    }
}

/// LOINC understands only the filters FHIRsmith's LOINC provider evaluates (cs-loinc.js
/// `#executeFilterQuery`, the sqlite-v2 engine's `loincKnows`): any other, `not-in` on a
/// property, `code regex`, is FILTER_NOT_UNDERSTOOD (422), for `$expand` and `$validate-code`
/// alike (JS f394a293 and fba0dcd3 on LOINC 2.83, task 97). `refset =` stays answered, as the
/// official LOINC answer-list tests expect (JS refuses it).
#[test]
#[ignore = "requires pinned LOINC edition database"]
fn loinc_filters_fhirsmith_does_not_evaluate_are_errors() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let run = |filter: Value, operation: &str| {
        let mut p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                {"system":"http://loinc.org","filter":[filter]}]}}},
            {"name":"count","valueInteger":0}]});
        if operation == "validate-code" {
            p["parameter"][1] = json!({"name":"coding",
                "valueCoding":{"system":"http://loinc.org","code":"8867-4"}});
        }
        execute(&catalog.view(vec![], &p), "ValueSet", operation, &p)
    };
    for (property, op, value) in [
        ("ORDER_OBS", "not-in", "Both"),
        ("COMPONENT", "not-in", "LP14082-9"),
        ("STATUS", "not-in", "ACTIVE"),
        ("STATUS", "exists", "true"),
        ("STATUS", "=", "Foo"),
        ("code", "regex", "8867.*"),
        ("concept", "not-in", "8867-4"),
        ("concept", "generalizes", "8867-4"),
        ("inactive", "=", "false"),
        ("LIST", "=", "LL9999999-9"),
        ("COMPONENT", "exists", "maybe"),
        ("copyright", "=", "Other"),
        ("display", "regex", "Heart.*"),
        // (Rust's own `refset` filter goes, docs/format-round4-spec.md 7.2 and section 11
        // row 35: not a LOINC filter, as in FHIRsmith's LOINC provider)
        ("refset", "=", "LL360-9"),
    ] {
        for operation in ["expand", "validate-code"] {
            let e = run(filter(property, op, value), operation)
                .expect_err(&format!("{operation} {property} {op} {value}"));
            assert_eq!(e.status, 422);
            assert_eq!(
                e.message,
                format!("The filter \"{property} {op} {value}\" is not understood or supported")
            );
            assert!(e.outcome().to_string().contains("FILTER_NOT_UNDERSTOOD"));
        }
    }
    for (property, op, value) in [
        ("ORDER_OBS", "=", "Both"),
        ("ORDER_OBS", "exists", "false"),
        ("COMPONENT", "regex", "Heart.*"),
        ("STATUS", "=", "ACTIVE"),
        ("concept", "is-a", "LP14082-9"),
        ("code", "=", "8867-4"),
        ("ancestor", "in", "LP14082-9"),
        ("answers-for", "in", "LL360-9"),
        ("copyright", "=", "LOINC"),
        ("LIST", "=", "LL360-9"),
    ] {
        for operation in ["expand", "validate-code"] {
            assert!(
                run(filter(property, op, value), operation).is_ok(),
                "{operation} {property} {op} {value}"
            );
        }
    }
}

/// LOINC filters as FHIRsmith's LOINC provider evaluates them: `answers-for in` is the union
/// of `=` each value, a CLASSTYPE regex matches the class names, and a relationship type the
/// importer creates that this release has no rows of selects nothing (`exists false`: every
/// code) (JS f394a293 and fba0dcd3 on LOINC 2.83, task 97).
#[test]
#[ignore = "requires pinned LOINC edition database"]
fn loinc_filter_semantics_as_fhirsmith() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let total = |filters: Value| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":[
                {"system":"http://loinc.org","filter":filters}]}}},
            {"name":"count","valueInteger":0}]});
        execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap()["expansion"]["total"]
            .as_u64()
            .unwrap()
    };
    let one = |p: &str, op: &str, v: &str| total(json!([filter(p, op, v)]));
    assert_eq!(
        one("answers-for", "in", "LL360-9"),
        one("answers-for", "=", "LL360-9")
    );
    assert!(one("answers-for", "in", "LL360-9") > 0);
    assert_eq!(
        one("CLASSTYPE", "regex", "Lab.*"),
        one("CLASSTYPE", "=", "1")
    );
    assert!(one("CLASSTYPE", "regex", "Lab.*") > 0);
    assert_eq!(one("CLASSTYPE", "regex", "1"), 0);
    assert_eq!(one("time-modifier", "=", "LP1-1"), 0);
    assert_eq!(one("time-modifier", "exists", "false"), total(json!([])));
}

/// An enumerated include answers each NDC code as written, an 11 digit code with its package's
/// display, as tx.fhir.org does (`runs/task75/enumerated-compose.json`), and a code is a member
/// only as written; the whole system is listed in the stored walk, products then packages,
/// each in NDCKey order, inactive codes in place.
#[test]
#[ignore = "requires the converted NDC edition and FHIRsmith's NDC database"]
fn ndc_enumerated_codes_and_whole_system_order() {
    use fhirsmith_next::engine::execute;
    use rusqlite::{Connection, OpenFlags};
    let edition = ndc_edition();
    let source = Connection::open_with_flags(
        ndc_path("FHIRSMITH_NDC_DB", "runs/task74/dl/ndc/ndc-20261117.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let catalog = edition_files::shared_catalog_ordered([edition], true);
    let include = |concepts: &[&str]| {
        let mut include = json!({"system":"http://hl7.org/fhir/sid/ndc"});
        if !concepts.is_empty() {
            include["concept"] = concepts.iter().map(|c| json!({"code": c})).collect();
        }
        json!({"resourceType":"ValueSet","status":"active","compose":{"include":[include]}})
    };
    let run = |operation: &str, mut p: Value| {
        p = json!({"resourceType":"Parameters","parameter":p});
        execute(&catalog.view(vec![], &p), "ValueSet", operation, &p).unwrap()
    };
    let listed = ["00006508401", "0006-5084-01", "0006-5084", "49799000101"];
    let result = run(
        "expand",
        json!([{"name":"valueSet","resource":include(&listed)}]),
    );
    let rows: Vec<(String, String)> = result["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["code"].as_str().unwrap().to_owned(),
                r["display"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let package = "LIPFENDRA, 30 TABLET, FILM COATED in 1 BOTTLE (0006-5084-01) (package)";
    assert_eq!(
        rows,
        [
            ("00006508401", package),
            ("0006-5084-01", package),
            ("0006-5084", "LIPFENDRA (product)"),
            (
                "49799000101",
                "Oxygen, 170 L in 1 CYLINDER (49799-001-01) (package)"
            ),
        ]
        .map(|(c, d)| (c.to_owned(), d.to_owned()))
    );
    for (code, member) in [
        ("00006508401", true),
        ("0006-5084-01", false),
        ("49799-001-01", false),
    ] {
        let result = run(
            "validate-code",
            json!([{"name":"valueSet","resource":include(&["00006508401", "0006-5084"])},
                {"name":"coding","valueCoding":{"system":"http://hl7.org/fhir/sid/ndc","code":code}}]),
        );
        let answer = result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "result")
            .unwrap()["valueBoolean"]
            .clone();
        assert_eq!(answer, member, "{code}");
    }
    let walk = |offset: usize| -> Vec<String> {
        let mut q = source
            .prepare(
                "SELECT code FROM (SELECT 0 s, NDCKey k, Code code FROM NDCProducts \
                 UNION ALL SELECT 1, NDCKey, Code FROM NDCPackages) ORDER BY s, k LIMIT 10 OFFSET ?",
            )
            .unwrap();
        q.query_map([offset], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    for offset in [0, 360_480, 700_000, 1_049_690] {
        let result = run(
            "expand",
            json!([{"name":"valueSet","resource":include(&[])},
                {"name":"offset","valueInteger":offset},{"name":"count","valueInteger":10}]),
        );
        let codes: Vec<String> = result["expansion"]["contains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["code"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(codes, walk(offset), "whole system at {offset}");
    }
}

fn english_synonyms<'a>(fact: &'a Value, kind: &str) -> Vec<(&'a str, &'a str)> {
    fact[kind]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| {
            d["language"].as_str().is_some_and(|l| l.starts_with("en"))
                && d["use"]["code"] == "900000000000013009"
        })
        .map(|d| {
            (
                d["language"].as_str().unwrap(),
                d["value"].as_str().unwrap(),
            )
        })
        .collect()
}

// An expansion lists, per language, the synonym preferred in the first display reference
// set of the edition (meta displayContexts: International US English; Netherlands US then
// GB English), and the other dialect's preferred term under that dialect's tag where it is
// a different term (FHIRsmith main, cs-snomed.js designations(), significantOnly).
#[test]
#[ignore = "requires pinned SNOMED International and Netherlands editions"]
fn expansion_lists_the_display_dialect_synonym_then_other_dialects_by_tag() {
    for (file, code, us, gb) in [
        (
            "sct-intl-20250201-lo",
            "394577000",
            "Anesthetics",
            "Anaesthetics",
        ),
        (
            "sct-nl-20260930-lo",
            "42665001",
            "Long term care facility",
            "Nursing home",
        ),
        ("sct-nl-20260930-lo", "732978007", "Ampule", "Ampoule"),
    ] {
        let f = open(file).lookup(code).unwrap().unwrap();
        assert_eq!(
            english_synonyms(&f, "_expansionDesignation"),
            [("en", us), ("en-GB", gb)],
            "{file} {code}"
        );
    }
    // one preferred term for both dialects: listed once
    let f = open("sct-nl-20260930-lo")
        .lookup("74400008")
        .unwrap()
        .unwrap();
    assert_eq!(
        english_synonyms(&f, "_expansionDesignation"),
        [("en", "Appendicitis")]
    );
}

// $lookup lists the synonyms preferred in the edition's display reference sets in the order
// of those sets (meta displayContexts), not in release order: in the Netherlands edition (US
// then GB English) the US term comes first, so a request for plain `en` that takes the first
// English synonym gets the edition's display (FHIRsmith main, cs-snomed.js designations()).
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn lookup_lists_preferred_synonyms_in_display_reference_set_order() {
    let e = open("sct-nl-20260930-lo");
    for (code, us, gb) in [
        ("42665001", "Long term care facility", "Nursing home"),
        ("732978007", "Ampule", "Ampoule"),
    ] {
        let f = e.lookup(code).unwrap().unwrap();
        let synonyms: Vec<&str> = english_synonyms(&f, "designation")
            .into_iter()
            .map(|(_, term)| term)
            .collect();
        assert_eq!(synonyms[..2], [us, gb], "{code}");
    }
}

// A ValueSet that names the concept with a display of its own: validating it with
// displayLanguage=en reports the edition's English display, the term the first display
// reference set prefers (Swiss and Netherlands editions: US English), not whichever
// dialect's synonym is first in release order.
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn value_set_display_in_plain_english_is_the_display_dialect_term() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("sct-nl-20260930-lo")]);
    let sct = "http://snomed.info/sct";
    for (language, expected) in [("en", "Ampule"), ("en-US", "Ampule"), ("en-GB", "Ampoule")] {
        let params = json!({"resourceType":"Parameters","parameter":[
            {"name":"code","valueCode":"732978007"},
            {"name":"system","valueUri":sct},
            {"name":"displayLanguage","valueString":language},
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":sct,"concept":[{"code":"732978007",
                    "display":"Ampule (unit of presentation)"}]}]}}}
        ]});
        let out = execute(
            &catalog.view(vec![], &params),
            "ValueSet",
            "validate-code",
            &params,
        )
        .unwrap();
        let display = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "display")
            .and_then(|p| p["valueString"].as_str())
            .unwrap_or_else(|| panic!("{out}"));
        assert_eq!(display, expected, "displayLanguage {language}");
    }
}

// The list of valid displays in a wrong-display message tags the second preferred English
// synonym with the dialect that prefers it (FHIRsmith main, cs-snomed.js designations():
// the first stands for `en`), and the count is the number of displays listed.
#[test]
#[ignore = "requires pinned SNOMED Netherlands edition"]
fn wrong_display_message_tags_the_other_dialect_term() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("sct-nl-20260930-lo")]);
    let params = json!({"resourceType":"Parameters","parameter":[
        {"name":"coding","valueCoding":{"system":"http://snomed.info/sct","code":"59181002","display":"zuurstofmeter"}},
        {"name":"displayLanguage","valueString":"en"},
        {"name":"lenient-display-validation","valueBoolean":true}
    ]});
    let out = execute(
        &catalog.view(vec![], &params),
        "CodeSystem",
        "validate-code",
        &params,
    )
    .unwrap()
    .to_string();
    assert!(
        out.contains("one of 6 choices: 'Oxygen analyzer' (en), 'Oxygen analyser' (en-GB), "),
        "{out}"
    );
}

/// NDC `kind` selects products or packages but is not a property of the concept: tx/cs/cs-ndc.js
/// `extendLookup` never reports it, for `property=*` or `property=kind`.
#[test]
#[ignore = "requires the converted NDC edition"]
fn ndc_lookup_does_not_report_kind() {
    use fhirsmith_next::engine::execute;
    let edition = ndc_edition();
    let catalog = edition_files::shared_catalog([edition]);
    for property in ["*", "kind", "code-type"] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"http://hl7.org/fhir/sid/ndc"},
            {"name":"code","valueCode":"46016-3672"},
            {"name":"property","valueCode":property}]});
        let result = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let codes: Vec<&str> = result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "property")
            .filter_map(|p| p["part"][0]["valueCode"].as_str())
            .collect();
        assert!(!codes.contains(&"kind"), "{property}: {codes:?}");
        assert_eq!(
            codes.contains(&"code-type"),
            property != "kind",
            "{property}: {codes:?}"
        );
    }
}

/// A LOINC name in another language (LONG_COMMON_NAME, LinguisticVariantDisplayName) is not a
/// display there, so a `$lookup` in that language warns that the display falls back, naming the
/// language of the display shown (tx/workers/lookup.js with designations.js isDisplay); a
/// language the preferredForLanguage display covers gets no warning.
#[test]
#[ignore = "requires pinned LOINC edition database"]
fn loinc_lookup_in_a_language_without_a_display_warns() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let warning = |language: &str| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"http://loinc.org"},
            {"name":"code","valueCode":"75020-8"},
            {"name":"displayLanguage","valueCode":language}]});
        let result = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "warning")
            .map(|p| p["valueString"].as_str().unwrap().to_owned())
    };
    assert_eq!(
        warning("de").as_deref(),
        Some(
            "There is no display in the language 'de' for the code '75020-8' in http://loinc.org|2.83, so the display is in the default language 'de-AT'"
        )
    );
    assert!(warning("fr").is_some_and(|w| w.ends_with("'fr-FR'")));
    assert_eq!(warning("en"), None);
    assert_eq!(warning("en-US"), None);
}

/// ICD-11 `residual` (other / unspecified) is read by tx/cs/cs-icd11.js but never reported by
/// its `extendLookup`, for `property=*` or `property=residual`; the edition marks it `named`.
#[test]
#[ignore = "requires the converted ICD-11 editions"]
fn icd11_lookup_does_not_report_residual() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([icd11_edition("mms")]);
    for property in ["*", "residual", "classKind"] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"system","valueUri":"http://id.who.int/icd/release/11/mms"},
            {"name":"code","valueCode":"1062820800/unspecified"},
            {"name":"property","valueCode":property}]});
        let result = execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap();
        let codes: Vec<&str> = result["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["name"] == "property")
            .filter_map(|p| p["part"][0]["valueCode"].as_str())
            .collect();
        assert!(!codes.contains(&"residual"), "{property}: {codes:?}");
        assert_eq!(
            codes.contains(&"classKind"),
            property != "residual",
            "{property}: {codes:?}"
        );
    }
}

fn sct_lookup(file: &str, code: &str, extra: &[Value]) -> Value {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path(file)]);
    let mut parameter = vec![
        json!({"name":"system","valueUri":"http://snomed.info/sct"}),
        json!({"name":"code","valueCode":code}),
    ];
    parameter.extend(extra.iter().cloned());
    let p = json!({"resourceType":"Parameters","parameter":parameter});
    execute(&catalog.view(vec![], &p), "CodeSystem", "lookup", &p).unwrap()
}

/// A SNOMED CT `$lookup` lists retired text definitions too, among the other designations in
/// rank and release order (cs-snomed.js designations(); upstream main fba0dcd3 and sqlite-v2
/// f394a293 on 20260701: 224571005 has an inactive and an active definition).
#[test]
#[ignore = "requires the edition fixtures"]
fn snomed_lookup_lists_retired_definitions_in_order() {
    let out = sct_lookup("sct-intl-20260701-lo", "224571005", &[]);
    let designations: Vec<(String, Option<String>)> = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "designation")
        .map(|d| {
            let part = |name: &str| {
                d["part"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|x| x["name"] == name)
                    .cloned()
            };
            (
                part("use").unwrap()["valueCoding"]["code"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                part("status").map(|s| s["valueCode"].as_str().unwrap().to_owned()),
            )
        })
        .collect();
    let inactive = Some("inactive".to_owned());
    assert_eq!(
        designations,
        vec![
            ("900000000000013009".to_owned(), None),
            ("900000000000003001".to_owned(), None),
            ("900000000000550004".to_owned(), inactive),
            ("900000000000550004".to_owned(), None),
        ]
    );
}

/// SNOMED CT concrete values come after the attribute relationships, by attribute code
/// (sqlite-v2 snomed.js extendLookup; upstream main fba0dcd3 gives the same order).
#[test]
#[ignore = "requires the edition fixtures"]
fn snomed_lookup_lists_concrete_values_by_attribute() {
    let out = sct_lookup("sct-intl-20260701-lo", "322225002", &[]);
    let codes: Vec<&str> = out["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["name"] == "property")
        .filter_map(|p| p["part"][0]["valueCode"].as_str())
        .collect();
    assert!(
        codes.ends_with(&["1142135004", "1142136003", "1142139005"]),
        "{codes:?}"
    );
}

/// FHIRsmith warns about a `displayLanguage` for SNOMED CT whatever the language: none of its
/// designations is a display (each has a use), so `lookup.js` finds none in the language,
/// `en` included. The language list is restated by quality.
#[test]
#[ignore = "requires the edition fixtures"]
fn snomed_lookup_warns_for_every_display_language() {
    for (asked, restated) in [("en", "en"), ("de;q=0.5,fr", "fr, de; q=0.5")] {
        let out = sct_lookup(
            "sct-intl-20260701-lo",
            "22298006",
            &[json!({"name":"displayLanguage","valueCode":asked})],
        );
        let warning = out["parameter"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "warning")
            .unwrap_or_else(|| panic!("{asked}: {out}"));
        assert!(
            warning["valueString"]
                .as_str()
                .unwrap()
                .starts_with(&format!(
                    "There is no display in the language '{restated}' "
                )),
            "{warning}"
        );
    }
}

/// A SNOMED CT text filter with no language asked for searches the edition's default
/// language (code_system.default_language) when it has descriptions in it, as the sqlite-v2
/// engine (provider.js _sctFilterLanguage): the Spanish edition is searched in Spanish.
#[test]
#[ignore = "requires the converted Spanish SNOMED CT edition"]
fn snomed_text_filter_searches_the_edition_default_language() {
    use fhirsmith_next::engine::execute;
    let edition = icd11_edition("x").with_file_name("sct-es-20250510.db");
    let catalog = edition_files::shared_catalog([edition]);
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"url","valueUri":"http://snomed.info/sct?fhir_vs"},
        {"name":"filter","valueString":"fiebre"},
        {"name":"count","valueInteger":3}]});
    let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert_eq!(
        out["expansion"]["contains"][0]["code"], "386661006",
        "{out}"
    );
}

/// FHIRsmith (sqlite-v2 provider.js findImplicitConceptMaps) finds LOINC's maps into LOINC by
/// its url alone: `ConceptMap/$translate` from RxNorm to `http://loinc.org|2.82` is answered by
/// the default edition's map, and `$validate-code` reads it for a LOINC coding with a version.
#[test]
#[ignore = "requires pinned LOINC 2.83 and 2.82 and RxNorm 03022026 editions"]
fn loinc_maps_into_a_loinc_version_are_the_default_editions() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([
        edition_path("loinc-2.83-ko"),
        edition_path("loinc-2.82"),
        edition_path("rxnorm-03022026-disp"),
    ]);
    let rxnorm = "http://www.nlm.nih.gov/research/umls/rxnorm";
    for target in ["http://loinc.org|2.82", "http://loinc.org|9.99"] {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"sourceCoding","valueCoding":{"system":rxnorm,"code":"161"}},
            {"name":"targetSystem","valueUri":target}]});
        let out = execute(&catalog.view(vec![], &p), "ConceptMap", "translate", &p).unwrap();
        let text = out.to_string();
        assert!(
            text.contains("LP14712-1") && text.contains("http://loinc.org|2.83"),
            "{out}"
        );
    }
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"codeableConcept","valueCodeableConcept":{"coding":[
            {"system":rxnorm,"code":"161"},{"system":"http://loinc.org","code":"2345-7","version":"2.82"}]}}]});
    let out = execute(&catalog.view(vec![], &p), "CodeSystem", "validate-code", &p).unwrap();
    assert!(
        out.to_string().contains(
            "the ConceptMap http://loinc.org/cm/rxnorm maps http://www.nlm.nih.gov/research/umls/rxnorm#161 to LP14712-1"
        ),
        "{out}"
    );
}

/// LOINC rows that list no property read no relations (Edition::bulk_without_properties),
/// in a flat page and in a whole expansion whose native rows are not nested: they keep the
/// STATUS a row shows when it is not active, and their designations, as the full facts do.
#[test]
#[ignore = "requires the pinned LOINC 2.83 edition"]
fn loinc_rows_without_properties_keep_status_and_designations() {
    use fhirsmith_next::engine::execute;
    let catalog = edition_files::shared_catalog([edition_path("loinc-2.83-ko")]);
    let rows = |extra: Vec<Value>| {
        let mut parameter = vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
            "compose":{"include":[{"system":"http://loinc.org","concept":[{"code":"LP173482-3"},{"code":"2345-7"}]}]}}}),
        ];
        parameter.extend(extra);
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        out["expansion"]["contains"].as_array().unwrap().clone()
    };
    let status = |row: &Value| row.to_string().contains("\"DEPRECATED\"");
    let designations = json!({"name":"includeDesignations","valueBoolean":true});
    for (extra, with_designations) in [
        (vec![], false),
        (vec![designations.clone()], true),
        (
            vec![designations, json!({"name":"count","valueInteger":1})],
            true,
        ),
    ] {
        let rows = rows(extra);
        assert!(
            status(&rows[0]) && rows[1..].iter().all(|r| !status(r)),
            "{rows:?}"
        );
        assert_eq!(
            rows[0]["designation"].is_array(),
            with_designations,
            "{rows:?}"
        );
    }
    let with_property = rows(vec![json!({"name":"property","valueString":"STATUS"})]);
    assert!(status(&with_property[0]));
}

/// An expansion's rows and parameters with `designation` selectors are those without them,
/// with the designations the selectors do not match left out: selectors pushed into the fact
/// read must not change which designations the row logic skips or deduplicates.
fn selected_rows_match_filtered_rows(
    catalog: &std::sync::Arc<fhirsmith_next::Catalog>,
    system: &str,
    codes: &[&str],
    selector: &str,
    language: &str,
) {
    use fhirsmith_next::engine::execute;
    let expand = |selector: Option<&str>| {
        let concepts: Vec<Value> = codes.iter().map(|c| json!({"code":c})).collect();
        let mut parameter = vec![
            json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":[{"system":system,"concept":concepts}]}}}),
            json!({"name":"includeDesignations","valueBoolean":true}),
        ];
        if let Some(selector) = selector {
            parameter.push(json!({"name":"designation","valueString":selector}));
        }
        let p = json!({"resourceType":"Parameters","parameter":parameter});
        let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        let mut parameters: Vec<Value> = out["expansion"]["parameter"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p["name"] != "designation")
            .collect();
        parameters.sort_by_key(|p| p.to_string());
        (out["expansion"]["contains"].clone(), parameters)
    };
    let (mut expected, expected_parameters) = expand(None);
    for row in expected.as_array_mut().unwrap() {
        if let Some(list) = row.get_mut("designation").and_then(Value::as_array_mut) {
            list.retain(|d| d["language"] == language);
            if list.is_empty() {
                row.as_object_mut().unwrap().remove("designation");
            }
        }
    }
    let (rows, parameters) = expand(Some(selector));
    assert_eq!(rows, expected, "{system} designation={selector}");
    assert_eq!(
        parameters, expected_parameters,
        "{system} designation={selector}"
    );
}

/// ICD-11 (designations of use preferredForLanguage): a `designation` selector for a
/// language keeps that language's preferred title when its text is the row display. The row
/// skips only the first preferred designation equal to the display, the English title; a
/// fact read narrowed to Spanish once made the Spanish title that first one (task 188).
#[test]
#[ignore = "requires the converted ICD-11 MMS edition"]
fn icd11_designation_selector_keeps_the_title_equal_to_the_display() {
    let catalog = edition_files::shared_catalog([icd11_edition("mms")]);
    // Spanish titles equal to the English ones (Giardiasis, Tuberculosis), and one that differs
    selected_rows_match_filtered_rows(
        &catalog,
        "http://id.who.int/icd/release/11/mms",
        &["433310499", "2072728114", "1025169562"],
        "es",
        "es",
    );
}

/// SNOMED CT with a supplement in force: a supplement designation that repeats one of the
/// concept's own terms is not listed again and does not make the supplement used, with or
/// without a `designation` selector (task 188: with a selector the fact read once held no
/// native terms to compare against, and the supplement was reported used).
#[test]
#[ignore = "requires the pinned SNOMED CT edition"]
fn snomed_supplement_copy_of_a_term_is_not_used_with_a_designation_selector() {
    use fhirsmith_next::Catalog;
    let sct = "http://snomed.info/sct";
    let synonym = json!({"system":sct,"code":"900000000000013009","display":"Synonym"});
    let layer = json!({"resourceType":"CodeSystem","url":"urn:test:sct-copy","version":"1",
        "status":"active","content":"supplement","supplements":sct,
        "concept":[{"code":"22298006","designation":[
            {"language":"en","use":synonym,"value":"Heart attack"},
            {"language":"en","use":synonym,"value":"Myocardial infarction"}]}]});
    let catalog = std::sync::Arc::new(
        Catalog::load(vec![edition_path("sct-intl-20250201-lo")], vec![layer])
            .unwrap()
            .with_global_supplements(&["urn:test:sct-copy|1".into()])
            .unwrap(),
    );
    selected_rows_match_filtered_rows(&catalog, sct, &["22298006", "404684003"], "en", "en");
}

/// An exclude of a value set that takes a whole SNOMED CT edition removes the codes that
/// value set expands to, the active ones (FHIRsmith tx/workers/expand.js excludeValueSet;
/// as 9173fc0 pages a run of filter includes): the edition's inactive codes stay. Task 186
/// once removed every code the value set accepts, inactive ones too (task 188).
#[test]
#[ignore = "requires the SNOMED CT test edition"]
fn exclude_of_a_whole_snomed_value_set_removes_what_it_expands_to() {
    use fhirsmith_next::{Catalog, engine::execute};
    let sct = "http://snomed.info/sct";
    let version = "http://snomed.info/xsct/31000003106/version/20250909";
    let whole = json!({"resourceType":"ValueSet","url":"urn:test:whole-sct","status":"active",
        "compose":{"include":[{"system":sct}]}});
    let catalog = std::sync::Arc::new(
        Catalog::load(vec![edition_path("sct-test-20250909-lo")], vec![whole]).unwrap(),
    );
    let codes = |include: Value, exclude: Value| {
        let p = json!({"resourceType":"Parameters","parameter":[
            {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                "compose":{"include":include,"exclude":exclude}}}]});
        let out = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
        out["expansion"]["contains"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| c["code"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let inactive = json!({"system":sct,"version":version,"filter":[filter("inactive","=","true")]});
    let finding =
        json!({"system":sct,"version":version,"filter":[filter("concept","is-a","404684003")]});
    let all_inactive = codes(json!([inactive]), json!([]));
    assert_eq!(all_inactive.len(), 7);
    let excluded = json!([{"valueSet":["urn:test:whole-sct"]}]);
    assert_eq!(codes(json!([inactive]), excluded.clone()), all_inactive);
    assert_eq!(codes(json!([inactive, finding]), excluded), all_inactive);
}

#[test]
#[ignore = "requires the SNOMED CT test edition 20250909"]
fn snomed_filter_values_and_unknown_codes_follow_the_provider_contract() {
    use fhirsmith_next::{Catalog, edition::SCT, engine::execute};
    use std::sync::Arc;
    let path = edition_path("sct-test-20250909-lo");
    for strict in [false, true] {
        let catalog = Arc::new(
            Catalog::load(vec![path.clone()], vec![])
                .unwrap()
                .with_errors_for_invalid_codes(strict),
        );
        let run = |op: &str, filter: Value| {
            let mut include = vec![json!({"system":SCT,"filter":[filter]})];
            if op == "expand" {
                include.insert(0, json!({"system":SCT,"concept":[{"code":"64572001"}]}));
            }
            let mut params = vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":include}}}),
            ];
            if op == "validate-code" {
                params
                    .push(json!({"name":"coding","valueCoding":{"system":SCT,"code":"64572001"}}));
            }
            let p = json!({"resourceType":"Parameters","parameter":params});
            execute(&catalog.view(vec![], &p), "ValueSet", op, &p)
        };
        for f in [
            filter("concept", "is-not-a", "22298006"),
            filter("moduleId", "=", "22298006"),
            filter("363698007", "=", "22298006"),
            filter("22298006", "=", "11204002"),
        ] {
            let result = run("expand", f.clone());
            if strict {
                let e = result.unwrap_err();
                assert_eq!(e.status, 422);
                assert!(
                    e.outcome()
                        .to_string()
                        .contains("VALUESET_EXPANSION_FILTER_UNKNOWN_CODE_ERROR")
                );
            } else {
                let answer = result.unwrap();
                assert_eq!(answer["expansion"]["contains"].as_array().unwrap().len(), 1);
                assert!(
                    answer
                        .to_string()
                        .contains("VALUESET_EXPANSION_FILTER_UNKNOWN_CODE")
                );
            }
            let result = run("validate-code", f).unwrap();
            assert!(result.to_string().contains("22298006"), "{result}");
            assert!(
                result["parameter"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p["name"] == "result" && p["valueBoolean"] == false)
            );
        }
        for op in ["expand", "validate-code"] {
            for (f, id) in [
                (
                    filter("concept", "in", "64572001,900000000000509007"),
                    "SNOMED_REFSET_NOT_CONCEPTS",
                ),
                (
                    filter("concept", "is-a", "bad"),
                    "VALUESET_BAD_FILTER_VALUE_CODE",
                ),
                (
                    filter("moduleId", "=", "abc"),
                    "VALUESET_BAD_FILTER_VALUE_CODE",
                ),
                (
                    filter("363698007", "=", "#4000"),
                    "VALUESET_BAD_FILTER_VALUE_CODE",
                ),
                (
                    filter("22298006", "=", "bad"),
                    "VALUESET_BAD_FILTER_VALUE_CODE",
                ),
            ] {
                let e = run(op, f).unwrap_err();
                assert_eq!(e.status, 422, "{e:?}");
                assert!(e.outcome().to_string().contains(id), "{e:?}");
            }
        }
        for value in ["4000", " #4000 ", "123456", "500.5"] {
            let r = run("expand", filter("1142135004", "=", value)).unwrap();
            assert_eq!(
                r.to_string().contains("329238006"),
                value.contains("4000"),
                "{r}"
            );
            assert!(!r.to_string().contains("FILTER_UNKNOWN_CODE"));
        }
    }
}

#[test]
#[ignore = "requires the SNOMED CT test edition 20250909"]
fn twenty_distinct_ecl_refinements_can_share_a_compose() {
    use fhirsmith_next::{edition::SCT, engine::execute};
    let catalog = edition_files::shared_catalog([edition_path("sct-test-20250909-lo")]);
    let include: Vec<_> = (1..=20)
        .map(|k| {
            let text = format!("< 404684003 : {{ [1..{k}] 363698007 = << 123037004 }}");
            json!({"system":SCT,"filter":[filter("constraint","=",&text)]})
        })
        .collect();
    let p = json!({"resourceType":"Parameters","parameter":[
        {"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active","compose":{"include":include}}},
        {"name":"count","valueInteger":1000}
    ]});
    let r = execute(&catalog.view(vec![], &p), "ValueSet", "expand", &p).unwrap();
    assert_eq!(r["expansion"]["contains"].as_array().unwrap().len(), 758);
}
