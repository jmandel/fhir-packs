//! Task 174: answers written by typed writers are the bytes the `Value` answers were.
//!
//! Every request of a matrix (`$lookup`, `$validate-code` on CodeSystem and ValueSet,
//! `$batch-validate-code`, `$subsumes`, `$translate`; R4 and R5) on the pinned fixture
//! editions and a set of code system, value set and concept map resources is answered, and the
//! SHA-256 of each answer's JSON text (as the server writes it) is compared with
//! `tests/data/typed_answers.golden`, written by the binary before the typed writers
//! (`TYPED_ANSWERS_WRITE=1` writes the file instead of comparing).
//!
//! cargo test --release --test typed_answers -- --include-ignored
use crate::common::editions as edition_files;
use fhirsmith_next::release::Release;
use fhirsmith_next::{Catalog, engine};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::Arc;

const SCT: &str = "http://snomed.info/sct";
const LOINC: &str = "http://loinc.org";
const RXN: &str = "http://www.nlm.nih.gov/research/umls/rxnorm";
const FRUIT: &str = "urn:typed-fruit";

fn edition(file: &str) -> PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

fn resources() -> Vec<Value> {
    let fruit = json!({"resourceType":"CodeSystem","url":FRUIT,"version":"1","name":"TypedFruit","title":"Typed fruit",
      "_title":{"extension":[{"url":"http://hl7.org/fhir/StructureDefinition/translation","extension":[{"url":"lang","valueCode":"de"},{"url":"content","valueString":"Obst"}]}]},
      "language":"en","status":"active","content":"complete","caseSensitive":true,
      "property":[
        {"code":"group","type":"code"},{"code":"weight","type":"decimal"},{"code":"count","type":"integer"},
        {"code":"ripe","type":"boolean"},{"code":"picked","type":"dateTime"},{"code":"note","type":"string"},
        {"code":"origin","type":"Coding"},{"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"},
        {"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"},
        {"code":"status","uri":"http://hl7.org/fhir/concept-properties#status","type":"code"},
        {"code":"parent","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"}],
      "concept":[
        {"code":"a","display":"Apple","definition":"A \"pome\"\n\tfruit","designation":[
            {"language":"de","value":"Apfel"},
            {"value":"Pomme","use":{"system":"http://snomed.info/sct","code":"900000000000013009","display":"Synonym"}},
            {"language":"en","value":"Old apple","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status","valueCode":"deprecated"}]}],
         "property":[{"code":"group","valueCode":"pome"},{"code":"weight","valueDecimal":0.25},{"code":"count","valueInteger":3},
            {"code":"ripe","valueBoolean":true},{"code":"picked","valueDateTime":"2026-01-02"},{"code":"note","valueString":""},
            {"code":"origin","valueCoding":{"system":FRUIT,"code":"d","display":"Date"}}],
         "concept":[
            {"code":"b","display":"Banana","property":[{"code":"notSelectable","valueBoolean":true},{"code":"note","valueString":"yellow é雪"}]},
            {"code":"c","display":"Coconut","property":[{"code":"inactive","valueBoolean":true},{"code":"status","valueCode":"retired"}]}]},
        {"code":"d","display":"Date","property":[{"code":"parent","valueCode":"a"}]},
        {"code":"e"}]});
    let supplement = json!({"resourceType":"CodeSystem","url":"urn:typed-fruit-de","version":"2","status":"active","content":"supplement","supplements":"urn:typed-fruit|1",
      "property":[{"code":"catalog","type":"Coding"}],
      "concept":[{"code":"a","designation":[{"language":"de","value":"Apfel (Ergänzung)"}],"property":[{"code":"catalog","valueCoding":{"system":"urn:groups","code":"g1"}}]},
                 {"code":"b","designation":[{"language":"uz","value":"Banan"}]}]});
    let vs = |url: &str, include: Value| json!({"resourceType":"ValueSet","url":url,"version":"1","status":"active","compose":{"include":include}});
    let map = json!({"resourceType":"ConceptMap","url":"urn:typed-map","version":"1","status":"active",
      "sourceUri":"urn:typed-src","targetUri":"urn:typed-tgt",
      "group":[{"source":FRUIT,"target":SCT,"element":[
        {"code":"a","target":[{"code":"735215001","display":"Apple","equivalence":"equivalent"}]},
        {"code":"b","target":[{"code":"256319006","equivalence":"wider","comment":"a \"banana\""},{"code":"72511004","equivalence":"narrower"}]},
        {"code":"d","target":[{"equivalence":"unmatched"}]}]}]});
    vec![
        fruit,
        supplement,
        vs("urn:typed-vs-fruit", json!([{"system":FRUIT}])),
        vs(
            "urn:typed-vs-mixed",
            json!([
                {"system":FRUIT,"concept":[{"code":"a","display":"Red apple"},{"code":"b"}]},
                {"system":LOINC,"concept":[{"code":"718-7"},{"code":"2160-0"}]},
                {"system":SCT,"filter":[{"property":"concept","op":"is-a","value":"73211009"}]}
            ]),
        ),
        vs(
            "urn:typed-vs-loinc-chem",
            json!([{"system":LOINC,"filter":[{"property":"CLASS","op":"=","value":"CHEM"}]}]),
        ),
        map,
    ]
}

fn params(parts: Vec<Value>) -> Value {
    json!({"resourceType":"Parameters","parameter":parts})
}
fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    let mut part = serde_json::Map::new();
    part.insert("name".into(), name.into());
    part.insert(kind.into(), value.into());
    Value::Object(part)
}
fn coding(system: &str, code: &str) -> Value {
    json!({"system":system,"code":code})
}

/// (label, resource type, operation, parameters)
fn requests() -> Vec<(String, &'static str, &'static str, Value)> {
    let mut out = vec![];
    let codes: Vec<(&str, &str)> = [
        (LOINC, "718-7"),
        (LOINC, "2160-0"),
        (LOINC, "8480-6"),
        (LOINC, "55399-0"),
        (LOINC, "LP248770-2"),
        (LOINC, "LP14082-9"),
        (LOINC, "LL360-9"),
        (LOINC, "LA6576-8"),
        (LOINC, "1-8"),
        (LOINC, "x"),
        (SCT, "73211009"),
        (SCT, "22298006"),
        (SCT, "195967001"),
        (SCT, "138875005"),
        (SCT, "404684003"),
        (SCT, "10828004"),
        (SCT, "1234"),
        (RXN, "1049502"),
        (RXN, "197361"),
        (RXN, "161"),
        (FRUIT, "a"),
        (FRUIT, "b"),
        (FRUIT, "c"),
        (FRUIT, "d"),
        (FRUIT, "e"),
        (FRUIT, "z"),
        ("urn:unknown-system", "q"),
    ]
    .into();
    for (system, code) in &codes {
        let id = format!("{}|{code}", system.rsplit('/').next().unwrap());
        let base = || {
            vec![
                p("system", "valueUri", *system),
                p("code", "valueCode", *code),
            ]
        };
        let with = |extra: Vec<Value>| {
            let mut b = base();
            b.extend(extra);
            params(b)
        };
        let prop = |name: &str| p("property", "valueCode", name);
        for (tag, q) in [
            ("plain", with(vec![])),
            ("all", with(vec![prop("*")])),
            ("des", with(vec![prop("designation")])),
            (
                "hier",
                with(vec![prop("parent"), prop("child"), prop("inactive")]),
            ),
            (
                "def",
                with(vec![
                    prop("definition"),
                    prop("abstract"),
                    prop("notSelectable"),
                ]),
            ),
            ("de", with(vec![p("displayLanguage", "valueCode", "de")])),
            (
                "langs",
                with(vec![p("displayLanguage", "valueCode", "fr-FR, de; q=0.5")]),
            ),
            (
                "details",
                with(vec![
                    prop("loinc.details"),
                    prop("parent.details"),
                    prop("module"),
                ]),
            ),
            (
                "meta",
                with(vec![
                    prop("*"),
                    p("post-coordination-metadata", "valueBoolean", true),
                ]),
            ),
            (
                "supp",
                with(vec![
                    prop("*"),
                    p("useSupplement", "valueCanonical", "urn:typed-fruit-de"),
                ]),
            ),
            (
                "coding",
                params(vec![p("coding", "valueCoding", coding(system, code))]),
            ),
        ] {
            out.push((format!("lookup {id} {tag}"), "CodeSystem", "lookup", q));
        }
        for (tag, q) in [
            (
                "plain",
                params(vec![
                    p("url", "valueUri", *system),
                    p("code", "valueCode", *code),
                ]),
            ),
            (
                "display-ok",
                params(vec![
                    p("url", "valueUri", *system),
                    p("code", "valueCode", *code),
                    p("display", "valueString", "Apple"),
                ]),
            ),
            (
                "display-bad",
                params(vec![
                    p("url", "valueUri", *system),
                    p("code", "valueCode", *code),
                    p("display", "valueString", "Not \"it\""),
                ]),
            ),
            (
                "coding",
                params(vec![p("coding", "valueCoding", coding(system, code))]),
            ),
            (
                "coding-v",
                params(vec![p(
                    "coding",
                    "valueCoding",
                    json!({"system":system,"code":code,"version":"0.1"}),
                )]),
            ),
            (
                "cc",
                params(vec![p(
                    "codeableConcept",
                    "valueCodeableConcept",
                    json!({"coding":[coding(system, code), coding(FRUIT, "a"), coding("urn:other", "o")],"text":"t"}),
                )]),
            ),
            (
                "de",
                params(vec![
                    p("url", "valueUri", *system),
                    p("code", "valueCode", *code),
                    p("displayLanguage", "valueCode", "de"),
                    p("__Accept-Language", "valueCode", "de"),
                ]),
            ),
            (
                "lenient",
                params(vec![
                    p("url", "valueUri", *system),
                    p("code", "valueCode", *code),
                    p("display", "valueString", "x"),
                    p("lenient-display-validation", "valueBoolean", true),
                ]),
            ),
            (
                "infer",
                params(vec![
                    p("code", "valueCode", *code),
                    p("inferSystem", "valueBoolean", true),
                ]),
            ),
        ] {
            out.push((
                format!("cs-validate {id} {tag}"),
                "CodeSystem",
                "validate-code",
                q,
            ));
        }
        for (tag, url) in [
            ("fruit", "urn:typed-vs-fruit"),
            ("mixed", "urn:typed-vs-mixed"),
            ("chem", "urn:typed-vs-loinc-chem"),
            ("loinc-all", "http://loinc.org/vs"),
            ("sct-isa", "http://snomed.info/sct?fhir_vs=isa/404684003"),
            ("missing", "urn:typed-vs-none"),
        ] {
            out.push((
                format!("vs-validate {id} {tag}"),
                "ValueSet",
                "validate-code",
                params(vec![
                    p("url", "valueUri", url),
                    p("coding", "valueCoding", coding(system, code)),
                ]),
            ));
        }
        out.push((
            format!("vs-validate {id} mixed-options"),
            "ValueSet",
            "validate-code",
            params(vec![
                p("url", "valueUri", "urn:typed-vs-mixed"),
                p("system", "valueUri", *system),
                p("code", "valueCode", *code),
                p("display", "valueString", "Red apple"),
                p("activeOnly", "valueBoolean", true),
                p("abstract", "valueBoolean", false),
                p("valueset-membership-only", "valueBoolean", true),
            ]),
        ));
    }
    let entry = |system: &str, code: &str, display: Option<&str>| {
        let mut e = vec![
            p("system", "valueUri", system),
            p("code", "valueCode", code),
        ];
        if let Some(d) = display {
            e.push(p("display", "valueString", d));
        }
        json!({"name":"validation","resource":params(e)})
    };
    let mut cs_batch: Vec<Value> = codes.iter().map(|(s, c)| entry(s, c, None)).collect();
    cs_batch.extend(codes.iter().map(|(s, c)| entry(s, c, Some("Apple"))));
    out.push((
        "batch cs".into(),
        "CodeSystem",
        "batch-validate-code",
        params(cs_batch.clone()),
    ));
    let mut vs_batch = vec![p("url", "valueUri", "urn:typed-vs-mixed")];
    vs_batch.extend(cs_batch.iter().take(30).cloned());
    out.push((
        "batch vs".into(),
        "ValueSet",
        "batch-validate-code",
        params(vs_batch),
    ));
    out.push((
        "batch empty".into(),
        "CodeSystem",
        "batch-validate-code",
        params(vec![]),
    ));
    for (system, a, b) in [
        (SCT, "73211009", "22298006"),
        (SCT, "73211009", "73211009"),
        (SCT, "404684003", "73211009"),
        (SCT, "73211009", "404684003"),
        (SCT, "73211009", "999"),
        (FRUIT, "a", "b"),
        (FRUIT, "b", "a"),
        (FRUIT, "b", "c"),
        (LOINC, "718-7", "2160-0"),
    ] {
        out.push((
            format!("subsumes {a} {b}"),
            "CodeSystem",
            "subsumes",
            params(vec![
                p("system", "valueUri", system),
                p("codeA", "valueCode", a),
                p("codeB", "valueCode", b),
            ]),
        ));
    }
    for code in ["a", "b", "d", "e"] {
        out.push((
            format!("translate {code}"),
            "ConceptMap",
            "translate",
            params(vec![
                p("url", "valueUri", "urn:typed-map"),
                p("system", "valueUri", FRUIT),
                p("code", "valueCode", code),
            ]),
        ));
        out.push((
            format!("translate {code} target"),
            "ConceptMap",
            "translate",
            params(vec![
                p("coding", "valueCoding", coding(FRUIT, code)),
                p("targetsystem", "valueUri", SCT),
            ]),
        ));
    }
    out
}

#[test]
#[ignore = "requires the pinned LOINC, RxNorm and International SNOMED CT fixtures"]
fn typed_answers_are_the_bytes_of_the_value_answers() {
    let catalog = Arc::new(
        Catalog::load(
            vec![
                edition("loinc-2.83-ko"),
                edition("rxnorm-03022026-disp"),
                edition("sct-intl-20250201-lo"),
            ],
            resources(),
        )
        .unwrap(),
    );
    let mut lines = vec![];
    let mut all = requests();
    // and a spread of each edition's codes (pages of the whole system), looked up
    for (system, offsets) in [
        (LOINC, [0, 30_000, 90_000]),
        (SCT, [0, 150_000, 300_000]),
        (RXN, [0, 50_000, 200_000]),
    ] {
        for offset in offsets {
            let q = params(vec![
                json!({"name":"valueSet","resource":{"resourceType":"ValueSet","status":"active",
                    "url":"urn:typed-spread","compose":{"include":[{"system":system}]}}}),
                p("offset", "valueInteger", offset),
                p("count", "valueInteger", 12),
            ]);
            let page =
                engine::execute(&catalog.view(vec![], &q), "ValueSet", "expand", &q).unwrap();
            for row in page["expansion"]["contains"].as_array().unwrap() {
                let code = row["code"].as_str().unwrap();
                let base = || {
                    vec![
                        p("system", "valueUri", system),
                        p("code", "valueCode", code),
                    ]
                };
                for (tag, extra) in [
                    ("all", vec![p("property", "valueCode", "*")]),
                    (
                        "des",
                        vec![
                            p("property", "valueCode", "designation"),
                            p("displayLanguage", "valueCode", "de"),
                        ],
                    ),
                ] {
                    let mut q = base();
                    q.extend(extra);
                    all.push((
                        format!("lookup {offset} {code} {tag}"),
                        "CodeSystem",
                        "lookup",
                        params(q),
                    ));
                }
            }
        }
    }
    for (label, kind, op, q) in all {
        for release in [Release::R4, Release::R5] {
            let view = catalog.view(vec![], &q);
            let text = match engine::execute_release_wire(release, &view, kind, op, &q, true) {
                Ok(answer) => serde_json::to_vec(&answer).unwrap(),
                Err(e) => serde_json::to_vec(&e.outcome()).unwrap(),
            };
            // (a `diagnostics` timing would differ from run to run: none is asked for)
            let digest = Sha256::digest(&text);
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            lines.push(format!("{release:?} {label}\t{} {hex}", text.len()));
        }
    }
    let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/typed_answers.golden");
    let written = lines.join("\n") + "\n";
    if std::env::var_os("TYPED_ANSWERS_WRITE").is_some() {
        std::fs::write(&golden, written).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&golden).unwrap();
    let differ: Vec<_> = expected
        .lines()
        .zip(written.lines())
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(expected.lines().count(), lines.len());
    assert!(
        differ.is_empty(),
        "{} of {} answers differ, the first: {:?}",
        differ.len(),
        lines.len(),
        &differ[..differ.len().min(5)]
    );
}
