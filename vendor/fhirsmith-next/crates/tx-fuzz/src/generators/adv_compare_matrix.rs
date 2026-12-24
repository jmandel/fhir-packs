//! Deterministic `ValueSet/$compare` matrix (`compare_matrix_deep`, alias `cmpx`).
//!
//! A curated cross-product of how two value sets can relate, built so that every branch of
//! FHIRsmith `tx/workers/compare.js` (and its Rust port, `src/engine/compare.rs`) is reached:
//! the include-by-include quick path (full systems, concept lists, single and multiple
//! filters, `is-a` subsumption in single and multi-parent hierarchies), the fall back to the
//! two expansions (exclusions, imports, version skew, `versionNeeded`, `activeOnly`,
//! `displayLanguage`), and the errors (`lockedDate`, modifier extensions, missing / unknown /
//! misnamed parameters). Requests go as JSON `Parameters`, as FHIR XML `Parameters`, as `GET`
//! queries, and to the instance-level `ValueSet/{id}/$compare`.
//!
//! The matrix is the same for every seed; `scale` only adds seeded random concept-list pairs.

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, ADMIN_GENDER_VS, LOINC, SCT, UCUM, case_raw, ecl_implicit_url, first_edition,
    p_bool, p_canon_rel, p_code, p_res, p_str, p_uri, params, qs, vcl_implicit_url,
};

pub const FAM: &str = "compare_matrix_deep";
pub const ALIAS: &str = "cmpx";

const CS_A: &str = "urn:cmpx:a";
const CS_M: &str = "urn:cmpx:m";
const CS_PFX: &str = "urn:cmpx:a-ext";
const CS_VN: &str = "urn:cmpx:vn";
const CS_BIG: &str = "urn:cmpx:big";
const CS_UNKNOWN: &str = "urn:cmpx:not-loaded";
const EXT_SUPPLEMENT: &str = "http://hl7.org/fhir/StructureDefinition/valueset-supplement";

/// Codes whose order differs between byte order and JavaScript `localeCompare` (ICU) order:
/// punctuation, digits, case pairs and accented letters.
const SORT_CODES: &[&str] = &[
    "_abs",
    "x_1",
    "x1",
    "x-1",
    "X2",
    "x.3",
    "\u{e9}clair",
    "eagle",
    "Zulu",
    "zulu",
    "10",
    "9",
    "a.b",
    "a_b",
    "a-b",
    "ab",
    "AB",
    "\u{c5}ngstr\u{f6}m",
    "\u{f8}re",
    "z\u{fc}rich",
];

fn concept(code: &str, display: &str, props: Value, children: Vec<Value>) -> Value {
    let mut c = json!({"code": code, "display": display});
    if props.as_array().is_some_and(|a| !a.is_empty()) {
        c["property"] = props;
    }
    if !children.is_empty() {
        c["concept"] = Value::Array(children);
    }
    c
}

fn group(g: &str) -> Value {
    json!([{"code": "group", "valueCode": g}])
}

fn cs_a(version: &str) -> Value {
    let v2 = version == "2.0";
    let mut alpha_children = vec![
        concept("A1", "Alpha one", group("g1"), vec![]),
        concept(
            "A2",
            "Alpha two (retired)",
            json!([{"code": "group", "valueCode": "g1"}, {"code": "inactive", "valueBoolean": true}]),
            vec![],
        ),
    ];
    if v2 {
        alpha_children.push(concept("A3", "Alpha three", group("g1"), vec![]));
    }
    let mut beta_children = vec![concept("B1", "Beta one", group("g2"), vec![])];
    if !v2 {
        beta_children.push(concept("B2", "Beta two", group("g2"), vec![]));
    }
    let mut top = vec![concept(
        "R",
        "Root",
        group("core"),
        vec![
            concept("A", "Alpha", group("g1"), alpha_children),
            concept("B", "Beta", group("g2"), beta_children),
            concept("C", "Gamma", group("g3"), vec![]),
        ],
    )];
    for (i, code) in SORT_CODES.iter().enumerate() {
        top.push(concept(
            code,
            &format!("Sort probe {i}"),
            group("sp"),
            vec![],
        ));
    }
    json!({
        "resourceType": "CodeSystem",
        "url": CS_A,
        "version": version,
        "name": "CmpxA",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "group", "uri": "urn:cmpx:prop:group", "type": "code"},
            {"code": "inactive", "uri": "http://hl7.org/fhir/concept-properties#inactive", "type": "boolean"}
        ],
        "concept": top
    })
}

fn cs_m() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": CS_M,
        "version": "1.0",
        "name": "CmpxMulti",
        "status": "active",
        "content": "complete",
        "hierarchyMeaning": "is-a",
        "property": [{"code": "parent", "uri": "http://hl7.org/fhir/concept-properties#parent", "type": "code"}],
        "concept": [
            {"code": "R", "display": "Root"},
            {"code": "P", "display": "P", "property": [{"code": "parent", "valueCode": "R"}]},
            {"code": "Q", "display": "Q", "property": [{"code": "parent", "valueCode": "R"}]},
            {"code": "P1", "display": "P1", "property": [{"code": "parent", "valueCode": "P"}]},
            {"code": "Q1", "display": "Q1", "property": [{"code": "parent", "valueCode": "Q"}]},
            {"code": "X", "display": "Shared child", "property": [
                {"code": "parent", "valueCode": "P"}, {"code": "parent", "valueCode": "Q"}
            ]}
        ]
    })
}

fn cs_simple(url: &str, version: &str, codes: &[&str], version_needed: bool) -> Value {
    let mut cs = json!({
        "resourceType": "CodeSystem",
        "url": url,
        "version": version,
        "name": "CmpxSimple",
        "status": "active",
        "content": "complete",
        "concept": codes.iter().map(|c| json!({"code": c, "display": format!("Code {c}")})).collect::<Vec<_>>()
    });
    if version_needed {
        cs["versionNeeded"] = json!(true);
    }
    cs
}

fn supplement_a() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": "urn:cmpx:a-sup",
        "version": "1.0",
        "name": "CmpxASupplement",
        "status": "active",
        "content": "supplement",
        "supplements": format!("{CS_A}|1.0"),
        "concept": [
            {"code": "A1", "designation": [{"language": "de", "value": "Alpha eins"}]},
            {"code": "B1", "designation": [{"language": "de", "value": "Beta eins"}]}
        ]
    })
}

fn big_codes() -> Vec<String> {
    (0..400).map(|i| format!("K{i:03}")).collect()
}

fn vs(url: &str, compose: Value) -> Value {
    json!({"resourceType": "ValueSet", "url": url, "version": "1.0", "status": "active", "compose": compose})
}

fn inc_codes(system: &str, codes: &[&str]) -> Value {
    json!({"system": system, "concept": codes.iter().map(|c| json!({"code": c})).collect::<Vec<_>>()})
}

fn inc_codes_v(system: &str, version: &str, codes: &[&str]) -> Value {
    let mut i = inc_codes(system, codes);
    i["version"] = json!(version);
    i
}

fn inc_filter(system: &str, filters: &[(&str, &str, &str)]) -> Value {
    json!({"system": system, "filter": filters.iter().map(|(p, o, v)| json!({"property": p, "op": o, "value": v})).collect::<Vec<_>>()})
}

fn inc_full(system: &str) -> Value {
    json!({"system": system})
}

fn includes(incs: Vec<Value>) -> Value {
    json!({"include": incs})
}

/// One `$compare` request: the two sides and any further parameters.
struct Spec {
    sub: String,
    this: Side,
    other: Side,
    extra: Vec<Value>,
    xml: bool,
}

enum Side {
    Res(Value),
    Url(String),
    Missing,
    Raw(Value),
}

fn res(v: Value) -> Side {
    Side::Res(v)
}
fn url(u: impl Into<String>) -> Side {
    Side::Url(u.into())
}

fn spec(sub: impl Into<String>, this: Side, other: Side, extra: Vec<Value>) -> Spec {
    Spec {
        sub: sub.into(),
        this,
        other,
        extra,
        xml: false,
    }
}

fn side_params(prefix: &str, side: &Side) -> Vec<Value> {
    match side {
        Side::Res(v) => vec![p_res(&format!("{prefix}ValueSet"), v.clone())],
        Side::Url(u) => vec![p_uri(&format!("{prefix}Url"), u)],
        Side::Missing => vec![],
        Side::Raw(v) => vec![v.clone()],
    }
}

fn tx_all() -> Vec<Value> {
    vec![
        p_res("tx-resource", cs_a("1.0")),
        p_res("tx-resource", cs_m()),
        p_res(
            "tx-resource",
            cs_simple(CS_PFX, "1.0", &["K1", "K2"], false),
        ),
    ]
}

fn try_xml(payload: &Value, rel: &str) -> Option<String> {
    let release = crate::xml_cmp::release_from_str(rel);
    fhirsmith_next::xml::to_xml(payload, release).ok()
}

fn base_specs(rel: &str) -> Vec<Spec> {
    let a = |codes: &[&str]| includes(vec![inc_codes(CS_A, codes)]);
    let fa = |p: &str, o: &str, v: &str| includes(vec![inc_filter(CS_A, &[(p, o, v)])]);
    let diag = || vec![p_bool("diagnostics", true)];
    let mut out: Vec<Spec> = Vec::new();

    // 1. Concept lists (quick path, compareCodeLists)
    let lists: Vec<(&str, Value, Value)> = vec![
        ("enum-same", a(&["A1", "B1"]), a(&["A1", "B1"])),
        ("enum-same-reordered", a(&["A1", "B1"]), a(&["B1", "A1"])),
        (
            "enum-same-split-includes",
            a(&["A1", "B1"]),
            includes(vec![inc_codes(CS_A, &["B1"]), inc_codes(CS_A, &["A1"])]),
        ),
        (
            "enum-same-dup-codes",
            a(&["A1", "A1", "B1"]),
            a(&["B1", "A1"]),
        ),
        ("enum-subset", a(&["A1"]), a(&["A1", "B1"])),
        ("enum-superset", a(&["A1", "B1", "C"]), a(&["B1"])),
        ("enum-overlap", a(&["A1", "B1"]), a(&["B1", "C"])),
        ("enum-disjoint", a(&["A1"]), a(&["B1"])),
        (
            "enum-sort-special-superset",
            a(SORT_CODES),
            a(&["x1", "eagle", "9", "Zulu"]),
        ),
        (
            "enum-sort-special-overlap",
            a(&SORT_CODES[..12]),
            a(&SORT_CODES[6..]),
        ),
        (
            "enum-sort-special-reversed-same",
            a(SORT_CODES),
            a(&SORT_CODES.iter().rev().copied().collect::<Vec<_>>()),
        ),
        (
            "enum-unknown-codes-overlap",
            a(&["A1", "NOPE1"]),
            a(&["NOPE1", "NOPE2"]),
        ),
        (
            "enum-empty-concept-array",
            includes(vec![json!({"system": CS_A, "concept": []})]),
            a(&["A1"]),
        ),
        (
            "full-same",
            includes(vec![inc_full(CS_A)]),
            includes(vec![inc_full(CS_A)]),
        ),
        ("full-vs-enum", includes(vec![inc_full(CS_A)]), a(&["A1"])),
        ("enum-vs-full", a(&["A1"]), includes(vec![inc_full(CS_A)])),
        (
            "full-vs-filter",
            includes(vec![inc_full(CS_A)]),
            fa("concept", "is-a", "A"),
        ),
        (
            "full-plus-enum-vs-full",
            includes(vec![inc_full(CS_A), inc_codes(CS_A, &["A1"])]),
            includes(vec![inc_full(CS_A)]),
        ),
        (
            "two-systems-superset",
            includes(vec![
                inc_codes(CS_A, &["A1"]),
                inc_codes(ADMIN_GENDER, &["male"]),
            ]),
            a(&["A1"]),
        ),
        (
            "two-systems-disjoint",
            a(&["A1"]),
            includes(vec![inc_codes(ADMIN_GENDER, &["male"])]),
        ),
        (
            "two-systems-overlap",
            includes(vec![
                inc_codes(CS_A, &["A1"]),
                inc_codes(ADMIN_GENDER, &["male"]),
            ]),
            includes(vec![
                inc_codes(CS_A, &["A1"]),
                inc_codes(ADMIN_GENDER, &["female"]),
            ]),
        ),
        (
            "enum-plus-filter-vs-enum-plus-filter-same",
            includes(vec![
                inc_codes(CS_A, &["C"]),
                inc_filter(CS_A, &[("concept", "is-a", "A")]),
            ]),
            includes(vec![
                inc_filter(CS_A, &[("concept", "is-a", "A")]),
                inc_codes(CS_A, &["C"]),
            ]),
        ),
        (
            "enum-plus-filter-mixed-include",
            includes(vec![
                json!({"system": CS_A, "concept": [{"code": "C"}], "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}),
            ]),
            a(&["C"]),
        ),
    ];
    for (sub, t, o) in lists {
        out.push(spec(
            sub,
            res(vs(&format!("urn:cmpx:vs:{sub}:this"), t)),
            res(vs(&format!("urn:cmpx:vs:{sub}:other"), o)),
            diag(),
        ));
    }

    // 2. Filters (quick path filterSetsMatch, or fall back to expansions)
    let filters: Vec<(&str, Value, Value)> = vec![
        (
            "isa-same",
            fa("concept", "is-a", "A"),
            fa("concept", "is-a", "A"),
        ),
        (
            "isa-superset",
            fa("concept", "is-a", "A"),
            fa("concept", "is-a", "A1"),
        ),
        (
            "isa-subset",
            fa("concept", "is-a", "A1"),
            fa("concept", "is-a", "R"),
        ),
        (
            "isa-disjoint-single-hierarchy",
            fa("concept", "is-a", "A"),
            fa("concept", "is-a", "B"),
        ),
        (
            "isa-unknown-code",
            fa("concept", "is-a", "A"),
            fa("concept", "is-a", "NOPE"),
        ),
        (
            "isa-multi-hierarchy-overlap",
            includes(vec![inc_filter(CS_M, &[("concept", "is-a", "P")])]),
            includes(vec![inc_filter(CS_M, &[("concept", "is-a", "Q")])]),
        ),
        (
            "isa-multi-hierarchy-superset",
            includes(vec![inc_filter(CS_M, &[("concept", "is-a", "R")])]),
            includes(vec![inc_filter(CS_M, &[("concept", "is-a", "X")])]),
        ),
        (
            "eq-group-same",
            fa("group", "=", "g1"),
            fa("group", "=", "g1"),
        ),
        (
            "eq-group-different",
            fa("group", "=", "g1"),
            fa("group", "=", "g2"),
        ),
        (
            "eq-group-empty-both",
            fa("group", "=", "zz1"),
            fa("group", "=", "zz2"),
        ),
        (
            "regex-code",
            fa("code", "regex", "A.*"),
            fa("code", "regex", "A1"),
        ),
        (
            "in-same",
            fa("concept", "in", "A1,A2"),
            fa("concept", "in", "A1,A2"),
        ),
        (
            "in-different",
            fa("concept", "in", "A1,A2"),
            fa("concept", "in", "A1"),
        ),
        (
            "descendent-vs-isa",
            fa("concept", "descendent-of", "A"),
            fa("concept", "is-a", "A"),
        ),
        (
            "generalizes-vs-isa",
            fa("concept", "generalizes", "A1"),
            fa("concept", "is-a", "R"),
        ),
        (
            "is-not-a",
            fa("concept", "is-not-a", "A"),
            fa("concept", "is-not-a", "B"),
        ),
        (
            "multi-filter-same-reordered",
            includes(vec![inc_filter(
                CS_A,
                &[("group", "=", "g1"), ("concept", "is-a", "A")],
            )]),
            includes(vec![inc_filter(
                CS_A,
                &[("concept", "is-a", "A"), ("group", "=", "g1")],
            )]),
        ),
        (
            "multi-filter-different",
            includes(vec![inc_filter(
                CS_A,
                &[("group", "=", "g1"), ("concept", "is-a", "A")],
            )]),
            includes(vec![inc_filter(
                CS_A,
                &[("group", "=", "g2"), ("concept", "is-a", "R")],
            )]),
        ),
        (
            "multi-filter-count-mismatch",
            includes(vec![inc_filter(
                CS_A,
                &[("group", "=", "g1"), ("concept", "is-a", "A")],
            )]),
            fa("concept", "is-a", "A"),
        ),
        (
            "two-filter-includes-identical",
            includes(vec![
                inc_filter(CS_A, &[("concept", "is-a", "A")]),
                inc_filter(CS_A, &[("concept", "is-a", "B")]),
            ]),
            includes(vec![
                inc_filter(CS_A, &[("concept", "is-a", "B")]),
                inc_filter(CS_A, &[("concept", "is-a", "A")]),
            ]),
        ),
        (
            "unknown-system-isa-different",
            includes(vec![inc_filter(CS_UNKNOWN, &[("concept", "is-a", "A")])]),
            includes(vec![inc_filter(CS_UNKNOWN, &[("concept", "is-a", "B")])]),
        ),
        (
            "unknown-system-full-same",
            includes(vec![inc_full(CS_UNKNOWN)]),
            includes(vec![inc_full(CS_UNKNOWN)]),
        ),
        (
            "prefix-system-url-startswith",
            includes(vec![
                inc_filter(CS_A, &[("concept", "is-a", "A")]),
                inc_full(CS_PFX),
            ]),
            includes(vec![inc_filter(CS_A, &[("concept", "is-a", "A")])]),
        ),
    ];
    for (sub, t, o) in filters {
        out.push(spec(
            sub,
            res(vs(&format!("urn:cmpx:vs:{sub}:this"), t)),
            res(vs(&format!("urn:cmpx:vs:{sub}:other"), o)),
            diag(),
        ));
    }

    // 3. Expansion path: exclusions, imports, no-system includes, versions
    let gender_vs = ADMIN_GENDER_VS;
    let exp: Vec<(&str, Value, Value)> = vec![
        (
            "exclude-this",
            json!({"include": [inc_codes(CS_A, &["A1", "A2", "B1"])], "exclude": [inc_codes(CS_A, &["B1"])]}),
            a(&["A1", "A2"]),
        ),
        (
            "exclude-other-filter",
            a(&["A1"]),
            json!({"include": [inc_filter(CS_A, &[("concept", "is-a", "A")])], "exclude": [inc_codes(CS_A, &["A2"])]}),
        ),
        (
            "import-gender-vs-enum",
            json!({"include": [{"valueSet": [gender_vs]}]}),
            includes(vec![inc_codes(
                ADMIN_GENDER,
                &["male", "female", "other", "unknown"],
            )]),
        ),
        (
            "import-gender-vs-full",
            json!({"include": [{"valueSet": [gender_vs]}]}),
            includes(vec![inc_full(ADMIN_GENDER)]),
        ),
        (
            "import-unknown-vs",
            json!({"include": [{"valueSet": ["urn:cmpx:vs:does-not-exist"]}]}),
            a(&["A1"]),
        ),
        (
            "import-unknown-both",
            json!({"include": [{"valueSet": ["urn:cmpx:vs:nope-1"]}]}),
            json!({"include": [{"valueSet": ["urn:cmpx:vs:nope-2"]}]}),
        ),
        (
            "import-plus-system",
            json!({"include": [{"system": ADMIN_GENDER, "valueSet": [gender_vs]}]}),
            includes(vec![inc_codes(ADMIN_GENDER, &["male"])]),
        ),
        (
            "version-enum-v1-vs-v2",
            includes(vec![inc_codes_v(CS_A, "1.0", &["A1", "B1"])]),
            includes(vec![inc_codes_v(CS_A, "2.0", &["A1", "B1"])]),
        ),
        (
            "version-filter-v1-vs-v2",
            includes(vec![
                json!({"system": CS_A, "version": "1.0", "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}),
            ]),
            includes(vec![
                json!({"system": CS_A, "version": "2.0", "filter": [{"property": "concept", "op": "is-a", "value": "A"}]}),
            ]),
        ),
        (
            "version-filter-v1-vs-unversioned",
            includes(vec![
                json!({"system": CS_A, "version": "1.0", "filter": [{"property": "concept", "op": "is-a", "value": "B"}]}),
            ]),
            fa("concept", "is-a", "B"),
        ),
        (
            "version-unknown",
            includes(vec![inc_codes_v(CS_A, "9.9", &["A1"])]),
            a(&["A1"]),
        ),
        (
            "version-needed-v1-vs-v2",
            includes(vec![inc_codes_v(CS_VN, "1", &["K1", "K2"])]),
            includes(vec![inc_codes_v(CS_VN, "2", &["K1", "K2"])]),
        ),
        (
            "version-needed-same",
            includes(vec![inc_codes_v(CS_VN, "1", &["K1"])]),
            includes(vec![inc_codes_v(CS_VN, "1", &["K1"])]),
        ),
    ];
    let vn_tx = vec![
        p_res("tx-resource", cs_a("2.0")),
        p_res("tx-resource", cs_simple(CS_VN, "1", &["K1", "K2"], true)),
        p_res("tx-resource", cs_simple(CS_VN, "2", &["K1", "K3"], true)),
    ];
    for (sub, t, o) in exp {
        let mut extra = diag();
        extra.extend(vn_tx.clone());
        out.push(spec(
            sub,
            res(vs(&format!("urn:cmpx:vs:{sub}:this"), t)),
            res(vs(&format!("urn:cmpx:vs:{sub}:other"), o)),
            extra,
        ));
    }

    // 4. Expansion parameters that change what the expansions hold
    let forced_this = json!({"include": [inc_codes(CS_A, &["A1", "A2", "B1"])], "exclude": [inc_codes(CS_A, &["B1"])]});
    for (sub, extra) in [
        ("activeonly-true", vec![p_bool("activeOnly", true)]),
        ("activeonly-false", vec![p_bool("activeOnly", false)]),
        ("display-language-de", vec![p_code("displayLanguage", "de")]),
        (
            "use-supplement",
            vec![
                p_res("tx-resource", supplement_a()),
                p_canon_rel(rel, "useSupplement", "urn:cmpx:a-sup"),
            ],
        ),
        ("exclude-nested-false", vec![p_bool("excludeNested", false)]),
        ("count-1", vec![json!({"name": "count", "valueInteger": 1})]),
        (
            "include-designations",
            vec![p_bool("includeDesignations", true)],
        ),
    ] {
        let mut extra = extra;
        extra.push(p_bool("diagnostics", true));
        out.push(spec(
            format!("expparam-{sub}"),
            res(vs("urn:cmpx:vs:forced:this", forced_this.clone())),
            res(vs("urn:cmpx:vs:forced:other", a(&["A1"]))),
            extra,
        ));
    }
    // supplement declared on the value set itself
    let mut sup_vs = vs(
        "urn:cmpx:vs:sup:this",
        json!({"include": [inc_codes(CS_A, &["A1", "B1"])], "exclude": [inc_codes(CS_A, &["C"])]}),
    );
    sup_vs["extension"] = if rel == "r3" {
        json!([{"url": EXT_SUPPLEMENT, "valueUri": "urn:cmpx:a-sup"}])
    } else {
        json!([{"url": EXT_SUPPLEMENT, "valueCanonical": "urn:cmpx:a-sup"}])
    };
    out.push(spec(
        "vs-extension-supplement",
        res(sup_vs),
        res(vs("urn:cmpx:vs:sup:other", a(&["A1", "B1"]))),
        vec![
            p_res("tx-resource", supplement_a()),
            p_bool("diagnostics", true),
        ],
    ));

    // 5. Indeterminate / error outcomes
    let no_compose = json!({"resourceType": "ValueSet", "url": "urn:cmpx:vs:nocompose", "status": "active",
        "expansion": {"timestamp": "2026-01-01T00:00:00Z", "contains": [{"system": CS_A, "code": "A1"}]}});
    let mut locked = vs("urn:cmpx:vs:locked", a(&["A1"]));
    locked["compose"]["lockedDate"] = json!("2025-01-01");
    let mut modext = vs("urn:cmpx:vs:modext", a(&["A1"]));
    modext["compose"]["modifierExtension"] = json!([{"url": "urn:cmpx:mod", "valueBoolean": true}]);
    let mut inc_modext = vs("urn:cmpx:vs:inc-modext", a(&["A1"]));
    inc_modext["compose"]["include"][0]["modifierExtension"] =
        json!([{"url": "urn:cmpx:mod", "valueBoolean": true}]);
    let plain = || vs("urn:cmpx:vs:plain", a(&["A1"]));
    out.push(spec(
        "nocompose-this",
        res(no_compose.clone()),
        res(plain()),
        vec![],
    ));
    out.push(spec(
        "nocompose-other",
        res(plain()),
        res(no_compose.clone()),
        vec![],
    ));
    out.push(spec(
        "nocompose-both",
        res(no_compose.clone()),
        res(no_compose),
        vec![],
    ));
    out.push(spec(
        "lockeddate-this",
        res(locked.clone()),
        res(plain()),
        vec![],
    ));
    out.push(spec("lockeddate-other", res(plain()), res(locked), vec![]));
    out.push(spec("modext-compose", res(modext), res(plain()), vec![]));
    out.push(spec(
        "modext-include",
        res(plain()),
        res(inc_modext),
        vec![],
    ));
    let no_url = json!({"resourceType": "ValueSet", "status": "active", "compose": a(&["A1"])});
    out.push(spec(
        "no-url-both",
        res(no_url.clone()),
        res(no_url),
        vec![p_bool("diagnostics", true)],
    ));

    // 6. Parameter shapes: urls, missing, misnamed
    out.push(spec(
        "url-gender-self",
        url(ADMIN_GENDER_VS),
        url(ADMIN_GENDER_VS),
        diag(),
    ));
    out.push(spec(
        "url-gender-vs-enum",
        url(ADMIN_GENDER_VS),
        res(vs(
            "urn:cmpx:vs:g2",
            includes(vec![inc_codes(ADMIN_GENDER, &["male", "female"])]),
        )),
        diag(),
    ));
    out.push(spec(
        "url-unknown-this",
        url("http://example.org/cmpx/nope"),
        url(ADMIN_GENDER_VS),
        vec![],
    ));
    out.push(spec(
        "url-unknown-other",
        url(ADMIN_GENDER_VS),
        url("http://example.org/cmpx/nope"),
        vec![],
    ));
    out.push(spec(
        "url-version-mismatch",
        url(ADMIN_GENDER_VS),
        url(ADMIN_GENDER_VS),
        vec![p_str("valueSetVersion", "0.0.0-nope")],
    ));
    out.push(spec(
        "url-txresource-vs",
        url("urn:cmpx:vs:tx-this"),
        url("urn:cmpx:vs:tx-other"),
        vec![
            p_res("tx-resource", vs("urn:cmpx:vs:tx-this", a(&["A1", "B1"]))),
            p_res("tx-resource", vs("urn:cmpx:vs:tx-other", a(&["A1"]))),
            p_bool("diagnostics", true),
        ],
    ));
    out.push(spec(
        "url-txresource-versioned",
        url("urn:cmpx:vs:tx-this"),
        url("urn:cmpx:vs:tx-this"),
        vec![
            p_res("tx-resource", vs("urn:cmpx:vs:tx-this", a(&["A1", "B1"]))),
            p_str("valueSetVersion", "1.0"),
        ],
    ));
    out.push(spec("missing-other", res(plain()), Side::Missing, vec![]));
    out.push(spec("missing-both", Side::Missing, Side::Missing, vec![]));
    out.push(spec(
        "misnamed-left-right",
        Side::Raw(p_res("left", plain())),
        Side::Raw(p_res("right", plain())),
        vec![],
    ));
    out.push(spec(
        "misnamed-leftvalueset",
        Side::Raw(p_res("leftValueSet", plain())),
        Side::Raw(p_res("rightValueSet", plain())),
        vec![],
    ));
    out.push(spec(
        "misnamed-lefturl",
        Side::Raw(p_uri("left", ADMIN_GENDER_VS)),
        Side::Raw(p_uri("right", ADMIN_GENDER_VS)),
        vec![],
    ));
    out.push(spec(
        "thisvalueset-as-string",
        Side::Raw(p_str("thisValueSet", ADMIN_GENDER_VS)),
        url(ADMIN_GENDER_VS),
        vec![],
    ));
    out.push(spec(
        "thisurl-as-string",
        Side::Raw(p_str("thisUrl", ADMIN_GENDER_VS)),
        Side::Raw(p_str("otherUrl", ADMIN_GENDER_VS)),
        diag(),
    ));
    out.push(spec(
        "both-url-and-resource",
        Side::Raw(json!({"name": "thisUrl", "valueUri": "http://example.org/cmpx/nope"})),
        res(plain()),
        vec![p_res("thisValueSet", plain())],
    ));

    // 7. Implicit value sets (SNOMED isa/ECL, VCL) and grammar-based systems
    out.push(spec(
        "vcl-gender-subset",
        url(vcl_implicit_url(&format!("({ADMIN_GENDER})(male;female)"))),
        url(ADMIN_GENDER_VS),
        diag(),
    ));
    out.push(spec(
        "vcl-vs-vcl-same",
        url(vcl_implicit_url(&format!("({ADMIN_GENDER})(male;female)"))),
        url(vcl_implicit_url(&format!("({ADMIN_GENDER})(female;male)"))),
        diag(),
    ));
    out.push(spec(
        "vcl-invalid",
        url(vcl_implicit_url("(((")),
        url(ADMIN_GENDER_VS),
        vec![],
    ));
    out.push(spec(
        "ucum-full-vs-enum",
        res(vs("urn:cmpx:vs:ucum-all", includes(vec![inc_full(UCUM)]))),
        res(vs(
            "urn:cmpx:vs:ucum-list",
            includes(vec![inc_codes(UCUM, &["mg", "kg", "mmol/L"])]),
        )),
        diag(),
    ));
    out.push(spec(
        "ucum-enum-overlap",
        res(vs(
            "urn:cmpx:vs:ucum-l1",
            includes(vec![inc_codes(UCUM, &["mg", "kg"])]),
        )),
        res(vs(
            "urn:cmpx:vs:ucum-l2",
            includes(vec![inc_codes(UCUM, &["kg", "mmol/L"])]),
        )),
        diag(),
    ));
    let big = big_codes();
    let big_refs: Vec<&str> = big.iter().map(String::as_str).collect();
    let mut big_rev = big_refs.clone();
    big_rev.reverse();
    let cs_big_res = cs_simple(CS_BIG, "1.0", &big_refs, false);
    out.push(spec(
        "big-enum-reversed-same",
        res(vs(
            "urn:cmpx:vs:big1",
            includes(vec![inc_codes(CS_BIG, &big_refs)]),
        )),
        res(vs(
            "urn:cmpx:vs:big2",
            includes(vec![inc_codes(CS_BIG, &big_rev)]),
        )),
        vec![
            p_bool("diagnostics", true),
            p_res("tx-resource", cs_big_res.clone()),
        ],
    ));
    out.push(spec(
        "big-enum-superset-one-missing",
        res(vs(
            "urn:cmpx:vs:big1",
            includes(vec![inc_codes(CS_BIG, &big_refs)]),
        )),
        res(vs(
            "urn:cmpx:vs:big3",
            includes(vec![inc_codes(CS_BIG, &big_rev[1..])]),
        )),
        vec![
            p_bool("diagnostics", true),
            p_res("tx-resource", cs_big_res),
        ],
    ));
    out
}

/// SNOMED / LOINC specs, when those editions are loaded.
fn edition_specs(corpus: &FuzzCorpus) -> Vec<Spec> {
    let mut out = Vec::new();
    let diag = || vec![p_bool("diagnostics", true)];
    if first_edition(corpus, SCT).is_some() {
        let isa = |c: &str| {
            vs(
                &format!("urn:cmpx:vs:sct-isa-{c}"),
                includes(vec![inc_filter(SCT, &[("concept", "is-a", c)])]),
            )
        };
        out.push(spec(
            "sct-isa-superset",
            res(isa("73211009")),
            res(isa("44054006")),
            diag(),
        ));
        out.push(spec(
            "sct-isa-subset",
            res(isa("44054006")),
            res(isa("73211009")),
            diag(),
        ));
        out.push(spec(
            "sct-isa-unrelated",
            res(isa("73211009")),
            res(isa("195967001")),
            diag(),
        ));
        out.push(spec(
            "sct-isa-same",
            res(isa("195967001")),
            res(isa("195967001")),
            diag(),
        ));
        out.push(spec(
            "sct-implicit-isa-vs-ecl",
            url(format!("{SCT}?fhir_vs=isa/44054006")),
            url(ecl_implicit_url("<< 44054006")),
            diag(),
        ));
        out.push(spec(
            "sct-implicit-ecl-desc-vs-isa",
            url(ecl_implicit_url("< 44054006")),
            url(format!("{SCT}?fhir_vs=isa/44054006")),
            diag(),
        ));
        out.push(spec(
            "sct-implicit-all-vs-isa",
            url(format!("{SCT}?fhir_vs")),
            url(format!("{SCT}?fhir_vs=isa/44054006")),
            diag(),
        ));
        out.push(spec(
            "sct-enum-vs-isa",
            res(vs(
                "urn:cmpx:vs:sct-enum",
                includes(vec![inc_codes(SCT, &["44054006", "46635009"])]),
            )),
            res(isa("73211009")),
            diag(),
        ));
        out.push(spec(
            "sct-ecl-filter-same",
            res(vs(
                "urn:cmpx:vs:sct-ecl1",
                includes(vec![inc_filter(SCT, &[("constraint", "=", "<< 73211009")])]),
            )),
            res(vs(
                "urn:cmpx:vs:sct-ecl2",
                includes(vec![inc_filter(SCT, &[("constraint", "=", "<< 73211009")])]),
            )),
            diag(),
        ));
        out.push(spec(
            "sct-ecl-filter-different",
            res(vs(
                "urn:cmpx:vs:sct-ecl1",
                includes(vec![inc_filter(SCT, &[("constraint", "=", "<< 44054006")])]),
            )),
            res(vs(
                "urn:cmpx:vs:sct-ecl3",
                includes(vec![inc_filter(SCT, &[("constraint", "=", "< 44054006")])]),
            )),
            diag(),
        ));
        out.push(spec(
            "sct-isa-huge-vs-enum",
            res(isa("404684003")),
            res(vs(
                "urn:cmpx:vs:sct-enum2",
                includes(vec![inc_codes(SCT, &["44054006"])]),
            )),
            diag(),
        ));
        out.push(spec(
            "sct-isa-huge-exclude-forces-expansion",
            res(vs("urn:cmpx:vs:sct-huge-ex", json!({"include": [inc_filter(SCT, &[("concept", "is-a", "404684003")])], "exclude": [inc_codes(SCT, &["44054006"])]}))),
            res(isa("73211009")),
            vec![],
        ));
        out.push(spec(
            "sct-exclude-active-only",
            res(vs("urn:cmpx:vs:sct-ex", json!({"include": [inc_filter(SCT, &[("concept", "is-a", "73211009")])], "exclude": [inc_codes(SCT, &["44054006"])]}))),
            res(isa("73211009")),
            vec![p_bool("activeOnly", true), p_bool("diagnostics", true)],
        ));
    }
    if first_edition(corpus, LOINC).is_some() {
        let lf = |sub: &str, p: &str, v: &str| {
            vs(
                &format!("urn:cmpx:vs:loinc-{sub}"),
                includes(vec![inc_filter(LOINC, &[(p, "=", v)])]),
            )
        };
        out.push(spec(
            "loinc-filter-same",
            res(lf("a", "SCALE_TYP", "Qn")),
            res(lf("b", "SCALE_TYP", "Qn")),
            diag(),
        ));
        out.push(spec(
            "loinc-full-vs-enum",
            res(vs("urn:cmpx:vs:loinc-all", includes(vec![inc_full(LOINC)]))),
            res(vs(
                "urn:cmpx:vs:loinc-enum",
                includes(vec![inc_codes(LOINC, &["8480-6", "8462-4"])]),
            )),
            diag(),
        ));
        out.push(spec(
            "loinc-enum-overlap",
            res(vs(
                "urn:cmpx:vs:loinc-e1",
                includes(vec![inc_codes(LOINC, &["8480-6", "8462-4"])]),
            )),
            res(vs(
                "urn:cmpx:vs:loinc-e2",
                includes(vec![inc_codes(LOINC, &["8462-4", "2339-0"])]),
            )),
            diag(),
        ));
        out.push(spec(
            "loinc-answerlist-implicit-vs-enum",
            url("http://loinc.org/vs/LL715-4"),
            res(vs(
                "urn:cmpx:vs:loinc-ll",
                includes(vec![inc_codes(LOINC, &["LA6576-8"])]),
            )),
            diag(),
        ));
    }
    out
}

fn build_post(id: String, rel: &str, s: &Spec) -> FuzzCase {
    let mut ps = side_params("this", &s.this);
    ps.extend(side_params("other", &s.other));
    ps.extend(s.extra.iter().cloned());
    ps.extend(tx_all());
    FuzzCase::post(
        id,
        FAM,
        s.sub.clone(),
        rel,
        "/ValueSet/$compare",
        params(ps),
    )
}

pub fn gen_compare_matrix_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut cases = Vec::new();
    let mut seq = 0usize;
    let mut next_id = || {
        seq += 1;
        format!("cmpx-{rel}-{seq:05}")
    };
    let mut specs = base_specs(rel);
    specs.extend(edition_specs(corpus));

    for (i, s) in specs.iter_mut().enumerate() {
        s.xml = i % 3 == 0;
    }
    for s in &specs {
        let case = build_post(next_id(), rel, s);
        if s.xml
            && let Some(body) = case.body.as_ref()
            && let Some(xml) = try_xml(body, rel)
        {
            // the same request as FHIR XML both ways, then JSON in / XML out
            cases.push(
                case_raw(
                    next_id(),
                    FAM,
                    format!("{}-xml", s.sub),
                    rel,
                    "POST",
                    "/ValueSet/$compare",
                    xml,
                )
                .with_header("Content-Type", "application/fhir+xml")
                .with_header("Accept", "application/fhir+xml"),
            );
            cases.push(
                build_post(next_id(), rel, s)
                    .with_header("Accept", "application/fhir+xml")
                    .tap_sub(format!("{}-json-in-xml-out", s.sub)),
            );
        }
        cases.push(case);
    }

    // GET forms and the instance-level operation
    let gets: Vec<(&str, String)> = vec![
        (
            "get-url-self",
            qs(
                "/ValueSet/$compare",
                [("thisUrl", ADMIN_GENDER_VS), ("otherUrl", ADMIN_GENDER_VS)],
            ),
        ),
        (
            "get-url-self-diag",
            qs(
                "/ValueSet/$compare",
                [
                    ("thisUrl", ADMIN_GENDER_VS),
                    ("otherUrl", ADMIN_GENDER_VS),
                    ("diagnostics", "true"),
                ],
            ),
        ),
        (
            "get-vcl-vs-gender",
            qs(
                "/ValueSet/$compare",
                [
                    (
                        "thisUrl",
                        vcl_implicit_url(&format!("({ADMIN_GENDER})(male;other)")).as_str(),
                    ),
                    ("otherUrl", ADMIN_GENDER_VS),
                    ("diagnostics", "true"),
                ],
            ),
        ),
        (
            "get-missing-other",
            qs("/ValueSet/$compare", [("thisUrl", ADMIN_GENDER_VS)]),
        ),
        ("get-no-params", "/ValueSet/$compare".to_string()),
        (
            "get-unknown-url",
            qs(
                "/ValueSet/$compare",
                [
                    ("thisUrl", "http://example.org/nope"),
                    ("otherUrl", ADMIN_GENDER_VS),
                ],
            ),
        ),
        (
            "get-instance-gender-vs-gender",
            qs(
                "/ValueSet/administrative-gender/$compare",
                [("otherUrl", ADMIN_GENDER_VS)],
            ),
        ),
        (
            "get-instance-unknown-id",
            qs(
                "/ValueSet/cmpx-no-such-id/$compare",
                [("otherUrl", ADMIN_GENDER_VS)],
            ),
        ),
        (
            "get-instance-missing-other",
            "/ValueSet/administrative-gender/$compare".to_string(),
        ),
        (
            "get-xml-accept",
            qs(
                "/ValueSet/$compare",
                [
                    ("thisUrl", ADMIN_GENDER_VS),
                    ("otherUrl", ADMIN_GENDER_VS),
                    ("_format", "xml"),
                ],
            ),
        ),
    ];
    if first_edition(corpus, SCT).is_some() {
        cases.push(FuzzCase::get(
            next_id(),
            FAM,
            "get-sct-isa-vs-ecl",
            rel,
            qs(
                "/ValueSet/$compare",
                [
                    ("thisUrl", format!("{SCT}?fhir_vs=isa/44054006").as_str()),
                    ("otherUrl", ecl_implicit_url("<< 44054006").as_str()),
                ],
            ),
        ));
    }
    for (sub, path) in gets {
        cases.push(FuzzCase::get(next_id(), FAM, sub, rel, path));
    }
    cases.push(FuzzCase::post(
        next_id(),
        FAM,
        "post-instance-gender-vs-enum",
        rel,
        "/ValueSet/administrative-gender/$compare",
        params(vec![
            p_res(
                "otherValueSet",
                vs(
                    "urn:cmpx:vs:g-male",
                    includes(vec![inc_codes(ADMIN_GENDER, &["male"])]),
                ),
            ),
            p_bool("diagnostics", true),
        ]),
    ));
    cases.push(
        case_raw(
            next_id(),
            FAM,
            "post-form-urlencoded",
            rel,
            "POST",
            "/ValueSet/$compare",
            super::form_encode([("thisUrl", ADMIN_GENDER_VS), ("otherUrl", ADMIN_GENDER_VS)]),
        )
        .with_header("Content-Type", "application/x-www-form-urlencoded"),
    );

    // seeded random concept-list pairs over the sort-probe codes
    let pool: Vec<&str> = ["A", "A1", "A2", "B", "B1", "B2", "C", "R"]
        .into_iter()
        .chain(SORT_CODES.iter().copied())
        .collect();
    for i in 0..scale.saturating_mul(4) {
        let ln = 1 + rng.gen_range(6);
        let mut l: Vec<&str> = rng.sample(&pool, ln).into_iter().copied().collect();
        let rn = 1 + rng.gen_range(6);
        let r: Vec<&str> = rng.sample(&pool, rn).into_iter().copied().collect();
        if i % 4 == 0 {
            rng.shuffle(&mut l);
        }
        let s = spec(
            format!("rand-enum-{i}"),
            res(vs(
                "urn:cmpx:vs:rand:this",
                includes(vec![inc_codes(CS_A, &l)]),
            )),
            res(vs(
                "urn:cmpx:vs:rand:other",
                includes(vec![inc_codes(CS_A, &r)]),
            )),
            vec![p_bool("diagnostics", true)],
        );
        cases.push(build_post(next_id(), rel, &s));
    }
    cases
}

trait TapSub {
    fn tap_sub(self, sub: String) -> Self;
}

impl TapSub for FuzzCase {
    fn tap_sub(mut self, sub: String) -> Self {
        self.subkind = sub;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_is_deterministic_and_large() {
        let corpus = FuzzCorpus::default();
        let mut total = 0;
        for rel in ["r3", "r4", "r5"] {
            let a = gen_compare_matrix_deep(&corpus, &mut Rng::seed(7), 2, rel);
            let b = gen_compare_matrix_deep(&corpus, &mut Rng::seed(7), 2, rel);
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                serde_json::to_string(&b).unwrap()
            );
            assert!(
                a.iter().any(|c| c.subkind.ends_with("-xml")),
                "{rel}: XML variants"
            );
            total += a.len();
        }
        assert!(total >= 200, "only {total} cases");
    }
}
