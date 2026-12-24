//! Tests of the generator with a small core package made for them.

use super::*;
use crate::json;
use crate::package::Package;
use crate::tree;

/// A type definition; elements are written as `path min max types [#reference]`.
fn type_json(name: &str, kind: &str, base: &str, elements: &str) -> String {
    let abstracts = ["Element", "BackboneElement", "Resource", "DomainResource"];
    let derivation = match base {
        "" => String::new(),
        b => format!(
            r#""baseDefinition":"http://hl7.org/fhir/StructureDefinition/{b}","derivation":"specialization","#
        ),
    };
    let elements = elements.lines().map(str::trim).filter(|l| !l.is_empty()).map(|line| {
        let parts: Vec<&str> = line.split(' ').collect();
        let (path, min, max) = (parts[0], parts[1], parts[2]);
        let types = match parts.get(3) {
            None => String::new(),
            Some(r) if r.starts_with('#') => format!(r#","contentReference":"{r}""#),
            Some(types) => {
                let types: Vec<String> =
                    types.split('|').map(|t| format!(r#"{{"code":"{t}"}}"#)).collect();
                format!(r#","type":[{}]"#, types.join(","))
            }
        };
        format!(
            r#"{{"id":"{path}","path":"{path}","min":{min},"max":"{max}","definition":"About {path}",
                "base":{{"path":"{path}","min":{min},"max":"{max}"}}{types}}}"#
        )
    });
    let elements = elements.collect::<Vec<_>>().join(",");
    format!(
        r#"{{"resourceType":"StructureDefinition","id":"{name}",{derivation}
            "url":"http://hl7.org/fhir/StructureDefinition/{name}","version":"5.0.0","name":"{name}",
            "kind":"{kind}","abstract":{},"type":"{name}",
            "snapshot":{{"element":[{elements}]}},"differential":{{"element":[{elements}]}}}}"#,
        abstracts.contains(&name)
    )
}

const PERSON: &str = "
    Person 0 *
    Person.id 0 1 http://hl7.org/fhirpath/System.String
    Person.extension 0 * Extension
    Person.name 0 * Name
    Person.value[x] 0 1 string|Name
    Person.part 0 * BackboneElement
    Person.part.id 0 1 http://hl7.org/fhirpath/System.String
    Person.part.extension 0 * Extension
    Person.part.code 0 1 string
    Person.part.part 0 * #Person.part";

fn context() -> Context {
    let element = |name: &str, rest: &str| {
        format!("{name} 0 *\n{name}.id 0 1 http://hl7.org/fhirpath/System.String\n{name}.extension 0 * Extension\n{rest}")
    };
    let types = [
        type_json("Element", "complex-type", "", &element("Element", "")),
        type_json("BackboneElement", "complex-type", "Element", &element("BackboneElement", "")),
        type_json("string", "primitive-type", "Element", &element("string", "")),
        type_json("uri", "primitive-type", "Element", &element("uri", "")),
        type_json(
            "Name",
            "complex-type",
            "Element",
            &element("Name", "Name.use 0 1 string\nName.family 0 1 string"),
        ),
        type_json(
            "Extension",
            "complex-type",
            "Element",
            &element("Extension", "Extension.url 1 1 uri\nExtension.value[x] 0 1 string|Name"),
        ),
        type_json("Person", "resource", "", PERSON),
    ];
    let manifest = r#"{"name":"hl7.fhir.r5.core","version":"5.0.0","fhirVersions":["5.0.0"]}"#;
    let mut archive = tar::Builder::new(Vec::new());
    let files = types.iter().enumerate().map(|(i, t)| (format!("package/{i}.json"), t.as_str()));
    for (name, text) in files.chain([("package/package.json".to_string(), manifest)]) {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive.append_data(&mut header, name, text.as_bytes()).unwrap();
    }
    let data = archive.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, &data).unwrap();
    Context::new(Arc::new(Package::from_tgz(&gz.finish().unwrap()).unwrap()))
}

fn profile(name: &str, base: &str, elements: &str) -> StructureDefinition {
    let base = if base.contains('/') { base.to_string() } else { crate::definitions::type_url(base) };
    let text = format!(
        r#"{{"resourceType":"StructureDefinition","id":"{name}","url":"http://x/{name}","name":"{name}",
            "kind":"resource","abstract":false,"type":"Person","baseDefinition":"{base}",
            "derivation":"constraint","differential":{{"element":[{elements}]}}}}"#
    );
    StructureDefinition::read(json::parse(&text).unwrap(), None)
}

fn make(context: &Context, elements: &str) -> Result<StructureDefinition, String> {
    let options = Options { new_slicing: true, ..Options::default() };
    generate(context, &profile("p", "Person", elements), &options, None).map_err(String::from)
}

fn ids(sd: &StructureDefinition) -> Vec<&str> {
    sd.snapshot.iter().map(|e| e.id.as_str()).collect()
}

fn errors(sd: &StructureDefinition) -> Vec<&str> {
    let messages = &sd.generated.as_ref().unwrap().messages;
    messages.iter().filter(|m| m.severity.is_error()).map(|m| m.text.as_str()).collect()
}

#[test]
fn keeps_what_is_not_constrained() {
    let context = context();
    let sd = make(&context, r#"{"path":"Person.name","min":1,"short":"mine"}"#).unwrap();
    assert_eq!(ids(&sd).len(), 10);
    let name = sd.element_by_id("Person.name").unwrap();
    assert_eq!((name.min(), name.repeats()), (1, true));
    assert_eq!(name.source.str_at("short"), Some("mine"));
    assert_eq!(name.source.str_at("definition"), Some("About Person.name"));
    assert_eq!(name.source.get("base").unwrap().str_at("path"), Some("Person.name"));
}

#[test]
fn goes_into_types() {
    let context = context();
    let sd = make(&context, r#"{"path":"Person.name.family","min":1}"#).unwrap();
    let family = sd.element_by_id("Person.name.family").unwrap();
    assert_eq!(family.min(), 1);
    assert_eq!(family.source.get("base").unwrap().str_at("path"), Some("Name.family"));
    assert!(sd.element_by_id("Person.name.use").is_some());
}

#[test]
fn slices_with_their_content() {
    let context = context();
    let by_use = r#"{"path":"Person.name","slicing":{"discriminator":[{"type":"value","path":"use"}],"rules":"open"}},
        {"path":"Person.name","sliceName":"a","min":1,"max":"1"},
        {"path":"Person.name.use","fixedString":"official"},
        {"path":"Person.name","sliceName":"b"}"#;
    let sd = make(&context, by_use).unwrap();
    let use_of_a = sd.element_by_id("Person.name:a.use").unwrap();
    assert_eq!(use_of_a.fixed().unwrap().text(), Some("official"));
    let index = sd.snapshot.iter().position(|e| e.id == "Person.name").unwrap();
    let slices: Vec<_> = sd.slices(index).iter().map(|e| e.id.clone()).collect();
    assert_eq!(slices, ["Person.name:a", "Person.name:b"]);
    // The slicer says how many there have to be, but does not get the content of its slices.
    assert!(sd.element_by_id("Person.name.use").is_none());
}

#[test]
fn slices_whose_names_have_no_value() {
    let context = context();
    let slicer = r#"{"path":"Person.name","slicing":{"discriminator":[{"type":"value","path":"use"}],"rules":"open"}}"#;
    let slice = |id: &str| format!(r#"{{"path":"Person.name","_sliceName":{{"id":"{id}"}},"min":1}}"#);
    // It is a slice while it is made, and then has no name.
    let sd = make(&context, &format!("{slicer},{}", slice("x"))).unwrap();
    let names: Vec<_> = sd.snapshot.iter().filter(|e| e.path == "Person.name").map(|e| e.has_slice_name()).collect();
    assert_eq!(names, [false, false]);
    let twice = make(&context, &format!("{slicer},{},{}", slice("x"), slice("y"))).unwrap_err();
    assert!(twice.contains("'null' is used more than once"), "{twice}");
}

#[test]
fn slices_choices_by_type() {
    let context = context();
    let sd = make(&context, r#"{"path":"Person.valueString","min":1}"#).unwrap();
    let slicer = sd.element_by_id("Person.value[x]").unwrap();
    assert!(slicer.slicing.is_some());
    let slice = sd.element_by_id("Person.value[x]:valueString").unwrap();
    assert_eq!((slice.single_type(), slice.min()), (Some("string"), 1));
}

#[test]
fn follows_content_references() {
    let context = context();
    let sd = make(&context, r#"{"path":"Person.part.part.code","min":1}"#).unwrap();
    let inner = sd.element_by_id("Person.part.part").unwrap();
    assert_eq!(inner.content_reference, None);
    assert_eq!(inner.single_type(), Some("BackboneElement"));
    assert_eq!(sd.element_by_id("Person.part.part.code").unwrap().min(), 1);
    assert_eq!(sd.element_by_id("Person.part.code").unwrap().min(), 0);
}

#[test]
fn reports_what_contradicts_the_base() {
    let context = context();
    let sd = make(&context, r#"{"path":"Person.name","min":1},{"path":"Person.part","max":"0"}"#);
    let base = sd.unwrap();
    let derived = profile("q", "http://x/p", r#"{"path":"Person.name","min":0}"#);
    let sd = generate_with_base(&context, &Arc::new(base), &derived, &Options::default(), None);
    assert!(errors(&sd.unwrap())[0].contains("min"));

    let unknown = make(&context, r#"{"path":"Person.nickname","min":1}"#).unwrap();
    assert!(errors(&unknown)[0].contains("Person.nickname"), "{:?}", errors(&unknown));
}

/// Java asks a mapping of the profile for its text when there is only an extension.
#[test]
fn compares_mappings_without_a_value() {
    let context = context();
    let with = |sd: StructureDefinition, mapping: &str| {
        let mut source = sd.source.clone();
        tree::set(&mut source, "mapping", json::parse(mapping).unwrap());
        StructureDefinition::read(source, None)
    };
    let base = with(profile("b", "Person", ""), r#"[{"identity":"a","uri":"http://a"}]"#);
    let base = Arc::new(generate(&context, &base, &Options::default(), None).unwrap());
    let make = |mapping: &str| {
        let sd = with(profile("p", "http://x/b", ""), mapping);
        generate_with_base(&context, &base, &sd, &Options::default(), None).map_err(String::from)
    };
    let text = make(r#"[{"identity":"a","_uri":{"extension":[{"url":"http://x"}]}}]"#).unwrap_err();
    assert!(text.ends_with("StructureDefinitionMappingComponent.getUri()\" is null"), "{text}");
    assert!(make(r#"[{"identity":"a"}]"#).is_ok());
}

/// Java adds the extensions of the base before it reads the differential, and keeps them if that fails.
#[test]
fn keeps_what_a_failure_leaves() {
    let context = context();
    let extended = |sd: StructureDefinition| {
        let mut source = sd.source.clone();
        let text = r#"[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-compliesWithProfile","valueCanonical":"http://x/q"}]"#;
        tree::set(&mut source, "extension", json::parse(text).unwrap());
        StructureDefinition::read(source, None)
    };
    let base = extended(profile("b", "Person", r#"{"path":"Person.name","min":1}"#));
    let base = Arc::new(generate(&context, &base, &Options::default(), None).unwrap());
    let sd = profile("p", "http://x/b", r#"{"path":"Person.id","max":"many"}"#);
    let (_, left) = generate_or_leave(&context, &base, &sd, &Options::default(), None).unwrap_err();
    assert_eq!(left.source.list("extension").len(), 1);
    assert!(sd.source.list("extension").is_empty());
}

#[test]
fn tells_errors_from_exceptions() {
    let context = context();
    let fails = |element: &str| {
        let sd = profile("p", "Person", element);
        generate(&context, &sd, &Options::default(), None).unwrap_err()
    };
    let text = r#"For input string: "many""#.to_string();
    let limited = r#"{"path":"Person.id","max":"many"}"#;
    assert_eq!(fails(limited), Error::Exception(text));
    let typed = r#"{"path":"Person","type":[{"code":"Person"}]}"#;
    assert!(matches!(fails(typed), Error::Fatal(_)));
}

#[test]
fn completes_structures_on_demand() {
    let mut context = context();
    context.add_structure(profile("a", "Person", r#"{"path":"Person.name","min":1}"#));
    context.add_structure(profile("b", "http://x/a", r#"{"path":"Person.name","max":"1"}"#));
    context.add_structure(profile("c", "http://x/none", r#"{"path":"Person.name","max":"1"}"#));
    let b = context.fetch_structure("http://x/b", None).unwrap();
    let name = b.element_by_id("Person.name").unwrap();
    assert_eq!((name.min(), name.max()), (1, Ok(1)));
    let again = context.fetch_structure("http://x/b", None).unwrap();
    assert!(Arc::ptr_eq(&b, &again));
    let c = context.fetch_structure("http://x/c", None).unwrap();
    assert!(c.snapshot.is_empty());
    let error = c.generated.as_ref().unwrap().error.clone().unwrap();
    assert!(error.contains("http://x/none"), "{error}");
}

#[test]
fn a_failed_structure_keeps_its_own_extensions() {
    let mut context = context();
    // The base fails, and is made again for the one that is based on it.
    context.add_structure(profile("a", "Person", r#"{"path":"Person.name","type":[{"code":"uri"}]}"#));
    let mut b = profile("b", "http://x/a", r#"{"path":"Person.name","min":1}"#);
    crate::tree::add_extension(&mut b.source, crate::tree::make_extension("http://x/e", ("valueCode", crate::tree::string("y"))));
    context.add_structure(b);
    let b = context.fetch_structure("http://x/b", None).unwrap();
    assert!(b.snapshot.is_empty());
    assert_eq!(b.source.list("extension").len(), 1);
}

#[test]
fn structures_can_be_based_on_each_other() {
    let mut context = context();
    context.add_structure(profile("a", "http://x/b", r#"{"path":"Person.name","min":1}"#));
    context.add_structure(profile("b", "http://x/a", r#"{"path":"Person.name","min":1}"#));
    let a = context.fetch_structure("http://x/a", None).unwrap();
    assert!(a.snapshot.is_empty() && a.generated.as_ref().unwrap().error.is_some());
}

#[test]
fn a_structure_can_be_based_on_itself() {
    let mut context = context();
    context.add_structure(profile("a", "http://x/a", r#"{"path":"Person.name","min":1}"#));
    // Another one with the same URL, as when a file is validated that was loaded before.
    let own = profile("a", "http://x/a", r#"{"path":"Person.name","min":1}"#);
    assert!(generate(&context, &own, &Options::default(), None).is_err());
}

#[test]
fn a_target_profile_can_impose_itself() {
    let mut context = context();
    let read = |text: &str| StructureDefinition::read(json::parse(text).unwrap(), None);
    let elements = "Reference 0 *\nReference.extension 0 * Extension";
    context.add_structure(read(&type_json("Reference", "complex-type", "Element", elements)));
    let thing = type_json("Thing", "resource", "", "Thing 0 *\nThing.owner 0 1 Reference");
    let owned = r#""code":"Reference","targetProfile":["http://hl7.org/fhir/StructureDefinition/Person"]"#;
    context.add_structure(read(&thing.replace(r#""code":"Reference""#, owned)));
    let impose = "http://hl7.org/fhir/StructureDefinition/structuredefinition-imposeProfile";
    let mut a = profile("a", "Name", r#"{"path":"Person.name","min":1}"#);
    crate::tree::add_extension(&mut a.source, crate::tree::make_extension(impose, ("valueCanonical", crate::tree::string("http://x/a"))));
    context.add_structure(a);
    let stated = r#"{"path":"Thing.owner","type":[{"code":"Reference","targetProfile":["http://x/a"]}]}"#;
    let text = profile("b", "Thing", stated).source.to_string().replace(r#""type":"Person""#, r#""type":"Thing""#);
    context.add_structure(read(&text));
    let b = context.fetch_structure("http://x/b", None).unwrap();
    let made = b.generated.as_ref().unwrap();
    assert_eq!(b.snapshot.len(), 2, "{:?}", made.error);
}

#[test]
fn threads_share_a_context() {
    let mut context = context();
    for i in 0..20 {
        let base = if i == 0 { "Person".to_string() } else { format!("http://x/{}", i - 1) };
        context.add_structure(profile(&i.to_string(), &base, r#"{"path":"Person.name","min":1}"#));
    }
    let context = &context;
    std::thread::scope(|scope| {
        for t in 0..4 {
            scope.spawn(move || {
                for i in 0..20 {
                    let i = if t % 2 == 0 { i } else { 19 - i };
                    let sd = context.fetch_structure(&format!("http://x/{i}"), None).unwrap();
                    assert_eq!(sd.element_by_id("Person.name").unwrap().min(), 1);
                }
            });
        }
    });
}

#[test]
fn additional_bases_add_to_the_differential() {
    let mut context = context();
    let other = r#"{"path":"Person.name","min":1},{"path":"Person.name.use","fixedString":"official"}"#;
    context.add_structure(profile("other", "Person", other));
    let mut sd = profile("p", "Person", r#"{"path":"Person.name","max":"1"}"#);
    let url = "http://hl7.org/fhir/StructureDefinition/structuredefinition-additionalBase";
    let extension = tree::make_extension(url, ("valueCanonical", tree::string("http://x/other")));
    tree::add_extension(&mut sd.source, extension);
    let sd = generate(&context, &sd, &Options::default(), None).unwrap();
    let name = sd.element_by_id("Person.name").unwrap();
    assert_eq!((name.min(), name.max()), (1, Ok(1)));
    let use_ = sd.element_by_id("Person.name.use").unwrap();
    assert_eq!(use_.fixed().unwrap().text(), Some("official"));
}

#[test]
fn additional_bases_that_are_not_there() {
    let error = |base: &str, elements: &str| {
        let mut context = context();
        context.add_structure(profile("other", "Person", elements));
        let mut sd = profile("p", "Person", r#"{"path":"Person"}"#);
        let extension = r#"{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-additionalBase"BASE}"#;
        tree::add_extension(&mut sd.source, json::parse(&extension.replace("BASE", base)).unwrap());
        generate(&context, &sd, &Options::default(), None).err().map(String::from).unwrap_or_default()
    };
    let (other, person) = (r#","valueCanonical":"http://x/other""#, r#"{"path":"Person"}"#);
    assert_eq!(error(other, person), "");
    assert_eq!(error(r#","valueCanonical":"http://x/nope""#, person), "Unable to find additional base 'http://x/nope'");
    assert_eq!(error(r#","_valueCanonical":{"id":"a"}"#, person), "Unable to find additional base 'null'");
    assert!(error("", person).contains("DataType.primitiveValue()"));
    assert!(error(other, r#"{"id":"a"},{"path":"Person.name"}"#).contains("String.contains(java.lang.CharSequence)"));
    assert!(error(other, r#"{"path":"Person"},{"id":"a"}"#).contains("String.split(String)"));
}

/// Expands value sets that list their codes.
struct ListedCodes;

impl Terminology for ListedCodes {
    fn find(&self, url: &str) -> Option<Resource> {
        let node = json::parse(r#"{"resourceType":"ValueSet","codes":["c"]}"#).unwrap();
        (url == "http://x/on-server").then(|| Resource { node: Arc::new(node), package: None })
    }

    fn expand(&self, value_set: &Resource) -> Option<Expansion> {
        let codes = value_set.node.list("codes").iter().filter_map(|c| c.as_str());
        let code = |c: &str| Code { system: "http://s".into(), code: c.into(), ..Code::default() };
        Some(Expansion { too_costly: false, codes: codes.map(code).collect() })
    }

    fn contains(&self, value_set: &Resource, code: &Code) -> bool {
        self.expand(value_set).unwrap().codes.contains(code)
    }
}

#[test]
fn required_bindings_can_only_get_narrower() {
    let mut context = context();
    for (name, codes) in [("all", r#""a","b""#), ("some", r#""a""#), ("other", r#""b","c""#)] {
        let text = format!(
            r#"{{"resourceType":"ValueSet","url":"http://x/{name}","version":"1","codes":[{codes}]}}"#
        );
        context.add_resource_of(json::parse(&text).unwrap(), "6.0.0").unwrap();
    }
    let bind = |value_set: &str| {
        format!(r#"{{"path":"Person.part.code","binding":{{"strength":"required","valueSet":"http://x/{value_set}"}}}}"#)
    };
    let base = Arc::new(make(&context, &bind("all")).unwrap());
    let derive = |value_set: &str, terminology: Option<&dyn Terminology>| {
        let derived = profile("q", "http://x/p", &bind(value_set));
        generate_with_base(&context, &base, &derived, &Options::default(), terminology).unwrap()
    };
    assert!(errors(&derive("some", Some(&ListedCodes))).is_empty());
    assert_eq!(
        errors(&derive("other", Some(&ListedCodes))),
        ["Binding http://x/other is not a subset of binding http://x/all because The codes 'c' are not in the base valueset"]
    );
    assert!(errors(&derive("on-server", Some(&ListedCodes)))[0].ends_with("The codes 'c' are not in the base valueset"));
    // Profiles can contain their value sets.
    let mut derived = profile("q", "http://x/p", &bind("some").replace("http://x/some", "#own"));
    let own = json::parse(r#"{"resourceType":"ValueSet","id":"own","codes":["c"]}"#).unwrap();
    tree::set(&mut derived.source, "contained", tree::array(vec![own]));
    let done = generate_with_base(&context, &base, &derived, &Options::default(), Some(&ListedCodes)).unwrap();
    assert!(errors(&done)[0].starts_with("Binding #own is not a subset"));
    // Without terminology the change is only noted.
    let unchecked = derive("other", None);
    assert!(errors(&unchecked).is_empty());
    let noted = &unchecked.generated.as_ref().unwrap().unchecked;
    assert_eq!((noted[0].base.as_str(), noted[0].derived.as_str()), ("http://x/all", "http://x/other"));
}

#[test]
fn a_discriminator_without_a_path_is_shown_as_java_does() {
    let slicing = r#"{"discriminator":[{"type":"type"},{"type":"value","path":"url"}],"rules":"open"}"#;
    assert_eq!(element::summarize_slicing(&json::parse(slicing).unwrap()).unwrap(), "type:null, value:url (/open)");
    let error = |slicing: &str| element::summarize_slicing(&json::parse(slicing).unwrap()).unwrap_err();
    assert!(error(r#"{"discriminator":[{"path":"url"}],"rules":"open"}"#).ends_with("DiscriminatorComponent.getType()\" is null"));
    assert!(error(r#"{"_rules":{"id":"x"}}"#).ends_with("ElementDefinitionSlicingComponent.getRules()\" is null"));
}
