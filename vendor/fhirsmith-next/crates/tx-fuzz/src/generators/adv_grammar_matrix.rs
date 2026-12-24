//! Deterministic expression & grammar matrix (`grammar_matrix_deep`, alias `gmx`).
//!
//! Curated, enumerated (not random) expressions over the five expression grammars a
//! terminology server parses, each sent through every operation that reads it:
//! 1. **VCL** — every case of the shared `fhir-test-cases/vcl/vcl-tests.json` suite through
//!    root `GET /VCL?vcl=` (once, on R4) and its implicit-URL cases through `$expand`, plus a
//!    curated set (nesting, `of`, `in`, exclusions, conjunction / disjunction, quoting and
//!    escapes, astral Unicode, syntax errors) through `$expand` and `$validate-code`.
//! 2. **SNOMED ECL** 1.5–2.2 — concrete values, `{{ + HISTORY }}`, `{{ D ... }}` description
//!    filters, cardinality, reverse and dotted attributes, `^` member-of (including the
//!    complex-map refsets), compound `AND`/`OR`/`MINUS`, nested refinements, top / bottom,
//!    and syntax errors, through implicit `?fhir_vs=ecl/` `$expand`, inline `constraint`
//!    `$expand`, and `$validate-code`.
//! 3. **SNOMED SCG** postcoordinated expressions through `$validate-code`, `$lookup`,
//!    `$subsumes` and inline `$expand`.
//! 4. **ICD-11** postcoordination across MMS, ICF and the Foundation (`$validate-code`,
//!    `$lookup`, `$subsumes`), with invalid axes, orders and duplicates.
//! 5. **CPT** modifier expressions (`$validate-code`, `$lookup`, `$expand`).
//!
//! Every third request is repeated as FHIR XML. The matrix is the same for every seed;
//! `scale` only rotates the probe codes.

use serde_json::{Value, json};

use crate::types::{FuzzCase, FuzzCorpus, Rng};

use super::{
    ADMIN_GENDER, CPT, ICD11_FND, ICD11_ICF, ICD11_MMS, LOINC, SCT, case_raw, ecl_implicit_url,
    first_edition, p_code, p_int, p_res, p_str, p_uri, params, qs, vcl_implicit_url,
};

pub const FAM: &str = "grammar_matrix_deep";
pub const ALIAS: &str = "gmx";

const VCL_TESTS: &str = include_str!("../../../../tests/data/vcl-tests.json");
const VCL_CS: &str = "urn:gmx:vcl:cs";

struct Out<'a> {
    rel: &'a str,
    seq: usize,
    n: usize,
    cases: Vec<FuzzCase>,
}

impl Out<'_> {
    fn id(&mut self) -> String {
        self.seq += 1;
        format!("gmx-{}-{:05}", self.rel, self.seq)
    }

    /// A JSON POST, and every third one again as FHIR XML.
    fn post(&mut self, sub: &str, path: &str, body: Value) {
        self.n += 1;
        if self.n.is_multiple_of(3)
            && let Ok(xml) =
                fhirsmith_next::xml::to_xml(&body, crate::xml_cmp::release_from_str(self.rel))
        {
            let id = self.id();
            self.cases.push(
                case_raw(id, FAM, format!("{sub}-xml"), self.rel, "POST", path, xml)
                    .with_header("Content-Type", "application/fhir+xml")
                    .with_header("Accept", "application/fhir+xml"),
            );
        }
        let id = self.id();
        let rel = self.rel.to_owned();
        self.cases
            .push(FuzzCase::post(id, FAM, sub, rel, path, body));
    }

    fn get(&mut self, sub: &str, path: String) {
        let id = self.id();
        let rel = self.rel.to_owned();
        self.cases.push(FuzzCase::get(id, FAM, sub, rel, path));
    }

    fn validate_cs(&mut self, sub: &str, system: &str, code: &str, extra: Vec<Value>) {
        let mut ps = vec![p_uri("url", system), p_code("code", code)];
        ps.extend(extra);
        self.post(sub, "/CodeSystem/$validate-code", params(ps));
    }

    fn lookup(&mut self, sub: &str, system: &str, code: &str, extra: Vec<Value>) {
        let mut ps = vec![p_uri("system", system), p_code("code", code)];
        ps.extend(extra);
        self.post(sub, "/CodeSystem/$lookup", params(ps));
    }

    fn subsumes(&mut self, sub: &str, system: &str, a: &str, b: &str) {
        self.post(
            sub,
            "/CodeSystem/$subsumes",
            params(vec![
                p_uri("system", system),
                p_code("codeA", a),
                p_code("codeB", b),
            ]),
        );
    }

    fn validate_vs(&mut self, sub: &str, url: &str, system: &str, code: &str, extra: Vec<Value>) {
        let mut ps = vec![
            p_uri("url", url),
            p_uri("system", system),
            p_code("code", code),
        ];
        ps.extend(extra);
        self.post(sub, "/ValueSet/$validate-code", params(ps));
    }

    fn expand_vs(&mut self, sub: &str, vs: Value, extra: Vec<Value>) {
        let mut ps = vec![p_res("valueSet", vs)];
        ps.extend(extra);
        self.post(sub, "/ValueSet/$expand", params(ps));
    }
}

fn inline_vs(url: &str, include: Value) -> Value {
    json!({"resourceType": "ValueSet", "url": url, "status": "active", "compose": {"include": [include]}})
}

// ---------------------------------------------------------------------------
// 1. VCL
// ---------------------------------------------------------------------------

fn vcl_cs() -> Value {
    json!({
        "resourceType": "CodeSystem",
        "url": VCL_CS,
        "version": "1.0",
        "name": "GmxVcl",
        "status": "active",
        "content": "complete",
        "caseSensitive": true,
        "hierarchyMeaning": "is-a",
        "property": [
            {"code": "group", "uri": "urn:gmx:prop:group", "type": "code"},
            {"code": "tag", "uri": "urn:gmx:prop:tag", "type": "string"},
            {"code": "related", "uri": "urn:gmx:prop:related", "type": "code"}
        ],
        "concept": [
            {"code": "root", "display": "Root", "property": [{"code": "group", "valueCode": "core"}], "concept": [
                {"code": "alpha", "display": "Alpha Caf\u{e9}", "property": [
                    {"code": "group", "valueCode": "g1"}, {"code": "tag", "valueString": "a;b\"c"},
                    {"code": "related", "valueCode": "beta"}
                ], "concept": [
                    {"code": "alpha1", "display": "Alpha One", "property": [{"code": "group", "valueCode": "g1"}]},
                    {"code": "alpha-2", "display": "Alpha Two \u{1F600}", "property": [{"code": "group", "valueCode": "g1"}, {"code": "tag", "valueString": "\u{1F600}"}]}
                ]},
                {"code": "beta", "display": "Beta", "property": [
                    {"code": "group", "valueCode": "g2"}, {"code": "tag", "valueString": "plain"},
                    {"code": "related", "valueCode": "gamma"}
                ]}
            ]},
            {"code": "gamma", "display": "Gamma", "property": [{"code": "group", "valueCode": "g2"}]},
            {"code": "B.123", "display": "Dotted code", "property": [{"code": "group", "valueCode": "g3"}]},
            {"code": "a\"b\\c", "display": "Escaped code", "property": [{"code": "group", "valueCode": "g3"}]}
        ]
    })
}

fn vcl_group_vs() -> Value {
    inline_vs(
        "urn:gmx:vcl:vs-g1",
        json!({"system": VCL_CS, "filter": [{"property": "group", "op": "=", "value": "g1"}]}),
    )
}

/// (sub, expression, probe code for `$validate-code`)
const VCL_EXPRS: &[(&str, &str, &str)] = &[
    ("code", "(urn:gmx:vcl:cs)alpha", "alpha"),
    ("codes-disj", "(urn:gmx:vcl:cs)(alpha;beta;gamma)", "beta"),
    ("codes-conj", "(urn:gmx:vcl:cs)(alpha,beta)", "alpha"),
    ("star", "(urn:gmx:vcl:cs)*", "gamma"),
    (
        "star-minus",
        "(urn:gmx:vcl:cs)* - (urn:gmx:vcl:cs)gamma",
        "gamma",
    ),
    (
        "star-minus-filter",
        "(urn:gmx:vcl:cs)* - (urn:gmx:vcl:cs)group=g1",
        "alpha1",
    ),
    ("filter-eq", "(urn:gmx:vcl:cs)group=g1", "alpha1"),
    ("filter-isa", "(urn:gmx:vcl:cs)concept<<alpha", "alpha-2"),
    ("filter-desc", "(urn:gmx:vcl:cs)concept<alpha", "alpha"),
    ("filter-gen", "(urn:gmx:vcl:cs)concept>>alpha1", "root"),
    ("filter-isnota", "(urn:gmx:vcl:cs)concept~<<alpha", "beta"),
    ("filter-child", "(urn:gmx:vcl:cs)concept<!root", "alpha"),
    ("filter-leaf", "(urn:gmx:vcl:cs)concept!!<root", "alpha1"),
    ("filter-in-list", "(urn:gmx:vcl:cs)group^{g1,g3}", "B.123"),
    (
        "filter-notin-list",
        "(urn:gmx:vcl:cs)group~^{g1,g3}",
        "beta",
    ),
    (
        "filter-in-vs",
        "(urn:gmx:vcl:cs)concept^urn:gmx:vcl:vs-g1",
        "alpha",
    ),
    (
        "filter-regex",
        "(urn:gmx:vcl:cs)display/\"^Alpha.*\"",
        "alpha1",
    ),
    (
        "filter-regex-unicode",
        "(urn:gmx:vcl:cs)display/\"Caf\u{e9}|\u{1F600}\"",
        "alpha-2",
    ),
    ("filter-exists-true", "(urn:gmx:vcl:cs)tag?true", "beta"),
    ("filter-exists-false", "(urn:gmx:vcl:cs)tag?false", "gamma"),
    (
        "filter-quoted-escapes",
        "(urn:gmx:vcl:cs)tag=\"a;b\\\"c\"",
        "alpha",
    ),
    (
        "filter-quoted-astral",
        "(urn:gmx:vcl:cs)tag=\"\u{1F600}\"",
        "alpha-2",
    ),
    ("code-quoted-dot", "(urn:gmx:vcl:cs)\"B.123\"", "B.123"),
    (
        "code-quoted-escapes",
        "(urn:gmx:vcl:cs)\"a\\\"b\\\\c\"",
        "a\"b\\c",
    ),
    ("code-dash", "(urn:gmx:vcl:cs)alpha-2", "alpha-2"),
    (
        "multi-filter-conj",
        "(urn:gmx:vcl:cs)(group=g1,concept<<root)",
        "alpha1",
    ),
    (
        "multi-filter-disj",
        "(urn:gmx:vcl:cs)(group=g1;group=g3)",
        "B.123",
    ),
    ("of-code", "(urn:gmx:vcl:cs)alpha.related", "beta"),
    ("of-codes", "(urn:gmx:vcl:cs){alpha,beta}.related", "gamma"),
    ("of-star", "(urn:gmx:vcl:cs)*.related", "beta"),
    ("of-filter", "(urn:gmx:vcl:cs){group=g1}.related", "beta"),
    ("nested-include-vs", "^urn:gmx:vcl:vs-g1", "alpha"),
    (
        "nested-vs-minus",
        "^urn:gmx:vcl:vs-g1 - (urn:gmx:vcl:cs)alpha1",
        "alpha1",
    ),
    (
        "nested-vs-and-filter",
        "(^urn:gmx:vcl:vs-g1),((urn:gmx:vcl:cs)concept<<alpha)",
        "alpha1",
    ),
    ("nested-parens-deep", "((((urn:gmx:vcl:cs)alpha)))", "alpha"),
    (
        "cross-system",
        "(urn:gmx:vcl:cs)alpha;(http://hl7.org/fhir/administrative-gender)male",
        "alpha",
    ),
    (
        "cross-system-gender-star",
        "(http://hl7.org/fhir/administrative-gender)* - (http://hl7.org/fhir/administrative-gender)unknown",
        "unknown",
    ),
    ("versioned-system", "(urn:gmx:vcl:cs|1.0)alpha", "alpha"),
    (
        "versioned-system-unknown",
        "(urn:gmx:vcl:cs|9.9)alpha",
        "alpha",
    ),
    (
        "whitespace-tabs",
        "(urn:gmx:vcl:cs) ( alpha ;\tbeta )",
        "beta",
    ),
    (
        "loinc-filter",
        "(http://loinc.org)SCALE_TYP=Qn,COMPONENT=LP14635-4",
        "2339-0",
    ),
    (
        "snomed-isa",
        "(http://snomed.info/sct)concept<<73211009",
        "44054006",
    ),
    (
        "snomed-constraint",
        "(http://snomed.info/sct)constraint=\"<< 73211009 MINUS << 44054006\"",
        "44054006",
    ),
    // syntax errors
    ("err-unbalanced", "(urn:gmx:vcl:cs)(alpha;beta", "alpha"),
    ("err-extra-close", "(urn:gmx:vcl:cs)alpha)", "alpha"),
    ("err-mixed-ops", "(urn:gmx:vcl:cs)alpha;beta,gamma", "alpha"),
    (
        "err-mixed-minus",
        "(urn:gmx:vcl:cs)alpha;beta - gamma",
        "alpha",
    ),
    ("err-bad-escape", "(urn:gmx:vcl:cs)\"a\\xb\"", "alpha"),
    ("err-unterminated", "(urn:gmx:vcl:cs)\"abc", "alpha"),
    ("err-empty-quoted", "(urn:gmx:vcl:cs)\"\"", "alpha"),
    ("err-no-system", "alpha", "alpha"),
    ("err-ampersand", "(urn:gmx:vcl:cs)alpha&beta", "alpha"),
    ("err-exists-maybe", "(urn:gmx:vcl:cs)tag?maybe", "alpha"),
    ("err-newline", "(urn:gmx:vcl:cs)alpha\n;beta", "alpha"),
    ("err-empty", "", "alpha"),
    ("err-dangling-op", "(urn:gmx:vcl:cs)group=", "alpha"),
    ("err-dangling-minus", "(urn:gmx:vcl:cs)alpha -", "alpha"),
    (
        "err-lone-surrogate-escape",
        "(urn:gmx:vcl:cs)\"\\uD800\"",
        "alpha",
    ),
];

fn gen_vcl(o: &mut Out) {
    let tx = || {
        vec![
            p_res("tx-resource", vcl_cs()),
            p_res("tx-resource", vcl_group_vs()),
        ]
    };
    // 1a. the shared suite through the /VCL endpoint, once (it is release independent)
    if o.rel == "r4"
        && let Ok(suite) = serde_json::from_str::<Value>(VCL_TESTS)
    {
        for t in suite["cases"].as_array().into_iter().flatten() {
            let Some(vcl) = t["vcl"].as_str() else {
                continue;
            };
            let name = t["name"].as_str().unwrap_or("case");
            let path = match t["system"].as_str() {
                Some(system) => qs("/VCL", [("vcl", vcl), ("system", system)]),
                None => qs("/VCL", [("vcl", vcl)]),
            };
            let id = o.id();
            o.cases.push(
                FuzzCase::get(id, FAM, format!("vcl-suite-{name}"), "r4", path)
                    .with_root_relative(),
            );
        }
        for (sub, expr, _) in VCL_EXPRS {
            let id = o.id();
            o.cases.push(
                FuzzCase::get(
                    id,
                    FAM,
                    format!("vcl-endpoint-{sub}"),
                    "r4",
                    qs("/VCL", [("vcl", *expr)]),
                )
                .with_root_relative(),
            );
        }
    }
    // 1b. the suite's implicit-URL cases through $expand
    if let Ok(suite) = serde_json::from_str::<Value>(VCL_TESTS) {
        for t in suite["implicitUrls"].as_array().into_iter().flatten() {
            let (Some(url), Some(name)) = (t["url"].as_str(), t["name"].as_str()) else {
                continue;
            };
            o.get(
                &format!("vcl-implicit-{name}"),
                qs("/ValueSet/$expand", [("url", url), ("count", "5")]),
            );
        }
    }
    // 1c. curated expressions through $expand and $validate-code
    for (sub, expr, probe) in VCL_EXPRS {
        let url = vcl_implicit_url(expr);
        let mut ps = vec![p_uri("url", &url), p_int("count", 10)];
        ps.extend(tx());
        o.post(
            &format!("vcl-expand-{sub}"),
            "/ValueSet/$expand",
            params(ps),
        );
        let system = if expr.contains("administrative-gender") && !expr.contains(VCL_CS) {
            ADMIN_GENDER
        } else if expr.contains("loinc.org") {
            LOINC
        } else if expr.contains("snomed.info") {
            SCT
        } else {
            VCL_CS
        };
        o.validate_vs(&format!("vcl-vc-{sub}"), &url, system, probe, tx());
    }
    // 1d. percent-encoding edge cases in implicit URLs
    for (sub, url) in [
        (
            "pct-literal-astral",
            "http://fhir.org/VCL?v1=(urn:gmx:vcl:cs)tag=%22\u{1F600}%22",
        ),
        (
            "pct-encoded-astral",
            "http://fhir.org/VCL?v1=(urn:gmx:vcl:cs)tag=%22%F0%9F%98%80%22",
        ),
        (
            "pct-truncated-astral",
            "http://fhir.org/VCL?v1=(urn:gmx:vcl:cs)tag=%22%F0%9F%98%22",
        ),
        (
            "pct-lowercase-hex",
            "http://fhir.org/VCL?v1=%28urn%3agmx%3avcl%3acs%29alpha",
        ),
        (
            "pct-plus-literal",
            "http://fhir.org/VCL?v1=(urn:gmx:vcl:cs)alpha+beta",
        ),
        (
            "pct-double-encoded",
            "http://fhir.org/VCL?v1=%2528urn:gmx:vcl:cs%2529alpha",
        ),
        ("v2-param", "http://fhir.org/VCL?v2=(urn:gmx:vcl:cs)alpha"),
        ("no-param", "http://fhir.org/VCL"),
    ] {
        let mut ps = vec![p_uri("url", url), p_int("count", 10)];
        ps.extend(tx());
        o.post(&format!("vcl-{sub}"), "/ValueSet/$expand", params(ps));
    }
}

// ---------------------------------------------------------------------------
// 2. SNOMED ECL
// ---------------------------------------------------------------------------

/// (sub, expression, probe code for `$validate-code`)
const ECL_EXPRS: &[(&str, &str, &str)] = &[
    // 1.x basics
    ("self", "73211009", "73211009"),
    ("self-term", "73211009 |Diabetes mellitus|", "73211009"),
    ("desc", "< 73211009", "44054006"),
    ("desc-or-self", "<< 73211009", "73211009"),
    ("child", "<! 73211009", "44054006"),
    ("child-or-self", "<<! 73211009", "73211009"),
    ("anc", "> 44054006", "73211009"),
    ("anc-or-self", ">> 44054006", "44054006"),
    ("parent", ">! 44054006", "73211009"),
    ("parent-or-self", ">>! 44054006", "44054006"),
    ("top", "!!> << 73211009", "73211009"),
    ("bottom", "!!< << 46635009", "46635009"),
    ("and", "<< 73211009 AND << 362969004", "44054006"),
    ("or", "<< 46635009 OR << 44054006", "44054006"),
    ("minus", "<< 73211009 MINUS << 44054006", "44054006"),
    ("comma-and", "<< 73211009 , << 362969004", "44054006"),
    (
        "nested-compound",
        "(<< 73211009 MINUS << 46635009) AND << 362969004",
        "44054006",
    ),
    // refinements
    (
        "refine-attr",
        "< 404684003 : 363698007 = << 113331007",
        "73211009",
    ),
    ("refine-attr-any", "< 64572001 : 246075003 = *", "64572001"),
    (
        "refine-group",
        "< 404684003 : { 363698007 = << 39057004, 116676008 = << 49755003 }",
        "404684003",
    ),
    (
        "refine-two-groups",
        "< 404684003 : { 363698007 = << 39057004 }, { 116676008 = << 49755003 }",
        "404684003",
    ),
    (
        "refine-nested",
        "< 404684003 : 363698007 = (<< 123037004 : 272741003 = 7771000)",
        "404684003",
    ),
    (
        "refine-neq",
        "< 73211009 : 363698007 != << 113331007",
        "44054006",
    ),
    (
        "refine-or",
        "< 404684003 : 363698007 = << 39057004 OR 116676008 = << 49755003",
        "404684003",
    ),
    (
        "refine-and",
        "< 404684003 : 363698007 = << 39057004 AND 116676008 = << 49755003",
        "404684003",
    ),
    (
        "refine-desc-attr",
        "< 404684003 : << 363698007 = << 39057004",
        "404684003",
    ),
    (
        "card-0-star",
        "< 73211009 : [0..*] 363698007 = *",
        "44054006",
    ),
    ("card-1-2", "< 73211009 : [1..2] 363698007 = *", "44054006"),
    ("card-0-0", "< 73211009 : [0..0] 246075003 = *", "44054006"),
    (
        "card-1-star-group",
        "< 404684003 : [1..*] { 363698007 = * }",
        "73211009",
    ),
    (
        "card-group-0-1",
        "< 404684003 : [0..1] { 116676008 = * }",
        "73211009",
    ),
    (
        "reverse",
        "< 123037004 : R 363698007 = << 73211009",
        "113331007",
    ),
    (
        "reverse-card",
        "< 123037004 : [1..*] R 363698007 = << 73211009",
        "113331007",
    ),
    ("dotted", "<< 73211009 . 363698007", "113331007"),
    (
        "dotted-chain",
        "<< 763158003 . 127489000 . 738774007",
        "763158003",
    ),
    (
        "dotted-compound",
        "(<< 73211009 . 363698007) AND << 123037004",
        "113331007",
    ),
    // concrete values
    (
        "concrete-int-eq",
        "< 763158003 : 1142139005 = #1",
        "322236009",
    ),
    (
        "concrete-int-ge",
        "< 763158003 : 1142139005 >= #2",
        "322236009",
    ),
    (
        "concrete-dec-lt",
        "< 763158003 : 1142135004 < #0.5",
        "322236009",
    ),
    (
        "concrete-dec-le",
        "< 763158003 : 1142135004 <= #500.0",
        "322236009",
    ),
    (
        "concrete-dec-gt",
        "< 763158003 : 1142135004 > #500",
        "322236009",
    ),
    (
        "concrete-dec-ne",
        "< 763158003 : 1142135004 != #500",
        "322236009",
    ),
    (
        "concrete-group",
        "< 763158003 : { 1142135004 = #500, 732945000 = 258684004 }",
        "322236009",
    ),
    (
        "concrete-string",
        "< 763158003 : 1142139005 = \"1\"",
        "322236009",
    ),
    (
        "concrete-neg",
        "< 763158003 : 1142135004 = #-1",
        "322236009",
    ),
    // description / history / member filters
    (
        "dfilter-term",
        "<< 73211009 {{ D term = \"type 2\" }}",
        "44054006",
    ),
    (
        "dfilter-term-wild",
        "<< 73211009 {{ D term = wild:\"*mellitus*\" }}",
        "44054006",
    ),
    (
        "dfilter-term-set",
        "<< 73211009 {{ D term = (\"type 1\" \"type 2\") }}",
        "44054006",
    ),
    (
        "dfilter-type",
        "<< 73211009 {{ D typeId = 900000000000013009 }}",
        "44054006",
    ),
    (
        "dfilter-dialect",
        "<< 73211009 {{ D dialectId = 900000000000509007 }}",
        "44054006",
    ),
    (
        "dfilter-dialect-acc",
        "<< 73211009 {{ D dialectId = 900000000000509007 (prefer) }}",
        "44054006",
    ),
    (
        "dfilter-lang",
        "<< 73211009 {{ D language = en }}",
        "44054006",
    ),
    (
        "dfilter-term-and-type",
        "<< 73211009 {{ D term = \"diabetes\", typeId = 900000000000003001 }}",
        "73211009",
    ),
    (
        "cfilter-def-status",
        "<< 73211009 {{ C definitionStatusId = 900000000000073002 }}",
        "44054006",
    ),
    (
        "cfilter-active",
        "<< 73211009 {{ C active = true }}",
        "44054006",
    ),
    (
        "cfilter-module",
        "<< 73211009 {{ C moduleId = 900000000000207008 }}",
        "44054006",
    ),
    ("history", "<< 195967001 {{ + HISTORY }}", "195967001"),
    (
        "history-min",
        "<< 195967001 {{ + HISTORY-MIN }}",
        "195967001",
    ),
    (
        "history-max",
        "<< 195967001 {{ + HISTORY-MAX }}",
        "195967001",
    ),
    ("member-of", "^ 446608001", "446608001"),
    ("member-of-icd10-complex", "^ 447562003", "73211009"),
    (
        "member-of-us-icd10cm-complex",
        "^ 6011000124106",
        "73211009",
    ),
    ("member-of-and", "^ 447562003 AND << 73211009", "44054006"),
    ("member-of-desc", "^ << 900000000000496009", "73211009"),
    (
        "member-field",
        "^ [referencedComponentId] 447562003",
        "73211009",
    ),
    (
        "member-filter",
        "^ 447562003 {{ M mapTarget = \"E11.9\" }}",
        "44054006",
    ),
    ("wildcard-refined", "* : 246075003 = 3092008", "64572001"),
    // syntax / semantic errors
    ("err-dangling-and", "<< 73211009 AND", "73211009"),
    ("err-triple-lt", "<<< 73211009", "73211009"),
    ("err-double-eq", "<< 73211009 : 363698007 == *", "73211009"),
    (
        "err-empty-dfilter",
        "<< 73211009 {{ D term = }}",
        "73211009",
    ),
    ("err-unbalanced", "(<< 73211009", "73211009"),
    ("err-unknown-concept", "<< 99999999999", "73211009"),
    ("err-bad-sctid", "<< 73211008", "73211009"),
    ("err-not-refset", "^ 73211009", "73211009"),
    (
        "err-card-reversed",
        "<< 73211009 : [3..1] 363698007 = *",
        "73211009",
    ),
    ("err-alpha", "<< abc", "73211009"),
    (
        "err-mixed-ops",
        "<< 73211009 OR << 38341003 AND << 362969004",
        "73211009",
    ),
    (
        "err-concrete-bad",
        "< 763158003 : 1142135004 = #abc",
        "322236009",
    ),
    (
        "err-history-bad",
        "<< 195967001 {{ + HISTORY-FOO }}",
        "195967001",
    ),
    ("err-trailing-pipe", "73211009 |Diabetes", "73211009"),
];

fn gen_ecl(o: &mut Out, corpus: &FuzzCorpus) {
    if first_edition(corpus, SCT).is_none() {
        return;
    }
    for (i, (sub, ecl, probe)) in ECL_EXPRS.iter().enumerate() {
        let url = ecl_implicit_url(ecl);
        o.get(
            &format!("ecl-expand-{sub}"),
            qs(
                "/ValueSet/$expand",
                [("url", url.as_str()), ("count", "10")],
            ),
        );
        o.validate_vs(&format!("ecl-vc-{sub}"), &url, SCT, probe, vec![]);
        if i % 2 == 0 {
            o.expand_vs(
                &format!("ecl-inline-{sub}"),
                inline_vs(
                    &format!("urn:gmx:ecl:{sub}"),
                    json!({"system": SCT, "filter": [{"property": "constraint", "op": "=", "value": ecl}]}),
                ),
                vec![p_int("count", 5), p_int("offset", (i % 3) as i64)],
            );
        }
    }
    // US edition complex-map refset (`6011000124106` ICD-10-CM map)
    const US_VER: &str = "http://snomed.info/sct/731000124108/version/20250901";
    for (sub, ecl) in [
        ("us-complex-map-refset", "^ 6011000124106"),
        (
            "us-complex-map-and-diabetes",
            "^ 6011000124106 AND << 73211009",
        ),
        (
            "us-complex-map-member-filter",
            "^ 6011000124106 {{ M mapTarget = \"E11.9\" }}",
        ),
    ] {
        let url = ecl_implicit_url(ecl);
        o.post(
            &format!("ecl-expand-{sub}"),
            "/ValueSet/$expand",
            params(vec![
                p_uri("url", &url),
                p_int("count", 10),
                p_str("system-version", format!("{SCT}|{US_VER}")),
            ]),
        );
        o.validate_vs(
            &format!("ecl-vc-{sub}"),
            &url,
            SCT,
            "44054006",
            vec![p_str("system-version", format!("{SCT}|{US_VER}"))],
        );
    }
}

// ---------------------------------------------------------------------------
// 3. SNOMED SCG
// ---------------------------------------------------------------------------

const SCG_EXPRS: &[(&str, &str)] = &[
    ("plain", "73211009"),
    ("plain-term", "73211009 |Diabetes mellitus|"),
    ("defstatus-eq", "=== 73211009"),
    ("defstatus-sub", "<<< 73211009"),
    ("attr", "22298006 : 363698007 = 74281007"),
    (
        "attr-terms",
        "22298006 |Myocardial infarction| : 363698007 |Finding site| = 74281007 |Myocardium structure|",
    ),
    ("attr-laterality", "195967001 : 272741003 = 7771000"),
    (
        "group",
        "71388002 : { 260686004 = 129304002, 405813007 = 15497006 }",
    ),
    (
        "two-groups",
        "71388002 : { 260686004 = 129304002 }, { 405813007 = 15497006 }",
    ),
    (
        "ungrouped-and-group",
        "71388002 : 272741003 = 7771000, { 260686004 = 129304002, 405813007 = 15497006 }",
    ),
    ("multi-focus", "421720008 + 7946007 : 405815000 = 7771000"),
    (
        "nested",
        "397956004 : 363704007 = (24136001 : 272741003 = 7771000)",
    ),
    ("causative", "64572001 : 246075003 = 3092008"),
    (
        "product",
        "373873005 : 411116001 = 385055001, { 127489000 = 387517004 }",
    ),
    ("concrete-int", "322236009 : 1142139005 = #1"),
    ("concrete-dec", "322236009 : 1142135004 = #500.0"),
    ("concrete-neg", "322236009 : 1142135004 = #-0.5"),
    ("concrete-string", "322236009 : 1142139005 = \"one\""),
    ("refine-defining-same", "44054006 : 363698007 = 113331007"),
    ("whitespace", "  73211009  :  363698007  =  113331007  "),
    // invalid
    ("err-trailing-colon", "73211009 :"),
    ("err-no-value", "73211009 : 363698007"),
    ("err-no-focus", ": 363698007 = 113331007"),
    ("err-unterminated-term", "73211009 |Diabetes"),
    ("err-unknown-focus", "999999999999"),
    ("err-bad-checksum", "73211008"),
    ("err-unknown-value", "73211009 : 363698007 = 999999999999"),
    ("err-empty-group", "73211009 : { }"),
    ("err-bad-concrete", "322236009 : 1142135004 = #abc"),
    ("err-double-plus", "73211009 ++ 44054006"),
    (
        "err-unbalanced-nested",
        "397956004 : 363704007 = (24136001 : 272741003 = 7771000",
    ),
    ("err-non-attribute", "73211009 : 44054006 = 113331007"),
];

fn gen_scg(o: &mut Out, corpus: &FuzzCorpus) {
    if first_edition(corpus, SCT).is_none() {
        return;
    }
    for (i, (sub, expr)) in SCG_EXPRS.iter().enumerate() {
        o.validate_cs(&format!("scg-vc-{sub}"), SCT, expr, vec![]);
        o.lookup(&format!("scg-lookup-{sub}"), SCT, expr, vec![]);
        if i % 2 == 0 {
            o.validate_vs(
                &format!("scg-vc-vs-{sub}"),
                &format!("{SCT}?fhir_vs"),
                SCT,
                expr,
                vec![],
            );
        }
    }
    for (sub, a, b) in [
        (
            "stem-vs-refined",
            "22298006",
            "22298006 : 363698007 = 74281007",
        ),
        (
            "refined-vs-stem",
            "22298006 : 363698007 = 74281007",
            "22298006",
        ),
        (
            "same-expr",
            "22298006 : 363698007 = 74281007",
            "22298006 : 363698007 = 74281007",
        ),
        (
            "parent-vs-refined",
            "64572001",
            "64572001 : 246075003 = 3092008",
        ),
        (
            "refined-vs-unrelated",
            "64572001 : 246075003 = 3092008",
            "195967001",
        ),
        (
            "group-order",
            "71388002 : { 260686004 = 129304002, 405813007 = 15497006 }",
            "71388002 : { 405813007 = 15497006, 260686004 = 129304002 }",
        ),
        (
            "concrete-pair",
            "322236009 : 1142135004 = #500",
            "322236009",
        ),
        ("invalid-a", "73211009 :", "73211009"),
        ("invalid-b", "73211009", "73211009 : { }"),
    ] {
        o.subsumes(&format!("scg-subsumes-{sub}"), SCT, a, b);
    }
    for (sub, expr) in [
        ("code-in", "22298006 : 363698007 = 74281007"),
        ("code-in-invalid", "73211009 :"),
    ] {
        o.expand_vs(
            &format!("scg-expand-{sub}"),
            inline_vs(
                &format!("urn:gmx:scg:{sub}"),
                json!({"system": SCT, "concept": [{"code": expr}]}),
            ),
            vec![],
        );
    }
}

// ---------------------------------------------------------------------------
// 4. ICD-11 postcoordination
// ---------------------------------------------------------------------------

const ICD11_MMS_EXPRS: &[(&str, &str)] = &[
    ("stem", "1A00"),
    ("stem-ext", "1A00&XN8P1"),
    ("stem-ext-dup", "1A00&XN8P1&XN8P1"),
    ("stem-two-ext", "1A00&XN8P1&XN6P4"),
    ("stem-ext-wrong-axis", "1A00&XK8G"),
    ("stem-ext-unknown", "1A00&XXXX9"),
    ("stem-ext-other", "1A00&XE729"),
    ("injury-ext", "NA00.2&XK8G"),
    ("injury-two-ext", "NA00.2&XK8G&XJ9NV"),
    ("injury-two-ext-reordered", "NA00.2&XJ9NV&XK8G"),
    ("injury-ext-dup", "NA00.2&XK8G&XK8G"),
    ("injury-ext-conflict", "NA00.2&XK8G&XK9K"),
    ("injury-four-ext", "NA00.2&XK8G&XJ9NV&XA7R50&XS8H"),
    ("injury-cluster", "NA00.2&XK8G/PG50"),
    ("injury-cluster-ext", "NA00.2&XK8G/PG50&XE3HC"),
    ("injury-full", "NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266"),
    (
        "injury-full-reordered",
        "NA00.2&XJ9NV&XK8G/PG50&XE266&XE3HC",
    ),
    ("fracture-ext", "FA20.0&XK9K&XS25&XT5R"),
    ("ext-as-stem", "XK8G&XJ9NV"),
    ("ext-alone", "XN8P1"),
    ("diabetes", "5A11"),
    ("err-dangling-amp", "1A00&"),
    ("err-dangling-slash", "1A00/"),
    ("err-leading-amp", "&XN8P1"),
    ("err-double-amp", "1A00&&XN8P1"),
    ("err-unknown-stem", "ZZ99&XN8P1"),
    ("err-lowercase", "1a00&xn8p1"),
    ("err-space", "1A00 & XN8P1"),
];

fn gen_icd11(o: &mut Out, corpus: &FuzzCorpus) {
    if first_edition(corpus, ICD11_MMS).is_some() {
        for (sub, expr) in ICD11_MMS_EXPRS {
            o.validate_cs(&format!("icd11-mms-vc-{sub}"), ICD11_MMS, expr, vec![]);
            o.lookup(
                &format!("icd11-mms-lookup-{sub}"),
                ICD11_MMS,
                expr,
                vec![p_code("property", "*")],
            );
        }
        for (sub, a, b) in [
            ("stem-vs-pc", "1A00", "1A00&XN8P1"),
            ("pc-vs-stem", "1A00&XN8P1", "1A00"),
            ("pc-vs-pc-same", "NA00.2&XK8G&XJ9NV", "NA00.2&XJ9NV&XK8G"),
            ("pc-vs-more", "NA00.2&XK8G", "NA00.2&XK8G&XJ9NV"),
            ("pc-cluster", "NA00.2&XK8G/PG50", "NA00.2&XK8G"),
            ("pc-invalid", "1A00&", "1A00"),
            ("unrelated", "1A00&XN8P1", "5A11"),
        ] {
            o.subsumes(&format!("icd11-mms-subsumes-{sub}"), ICD11_MMS, a, b);
        }
        o.validate_vs(
            "icd11-mms-vc-vs-pc",
            &format!("{ICD11_MMS}?fhir_vs"),
            ICD11_MMS,
            "1A00&XN8P1",
            vec![],
        );
        o.validate_cs(
            "icd11-mms-vc-pc-display",
            ICD11_MMS,
            "1A00&XN8P1",
            vec![p_str("display", "Cholera"), p_code("displayLanguage", "en")],
        );
    }
    if first_edition(corpus, ICD11_ICF).is_some() {
        for (sub, expr) in [
            ("stem", "d5409"),
            ("qualifier-dot", "d5409.3"),
            ("qualifier-qp", "d5409.qp3"),
            ("qualifier-bad", "d5409.BAD"),
            ("body-qual", "b1100.2"),
            ("body-qual-5", "b1100.5"),
            ("unknown-qual", "b9999.2"),
            ("double-qual", "d5409.3.2"),
            ("amp-instead-of-dot", "d5409&3"),
        ] {
            o.validate_cs(&format!("icd11-icf-vc-{sub}"), ICD11_ICF, expr, vec![]);
            o.lookup(&format!("icd11-icf-lookup-{sub}"), ICD11_ICF, expr, vec![]);
        }
        o.subsumes("icd11-icf-subsumes-qual", ICD11_ICF, "d5409", "d5409.3");
    }
    if first_edition(corpus, ICD11_FND).is_some() {
        for (sub, expr) in [
            ("entity", "257068234"),
            ("residual-other", "1363559646/other"),
            ("residual-with-ext", "1363559646/other&194483911"),
            ("entity-ext", "257068234&194483911"),
            ("residual-unspecified", "1363559646/unspecified"),
            ("err-residual-bad", "1363559646/bogus"),
            ("err-nonnumeric", "abc&def"),
        ] {
            o.validate_cs(&format!("icd11-fnd-vc-{sub}"), ICD11_FND, expr, vec![]);
            o.lookup(&format!("icd11-fnd-lookup-{sub}"), ICD11_FND, expr, vec![]);
        }
    }
}

// ---------------------------------------------------------------------------
// 5. CPT modifiers
// ---------------------------------------------------------------------------

const CPT_EXPRS: &[(&str, &str)] = &[
    ("plain", "99213"),
    ("mod-25", "99213:25"),
    ("mod-25-59", "99213:25:59"),
    ("mod-59-25", "99213:59:25"),
    ("mod-dup", "99213:25:25"),
    ("mod-26", "71045:26"),
    ("mod-tc", "71045:TC"),
    ("mod-50", "27447:50"),
    ("mod-many", "99213:25:59:76:91"),
    ("mod-unknown", "99213:ZZ"),
    ("mod-lowercase", "71045:tc"),
    ("cat2", "0001F"),
    ("cat2-mod", "0001F:1P"),
    ("cat3", "0019T"),
    ("modifier-alone", "25"),
    ("err-double-colon", "99213::25"),
    ("err-trailing-colon", "99213:"),
    ("err-leading-colon", ":25"),
    ("err-dash", "99213-25"),
    ("err-space", "99213 : 25"),
    ("err-unknown-code", "00000:25"),
];

fn gen_cpt(o: &mut Out, corpus: &FuzzCorpus) {
    if first_edition(corpus, CPT).is_none() {
        return;
    }
    for (sub, expr) in CPT_EXPRS {
        o.validate_cs(&format!("cpt-vc-{sub}"), CPT, expr, vec![]);
        o.lookup(&format!("cpt-lookup-{sub}"), CPT, expr, vec![]);
    }
    o.validate_vs(
        "cpt-vc-vs-mod",
        &format!("{CPT}?fhir_vs"),
        CPT,
        "99213:25",
        vec![],
    );
    for (sub, filter) in [
        (
            "kind-modifier",
            json!([{"property": "kind", "op": "=", "value": "modifier"}]),
        ),
        (
            "modified-true",
            json!([{"property": "modified", "op": "=", "value": "true"}]),
        ),
        (
            "modified-false",
            json!([{"property": "modified", "op": "=", "value": "false"}]),
        ),
        (
            "modifier-25",
            json!([{"property": "modifier", "op": "=", "value": "25"}]),
        ),
    ] {
        o.expand_vs(
            &format!("cpt-expand-{sub}"),
            inline_vs(
                &format!("urn:gmx:cpt:{sub}"),
                json!({"system": CPT, "filter": filter}),
            ),
            vec![p_int("count", 10)],
        );
    }
    for (sub, codes) in [
        ("enum-mod", vec!["99213:25", "99213"]),
        ("enum-mod-invalid", vec!["99213:ZZ"]),
    ] {
        o.expand_vs(
            &format!("cpt-expand-{sub}"),
            inline_vs(
                &format!("urn:gmx:cpt:{sub}"),
                json!({"system": CPT, "concept": codes.iter().map(|c| json!({"code": c})).collect::<Vec<_>>()}),
            ),
            vec![],
        );
    }
    o.subsumes("cpt-subsumes-mod", CPT, "99213", "99213:25");
}

pub fn gen_grammar_matrix_deep(
    corpus: &FuzzCorpus,
    rng: &mut Rng,
    scale: usize,
    rel: &str,
) -> Vec<FuzzCase> {
    let mut o = Out {
        rel,
        seq: 0,
        n: 0,
        cases: Vec::new(),
    };
    gen_vcl(&mut o);
    gen_ecl(&mut o, corpus);
    gen_scg(&mut o, corpus);
    gen_icd11(&mut o, corpus);
    gen_cpt(&mut o, corpus);
    // seeded extra: ECL / SCG built on sampled SNOMED concepts
    if let Some(ed) = first_edition(corpus, SCT)
        && !ed.active_codes.is_empty()
    {
        for i in 0..scale {
            let (code, _) = &ed.active_codes[rng.gen_range(ed.active_codes.len())];
            o.get(
                &format!("ecl-sampled-desc-{i}"),
                qs(
                    "/ValueSet/$expand",
                    [
                        ("url", ecl_implicit_url(&format!("<< {code}")).as_str()),
                        ("count", "5"),
                    ],
                ),
            );
            o.validate_cs(
                &format!("scg-sampled-{i}"),
                SCT,
                &format!("{code} : 272741003 = 7771000"),
                vec![],
            );
        }
    }
    o.cases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::EditionSample;

    #[test]
    fn matrix_covers_every_grammar_and_is_deterministic() {
        let mut corpus = FuzzCorpus::default();
        for system in [SCT, ICD11_MMS, ICD11_ICF, ICD11_FND, CPT] {
            corpus.by_system.insert(
                system.to_string(),
                vec![EditionSample {
                    system: system.to_string(),
                    ..Default::default()
                }],
            );
        }
        let mut total = 0;
        for rel in ["r3", "r4", "r5"] {
            let a = gen_grammar_matrix_deep(&corpus, &mut Rng::seed(1), 1, rel);
            let b = gen_grammar_matrix_deep(&corpus, &mut Rng::seed(1), 1, rel);
            assert_eq!(
                serde_json::to_string(&a).unwrap(),
                serde_json::to_string(&b).unwrap()
            );
            for prefix in [
                "vcl-",
                "ecl-",
                "scg-",
                "icd11-mms-",
                "icd11-icf-",
                "icd11-fnd-",
                "cpt-",
            ] {
                assert!(
                    a.iter().any(|c| c.subkind.starts_with(prefix)),
                    "{rel}: {prefix}"
                );
            }
            total += a.len();
        }
        assert!(total >= 500, "only {total} cases");
    }
}
