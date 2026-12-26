//! The answers that read the catalog without running an operation: a resource by id, the
//! CapabilityStatement and TerminologyCapabilities (a search is in `search.rs`).
use super::*;

pub(super) fn read(view: &View, kind: &str, id: &str, release: Release) -> Result<Value, Error> {
    let mut resource = view
        .rest_page(kind, Some(id), 0, 1, |_| true)
        .1
        .pop()
        .ok_or_else(|| Error::new(404, "not-found", format!("{kind}/{id} not found")))?;
    if release == Release::R4 && kind == "ValueSet" {
        fhirsmith_next::release::valueset_from_r5(&mut resource);
    } else if release == Release::R3 {
        fhirsmith_next::release::resource_from_r5(&mut resource, Release::R3);
    }
    Ok(resource)
}

pub(super) fn capability_statement(app: &App) -> Value {
    let (base_url, release, closure) = (app.base_url.as_ref(), app.release, app.config.closure.is_some());
    // tx/workers/metadata.js buildCapabilityStatement, but for what this server does not
    // serve: the `transaction` interaction and the system-level operations FHIRsmith lists
    // without serving them (an open decision, AGENDA)
    let (_, fhir_version, label) = version(app);
    let server = env!("CARGO_PKG_VERSION");
    let operation = |name: &str, definition: &str| json!({"name": name, "definition": definition});
    let core = |kind: &str, name: &str| {
        operation(
            name,
            &format!("http://hl7.org/fhir/OperationDefinition/{kind}-{name}"),
        )
    };
    let resource = |kind: &str, read: &str, search: &str, operations: Vec<Value>| {
        json!({
            "type": kind,
            "interaction": [{"code": "read", "documentation": read}, {"code": "search-type", "documentation": search}],
            "searchParam": [{"name":"url","type":"uri"},{"name":"version","type":"token"},{"name":"name","type":"string"},
                {"name":"title","type":"string"},{"name":"status","type":"token"},{"name":"_id","type":"token"}],
            "operation": operations
        })
    };
    // `$closure` only when the administrator has turned it on, before the others
    // (tx/workers/metadata.js)
    let mut system_operations = Vec::new();
    if app.validator.is_some() {
        system_operations.push(core("Resource", "validate"));
    }
    if closure {
        system_operations.push(operation(
            "closure",
            "http://hl7.org/fhir/OperationDefinition/ConceptMap-closure",
        ));
    }
    system_operations.extend([
        operation(
            "cache-control",
            "http://hl7.org/fhir/tools/OperationDefinition/cache-control",
        ),
        operation(
            "versions",
            "http://hl7.org/fhir/OperationDefinition/fhir-versions",
        ),
    ]);
    let mut cs = json!({
        "resourceType":"CapabilityStatement","id":"FhirServer",
        "extension":[
            {"extension":[
                {"url":"definition","valueCanonical":"http://hl7.org/fhir/uv/tx-tests/FeatureDefinition/test-version"},
                {"url":"value","valueCode":"1.9.3"}
            ],"url":"http://hl7.org/fhir/uv/application-feature/StructureDefinition/feature"},
            {"extension":[
                {"url":"definition","valueCanonical":"http://hl7.org/fhir/uv/tx-ecosystem/FeatureDefinition/CodeSystemAsParameter"},
                {"url":"value","valueBoolean":true}
            ],"url":"http://hl7.org/fhir/uv/application-feature/StructureDefinition/feature"}
        ],
        "url":format!("{base_url}/CapabilityStatement/tx"),"version":format!("{fhir_version}-{server}"),
        "name":format!("FHIRsmithNext{label}"),"title":format!("FHIRsmith Next {label} Capability Statement"),
        "status":"active","date":"2026-11-17",
        "contact":[{"telecom":[{"system":"other","value":"http://example.org/"}]}],
        "description":"FHIR Terminology Server","kind":"instance",
        "instantiates":["http://hl7.org/fhir/CapabilityStatement/terminology-server"],
        "software":{"name":"FHIRsmith Next","version":server,"releaseDate":"2026-11-17"},
        "implementation":{"description":format!("FHIR Server running at {base_url}"),"url":base_url},
        "fhirVersion":fhir_version,"format":["application/fhir+xml","application/fhir+json"],
        "rest":[{"mode":"server","security":{"cors":true},"resource":[
            resource("CodeSystem", "Read a code system", "Search the code systems",
                vec![core("CodeSystem","lookup"), core("CodeSystem","validate-code"), core("CodeSystem","subsumes")]),
            resource("ValueSet", "Read a ValueSet", "Search the value sets",
                vec![core("ValueSet","expand"), core("ValueSet","validate-code"),
                    operation("compare", "http://hl7.org/fhir/tools/OperationDefinition/ValueSet-compare")]),
            resource("ConceptMap", "Read a ConceptMap", "Search the concept maps", vec![core("ConceptMap","translate")])
        ],"operation":system_operations}]
    });
    if release == Release::R3 {
        fhirsmith_next::release::capability_statement_from_r5(&mut cs, Release::R3);
    }
    cs
}

/// tx/workers/metadata.js buildTerminologyCapabilities. A code system's `content` is the
/// R5 element; for R4 the R5 extension carries it (FHIRsmith's conversion to R4).
pub(super) fn terminology_capabilities(
    view: &View,
    base_url: &str,
    release: Release,
    closure: bool,
    label: &str,
) -> Value {
    let mut systems = view.systems();
    if release == Release::R4 {
        for system in &mut systems {
            if let Some(content) = system.as_object_mut().and_then(|s| s.remove("content")) {
                system["extension"] = json!([{
                    "url": "http://hl7.org/fhir/5.0/StructureDefinition/extension-TerminologyCapabilities.codeSystem.content",
                    "valueCode": content
                }]);
            }
        }
    }
    let documented =
        |name: &str, documentation: &str| json!({"name": name, "documentation": documentation});
    let mut parameter = vec![documented(
        "tx-resource",
        "Additional valuesets needed for evaluation e.g. value sets referred to from the import statement of the value set being expanded",
    )];
    for name in [
        "abstract",
        "activeOnly",
        "check-system-version",
        "check-valueset-version",
        "count",
        "default-to-latest-version",
        "default-valueset-version",
        "designation",
        "displayLanguage",
        "excludeNested",
        "excludeNotForUI",
        "excludePostCoordinated",
        "filter",
        "force-system-version",
        "force-valueset-version",
        "includeDefinition",
        "includeDesignations",
        "limit",
        "no-cache",
        "offset",
        "profile",
        "property",
        "sort",
        "system-version",
        "url",
        "useSupplement",
        "valueSet",
        "valueSetVersion",
    ] {
        parameter.push(match name {
            "limit" => documented(name, "Upper bound on the size of the expansion; the operation fails as too-costly beyond it"),
            "sort" => documented(name, "code | display | design | prop:{name}; prefix with - to reverse. Ignored for hierarchical expansions"),
            _ => json!({"name": name}),
        });
    }
    // (`json!` writes a value it is given by serializing it: the lists are put in after,
    // moved, where their places are kept)
    let mut capabilities = json!({
        "resourceType":"TerminologyCapabilities","id":"FhirServer",
        "url":format!("{base_url}/TerminologyCapabilities/tx"),"version":env!("CARGO_PKG_VERSION"),
        "name":format!("FHIRsmithNext{label}Terminology"),"title":format!("FHIRsmith Next {label} Terminology Capabilities"),
        "status":"active","date":"2026-11-17",
        "contact":[{"telecom":[{"system":"other","value":"http://example.org/"}]}],
        "description":"Terminology Capability Statement for FHIR Terminology Server","kind":"instance",
        "codeSystem":null,
        "expansion":{"parameter":null,
            "textFilter":"On code systems loaded from files and packages, a text filter ignores case, and accents on Latin, Greek and Cyrillic letters. It matches concepts whose code, display, definition or a designation contains the text. A filter of several words also matches a display or designation in which each word starts a word, in any order; for this, punctuation and spaces only separate words. The closest matches come first. Other code systems, such as SNOMED CT, LOINC and RxNorm, match text in their own way."},
        "validateCode":{"translations":true},
        "translation":{"needsMap":false}
    });
    capabilities["codeSystem"] = Value::Array(systems);
    capabilities["expansion"]["parameter"] = Value::Array(parameter);
    if closure {
        // closure tables relate concepts within one code system, never across them
        capabilities["closure"] = json!({"translation": false});
    }
    if release == Release::R3 {
        fhirsmith_next::release::terminology_capabilities_from_r5(&mut capabilities, Release::R3);
    }
    capabilities
}
