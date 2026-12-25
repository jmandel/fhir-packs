//! Answers that differed from FHIRsmith af19aea4 (sqlite-v2 with upstream #447, #449, #452) in
//! task 143's probe: language tags read as RFC 5646 says (several variants, extensions,
//! private use; library/languages.js), the display languages a request names (displayLanguage
//! checked as written, a quality after any `=`, Content-Language), designations matched by
//! FHIRsmith's parts (private use ignored, grandfathered tags whole), the status of a code
//! system resource's concepts (tx/cs/cs-cs.js isStandardProperty, getStatus, isInactive,
//! isDeprecated), filters on the known properties with `exists` and `regex`, and a deprecated
//! code outside the value set (tx/workers/validate.js).
use crate::common::editions as edition_files;
use crate::common::fhir::{codes, param, run, try_run};
use fhirsmith_next::Catalog;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::Arc;

const LT: &str = "urn:test:lang-tags";
const KP: &str = "urn:test:known-props";
const LANG: &str = "urn:ietf:bcp:47";

fn fails(catalog: &Arc<Catalog>, kind: &str, operation: &str, params: Vec<Value>) -> String {
    try_run(catalog, kind, operation, params)
        .unwrap_err()
        .message
}

fn p(name: &str, kind: &str, value: impl Into<Value>) -> Value {
    json!({"name":name,(kind):value.into()})
}

fn text(answer: &Value, name: &str) -> Option<String> {
    param(answer, name).map(|p| {
        ["valueString", "valueCode", "valueBoolean"]
            .iter()
            .find_map(|k| p.get(*k))
            .map(|v| v.as_str().map_or(v.to_string(), str::to_owned))
            .unwrap_or_default()
    })
}

fn displays(expansion: &Value) -> Vec<String> {
    expansion["expansion"]["contains"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["display"].as_str().unwrap_or("").to_owned())
        .collect()
}

fn d(language: &str, value: &str) -> Value {
    json!({"language":language,"value":value})
}

/// A code system in English whose designations carry tags of every shape, a value set of
/// it, and a small language registry.
fn languages() -> (tempfile::NamedTempFile, Arc<Catalog>) {
    let mut registry = tempfile::NamedTempFile::new().unwrap();
    write!(
        registry,
        "Type: language\nSubtag: en\nDescription: English\n%%\n\
         Type: language\nSubtag: de\nDescription: German\n%%\n\
         Type: language\nSubtag: sl\nDescription: Slovenian\n%%\n\
         Type: region\nSubtag: CH\nDescription: Switzerland\n%%\n\
         Type: region\nSubtag: US\nDescription: United States\n%%\n\
         Type: variant\nSubtag: rozaj\nDescription: Resian\nPrefix: sl\n%%\n\
         Type: variant\nSubtag: biske\nDescription: The San Giorgio dialect of Resian\nPrefix: sl-rozaj\n%%\n\
         Type: variant\nSubtag: 1994\nDescription: Standardized Resian orthography\nPrefix: sl-rozaj-biske\n%%\n\
         Type: grandfathered\nTag: i-klingon\nDescription: Klingon\n%%\n\
         Type: grandfathered\nTag: i-default\nDescription: Default Language\n"
    )
    .unwrap();
    // Include common ISO 639-1 languages, ISO 3166-1 regions, and scripts so registering
    // this process-global language registry does not reject valid tags in sibling tests.
    for lang in [
        "ar", "bg", "ca", "cs", "da", "el", "es", "et", "fi", "fr", "he", "hi", "hr", "hu", "id",
        "it", "ja", "ko", "lt", "lv", "ms", "nb", "nl", "nn", "no", "pl", "pt", "ro", "ru", "sk",
        "sr", "sv", "th", "tl", "tr", "uk", "uz", "vi", "zh",
    ] {
        write!(
            registry,
            "%%\nType: language\nSubtag: {lang}\nDescription: {lang}\n"
        )
        .unwrap();
    }
    for region in [
        "AR", "AT", "AU", "BE", "BR", "CA", "CL", "CN", "CO", "CZ", "DE", "DK", "ES", "FI", "FR",
        "GB", "GR", "HK", "ID", "IE", "IL", "IN", "IT", "JP", "KR", "LU", "MX", "MY", "NL", "NO",
        "NZ", "PE", "PH", "PL", "PT", "RU", "SA", "SE", "SG", "TH", "TR", "TW", "UA", "UZ", "VN",
        "ZA",
    ] {
        write!(
            registry,
            "%%\nType: region\nSubtag: {region}\nDescription: {region}\n"
        )
        .unwrap();
    }
    for script in [
        "Arab", "Cyrl", "Grek", "Hans", "Hant", "Hebr", "Jpan", "Kore", "Latn",
    ] {
        write!(
            registry,
            "%%\nType: script\nSubtag: {script}\nDescription: {script}\n"
        )
        .unwrap();
    }
    let cs = json!({"resourceType":"CodeSystem","url":LT,"version":"1","status":"active",
        "content":"complete","language":"en","caseSensitive":true,"concept":[
            {"code":"a","display":"Alpha","designation":[d("de","Alpha de"),d("de-CH","Alpha de-CH"),
                d("sl-rozaj-biske","A biske"),d("en-x-custom","Alpha private"),
                d("x-custom","Alpha x"),d("i-klingon","A klingon")]},
            {"code":"b","display":"Beta","designation":[d("en-a-bbb-x-ccc","Beta ext")]},
            {"code":"c","display":"Gamma"}]});
    let vs = json!({"resourceType":"ValueSet","url":format!("{LT}/vs"),"status":"active",
        "compose":{"include":[{"system":LT}]}});
    let catalog = Catalog::load(vec![], vec![cs, vs])
        .unwrap()
        .with_registry_files(Some(registry.path()), None, None)
        .unwrap();
    // (the server's registry is the one tags are matched by: manifest.rs)
    catalog.register_language_registry();
    (registry, Arc::new(catalog))
}

fn expand_in(catalog: &Arc<Catalog>, extra: Vec<Value>) -> Value {
    let mut params = vec![p("url", "valueUri", format!("{LT}/vs"))];
    params.extend(extra);
    run(catalog, "ValueSet", "expand", params)
}

/// library/languages.js (#449): several variants, extensions one singleton at a time, private
/// use last, a tag of private use only; each rule broken is refused with FHIRsmith's words.
#[test]
fn language_tags_are_read_as_rfc_5646_says() {
    let (_registry, catalog) = languages();
    let validate = |code: &str| {
        run(
            &catalog,
            "CodeSystem",
            "validate-code",
            vec![p("url", "valueUri", LANG), p("code", "valueCode", code)],
        )
    };
    let answer = validate("sl-rozaj-biske-1994");
    assert_eq!(text(&answer, "result").as_deref(), Some("true"));
    assert_eq!(
        text(&answer, "display").as_deref(),
        Some(
            "Slovenian (Variant=Resian, The San Giorgio dialect of Resian, Standardized Resian orthography)"
        )
    );
    // a tag of private use only: valid, no language to name
    let answer = validate("x-custom");
    assert_eq!(text(&answer, "result").as_deref(), Some("true"));
    assert_eq!(text(&answer, "display"), None);
    for (code, reason) in [
        (
            "sl-rozaj-rozaj",
            "The variant 'rozaj' is repeated in the code 'sl-rozaj-rozaj'",
        ),
        (
            "en-a",
            "The extension 'a' in the code 'en-a' needs at least one subtag of 2 to 8 letters or digits",
        ),
        (
            "en-u-ca-gregory-u-nu-latn",
            "The extension 'u' is repeated in the code 'en-u-ca-gregory-u-nu-latn'",
        ),
        (
            "en-x",
            "The private use section of the code 'en-x' needs at least one subtag",
        ),
        (
            "en-x-toolongpriv",
            "The private use subtag 'toolongpriv' in the code 'en-x-toolongpriv' is not 1 to 8 letters or digits",
        ),
        (
            "en-*",
            "The wildcard '*' is not allowed in the language code en-*",
        ),
        (
            "sl-1994",
            "The variant '1994' in the code 'sl-1994' may only be used with 'sl-rozaj-biske', not with 'sl'",
        ),
    ] {
        let answer = validate(code);
        assert_eq!(text(&answer, "result").as_deref(), Some("false"), "{code}");
        let issues = param(&answer, "issues").unwrap()["resource"]["issue"].to_string();
        assert!(issues.contains(reason), "{code}: {issues}");
    }
}

/// tx/params.js: displayLanguage is read as written (`de-ch` names no region CH) and every
/// rule of the parser applies; an Accept-Language entry the parser refuses too.
#[test]
fn display_languages_are_checked_as_written() {
    let (_registry, catalog) = languages();
    for bad in ["de-ch", "sl-rozaj-rozaj", "en-a", "en-x"] {
        let message = fails(
            &catalog,
            "ValueSet",
            "expand",
            vec![
                p("url", "valueUri", format!("{LT}/vs")),
                p("displayLanguage", "valueCode", bad),
            ],
        );
        assert_eq!(message, format!("Invalid displayLanguage: '{bad}'"));
    }
    // (an HTTP header's entry the parser refuses is left out: task 160)
    assert_eq!(
        catalog
            .readable_http_languages("en-a-bbb-a-ccc, de")
            .as_deref(),
        Some("de")
    );
    assert_eq!(catalog.readable_http_languages("x-custom;q=0.9, de"), None);
    assert_eq!(catalog.readable_http_languages("sl-rozaj-biske"), None);
}

/// designations.js `_langMatches` with languages.js `matches`: an exact match compares every
/// part but private use, a grandfathered tag is a language of its own, a private use tag
/// has the empty language.
#[test]
fn designations_match_by_fhirsmiths_parts() {
    let (_registry, catalog) = languages();
    let shown = |language: &str| {
        displays(&expand_in(
            &catalog,
            vec![p("displayLanguage", "valueCode", language)],
        ))
    };
    // private use is not compared: the code system's own English display
    assert_eq!(shown("en-x-custom"), ["Alpha", "Beta", "Gamma"]);
    // the extension is: en-a-bbb is the tag en-a-bbb-x-ccc
    assert_eq!(shown("en-a-bbb"), ["Alpha", "Beta ext", "Gamma"]);
    assert_eq!(shown("x-a"), ["Alpha x", "Beta", "Gamma"]);
    assert_eq!(shown("sl-rozaj-biske"), ["A biske", "Beta", "Gamma"]);
    assert_eq!(shown("i-klingon"), ["A klingon", "Beta", "Gamma"]);
    assert_eq!(shown("de-CH"), ["Alpha de-CH", "Beta", "Gamma"]);
}

/// languages.js fromAcceptLanguage: the quality is the number after the `=` of the second
/// field, whatever its name; Content-Language is the HTTP language without an Accept-Language.
#[test]
fn http_languages_as_fhirsmith_reads_them() {
    let (_registry, catalog) = languages();
    let answer = expand_in(
        &catalog,
        vec![p("__Accept-Language", "valueCode", "de;Q=0.5,i-klingon")],
    );
    assert_eq!(displays(&answer)[0], "A klingon");
    let answer = expand_in(&catalog, vec![p("__Content-Language", "valueCode", "de")]);
    assert_eq!(displays(&answer)[0], "Alpha de");
    let answer = expand_in(
        &catalog,
        vec![
            p("__Content-Language", "valueCode", "de"),
            p("__Accept-Language", "valueCode", "i-klingon"),
        ],
    );
    assert_eq!(displays(&answer)[0], "A klingon");
    // expand.js useDesignation: a bcp:47 designation selector is compared as written
    let answer = expand_in(
        &catalog,
        vec![
            p("includeDesignations", "valueBoolean", true),
            p("designation", "valueString", format!("{LANG}|DE-CH")),
        ],
    );
    assert!(
        answer["expansion"]["contains"][0]
            .get("designation")
            .is_none()
    );
}

/// An include designation chosen as the display (a language the code system lacks) leaves
/// the code system's display a designation, and is not listed again.
#[test]
fn an_include_designation_shown_leaves_the_display_a_designation() {
    let (_registry, catalog) = languages();
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":LT,
        "concept":[{"code":"c","designation":[d("de-CH","Gamma de-CH")]}]}]}});
    let answer = run(
        &catalog,
        "ValueSet",
        "expand",
        vec![
            p("valueSet", "resource", vs),
            p("displayLanguage", "valueCode", "de-CH"),
            p("includeDesignations", "valueBoolean", true),
        ],
    );
    let row = &answer["expansion"]["contains"][0];
    assert_eq!(row["display"], "Gamma de-CH");
    assert_eq!(
        row["designation"],
        json!([{"language":"en","use":{"system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
            "code":"preferredForLanguage","display":"Preferred For Language"},"value":"Gamma"}])
    );
}

fn concept(code: &str, properties: Value, status_extension: Option<&str>) -> Value {
    let mut c = json!({"code":code,"display":code.to_uppercase(),"property":properties});
    if let Some(status) = status_extension {
        c["extension"] = json!([{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status","valueCode":status}]);
    }
    c
}

/// Concepts that state their status in each way core's CodeSystemUtilities reads, and a
/// property declared under another code by the standard uri.
fn known() -> Arc<Catalog> {
    let cs = json!({"resourceType":"CodeSystem","url":KP,"version":"1","status":"active",
    "content":"complete","caseSensitive":true,
    "property":[{"code":"st","uri":"http://hl7.org/fhir/concept-properties#status","type":"code"},
        {"code":"deprecated","uri":"http://example.org/my-deprecated","type":"boolean"}],
    "concept":[
        concept("plain", json!([]), None),
        concept("dep-past", json!([{"code":"deprecationDate","valueDateTime":"2020-01-01"}]), None),
        concept("dep-future", json!([{"code":"deprecationDate","valueDateTime":"2099-01-01"}]), None),
        concept("st-retired", json!([{"code":"st","valueCode":"retired"}]), None),
        concept("own-deprecated", json!([{"code":"deprecated","valueBoolean":true}]), None),
        concept("withdrawn", json!([]), Some("withdrawn")),
        concept("dep-and-retired", json!([{"code":"retired","valueBoolean":true}]), Some("trial-use")),
        concept("active-dep-past", json!([{"code":"st","valueCode":"active"},
            {"code":"deprecationDate","valueDateTime":"2020-01-01"}]), None),
    ]});
    Arc::new(Catalog::load(vec![], vec![cs]).unwrap())
}

fn filtered(catalog: &Arc<Catalog>, property: &str, op: &str, value: &str) -> Vec<String> {
    let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":KP,
        "filter":[{"property":property,"op":op,"value":value}]}]}});
    codes(&run(
        catalog,
        "ValueSet",
        "expand",
        vec![p("valueSet", "resource", vs)],
    ))
}

/// tx/cs/cs-cs.js (#447, #452): the standard properties by uri or by code, a code system's
/// own `deprecated` is not the standard one, a passed deprecationDate deprecates, a status
/// property wins over the others, legacy `retired`; filters take `exists` and `regex` too.
#[test]
fn known_properties_and_status_as_fhirsmith_reads_them() {
    let catalog = known();
    assert_eq!(
        filtered(&catalog, "status", "=", "deprecated"),
        ["dep-past"]
    );
    assert_eq!(
        filtered(&catalog, "status", "=", "retired"),
        ["st-retired", "dep-and-retired"]
    );
    assert_eq!(
        filtered(&catalog, "inactive", "=", "true"),
        ["st-retired", "withdrawn"]
    );
    assert_eq!(
        filtered(&catalog, "deprecated", "=", "true"),
        // (the code system's own `deprecated`, not the standard one)
        ["own-deprecated"]
    );
    assert_eq!(
        filtered(&catalog, "status", "exists", "false"),
        ["plain", "dep-future", "own-deprecated"]
    );
    assert_eq!(
        filtered(&catalog, "status", "regex", "(retired|withdrawn)"),
        ["st-retired", "withdrawn", "dep-and-retired"]
    );
    // an invalid pattern selects nothing
    assert!(filtered(&catalog, "status", "regex", "[unclosed").is_empty());
    let message = {
        let vs = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":KP,
            "filter":[{"property":"status","op":"is-a","value":"retired"}]}]}});
        fails(
            &catalog,
            "ValueSet",
            "expand",
            vec![p("valueSet", "resource", vs)],
        )
    };
    assert!(message.contains("status is-a retired"), "{message}");
}

/// validate.js: a deprecated code is reported whether or not it is in the value set, unless
/// only membership is asked; a withdrawn one has the status withdrawn.
#[test]
fn a_deprecated_code_outside_the_value_set_is_reported() {
    let catalog = known();
    let outside = json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{"system":KP,
        "concept":[{"code":"plain"}]}]}});
    let validate = |code: &str, extra: Vec<Value>| {
        let mut params = vec![
            p("valueSet", "resource", outside.clone()),
            p("system", "valueUri", KP),
            p("code", "valueCode", code),
        ];
        params.extend(extra);
        run(&catalog, "ValueSet", "validate-code", params)
    };
    let answer = validate("dep-past", vec![]);
    assert_eq!(text(&answer, "status").as_deref(), Some("deprecated"));
    assert!(
        text(&answer, "message")
            .unwrap()
            .contains("The concept 'dep-past' is deprecated and its use should be reviewed")
    );
    let answer = validate(
        "dep-past",
        vec![p("valueset-membership-only", "valueBoolean", true)],
    );
    assert_eq!(text(&answer, "status"), None);
    assert_eq!(text(&answer, "display"), None);
    assert_eq!(text(&answer, "version"), None);
    let answer = validate("dep-past", vec![]);
    assert_eq!(text(&answer, "display").as_deref(), Some("DEP-PAST"));
    // a CodeableConcept: the status parameter, the warning after the error
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("valueSet", "resource", outside.clone()),
            p(
                "codeableConcept",
                "valueCodeableConcept",
                json!({"coding":[{"system":KP,"code":"dep-past"}]}),
            ),
        ],
    );
    assert_eq!(text(&answer, "status").as_deref(), Some("deprecated"));
    assert!(
        text(&answer, "message")
            .unwrap()
            .starts_with("No valid coding was found for the value set '(unidentified)'")
    );
    let severities: Vec<String> = param(&answer, "issues").unwrap()["resource"]["issue"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["severity"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(severities, ["information", "error", "warning"]);
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", KP),
            p("code", "valueCode", "withdrawn"),
        ],
    );
    assert_eq!(text(&answer, "status").as_deref(), Some("withdrawn"));
    assert!(
        text(&answer, "message")
            .unwrap()
            .contains("has a status of withdrawn and inactive")
    );
    // a status property that says active: not deprecated, whatever its date
    let answer = run(
        &catalog,
        "CodeSystem",
        "validate-code",
        vec![
            p("url", "valueUri", KP),
            p("code", "valueCode", "active-dep-past"),
        ],
    );
    assert_eq!(text(&answer, "status"), None);
}

/// languages.js fromAcceptLanguage(…, addWildcard = !validating): an operation that does not
/// validate has `*` at quality 0.01 after the languages it names, which the code system's
/// display answers, so a language of a lower quality is never reached; a validation has none.
#[test]
fn an_implicit_wildcard_comes_before_a_language_below_it() {
    let (_registry, catalog) = languages();
    let shown = |language: &str| {
        displays(&expand_in(
            &catalog,
            vec![p("displayLanguage", "valueCode", language)],
        ))[0]
            .clone()
    };
    assert_eq!(shown("de;q=0.001"), "Alpha");
    assert_eq!(shown("de;q=0.01"), "Alpha de");
    assert_eq!(shown("*;q=0.5,de;q=0.001"), "Alpha");
    let answer = run(
        &catalog,
        "ValueSet",
        "validate-code",
        vec![
            p("url", "valueUri", format!("{LT}/vs")),
            p("system", "valueUri", LT),
            p("code", "valueCode", "a"),
            p("displayLanguage", "valueCode", "de;q=0.001"),
        ],
    );
    assert_eq!(text(&answer, "display").as_deref(), Some("Alpha de"));
}

/// cs-cs.js extendLookup tests a property's value for truth: an empty text is listed by the
/// property's code alone.
#[test]
fn a_property_with_an_empty_value_is_listed_by_its_code() {
    let cs = json!({"resourceType":"CodeSystem","url":KP,"version":"1","status":"active",
        "content":"complete","concept":[{"code":"e","display":"E",
            "property":[{"code":"status","valueCode":""},{"code":"kind","valueString":""}]}]});
    let catalog = Arc::new(Catalog::load(vec![], vec![cs]).unwrap());
    let answer = run(
        &catalog,
        "CodeSystem",
        "lookup",
        vec![
            p("system", "valueUri", KP),
            p("code", "valueCode", "e"),
            p("property", "valueCode", "*"),
        ],
    );
    let parts: Vec<&Value> = answer["parameter"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| {
            q["name"] == "property"
                && matches!(q["part"][0]["valueCode"].as_str(), Some("status" | "kind"))
        })
        .collect();
    assert_eq!(parts.len(), 2, "{answer}");
    for q in parts {
        assert_eq!(q["part"].as_array().unwrap().len(), 1, "{q}");
    }
}

fn edition(file: &str) -> std::path::PathBuf {
    edition_files::fixtures_dir().join(format!("{file}.db"))
}

/// Plain `en` is no SNOMED CT dialect: the English synonym that is the display answers it as
/// a designation in a requested language does, so the edition's display is listed first, in
/// the edition's default language, and the synonym is not listed again (designations.js
/// preferredDesignation, sqlite-v2 provider.js _designations). `en-US` and no language are
/// answered by the dialect, as before.
#[test]
#[ignore = "needs the pinned SNOMED CT fixture edition"]
fn plain_en_on_snomed_ct_lists_the_editions_display() {
    const SCT: &str = "http://snomed.info/sct";
    let catalog = edition_files::shared_catalog([edition("sct-intl-20260701-lo")]);
    let expand = |language: Option<&str>| {
        let mut params = vec![
            p(
                "valueSet",
                "resource",
                json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
                "system":SCT,"concept":[{"code":"22298006"}]}]}}),
            ),
            p("includeDesignations", "valueBoolean", true),
        ];
        if let Some(language) = language {
            params.push(p("displayLanguage", "valueCode", language));
        }
        run(&catalog, "ValueSet", "expand", params)["expansion"]["contains"][0].clone()
    };
    let concept = expand(Some("en"));
    assert_eq!(concept["display"], "Myocardial infarction");
    let designations = concept["designation"].as_array().unwrap();
    assert_eq!(designations[0]["language"], "en-US", "{concept}");
    assert_eq!(designations[0]["use"]["code"], "preferredForLanguage");
    assert!(
        !designations
            .iter()
            .any(|d| d["use"]["code"] == "900000000000013009"
                && d["value"] == "Myocardial infarction"),
        "{concept}"
    );
    // a defaultDisplayLanguage, which FHIRsmith does not read, changes nothing
    let mut params = vec![
        p(
            "valueSet",
            "resource",
            json!({"resourceType":"ValueSet","status":"active","compose":{"include":[{
            "system":SCT,"concept":[{"code":"22298006"}]}]}}),
        ),
        p("includeDesignations", "valueBoolean", true),
        p("defaultDisplayLanguage", "valueCode", "en"),
    ];
    let concept =
        run(&catalog, "ValueSet", "expand", std::mem::take(&mut params))["expansion"]["contains"]
            [0]
        .clone();
    assert!(
        concept["designation"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["use"]["code"] != "preferredForLanguage"),
        "{concept}"
    );
    for language in [Some("en-US"), None] {
        let concept = expand(language);
        assert!(
            concept["designation"]
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d["use"]["code"] != "preferredForLanguage"),
            "{concept}"
        );
    }
}
