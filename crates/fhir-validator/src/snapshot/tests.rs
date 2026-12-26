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
    StructureDefinition::read(json::parse(&profile_text(name, base, elements)).unwrap(), None)
}

fn profile_text(name: &str, base: &str, elements: &str) -> String {
    let base = if base.contains('/') { base.to_string() } else { crate::definitions::type_url(base) };
    format!(
        r#"{{"resourceType":"StructureDefinition","id":"{name}","url":"http://x/{name}","name":"{name}",
            "kind":"resource","abstract":false,"type":"Person","baseDefinition":"{base}",
            "derivation":"constraint","differential":{{"element":[{elements}]}}}}"#
    )
}

fn make(context: &Context, elements: &str) -> Result<StructureDefinition, String> {
    let options = Options { new_slicing: true, ..Options::default() };
    generate(context, &profile("p", "Person", elements), &options, None).map_err(String::from)
}

fn ids(sd: &StructureDefinition) -> Vec<&str> {
    sd.elements_or_none().iter().map(|e| e.id.as_str()).collect()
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
    let index = sd.elements_or_none().iter().position(|e| e.id == "Person.name").unwrap();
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
    let names: Vec<_> = sd.elements_or_none().iter().filter(|e| e.path == "Person.name").map(|e| e.has_slice_name()).collect();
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
    assert!(c.lacks_snapshot());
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
    assert!(b.lacks_snapshot());
    assert_eq!(b.source.list("extension").len(), 1);
}

#[test]
fn structures_can_be_based_on_each_other() {
    let mut context = context();
    context.add_structure(profile("a", "http://x/b", r#"{"path":"Person.name","min":1}"#));
    context.add_structure(profile("b", "http://x/a", r#"{"path":"Person.name","min":1}"#));
    let a = context.fetch_structure("http://x/a", None).unwrap();
    assert!(a.lacks_snapshot() && a.generated.as_ref().unwrap().error.is_some());
}

#[test]
fn a_structure_can_be_based_on_itself() {
    let mut context = context();
    context.add_structure(profile("a", "http://x/a", r#"{"path":"Person.name","min":1}"#));
    // Another one with the same URL, as when a file is validated that was loaded before.
    let own = profile("a", "http://x/a", r#"{"path":"Person.name","min":1}"#);
    assert!(generate(&context, &own, &Options::default(), None).is_err());
}

/// A definition of `kind` with something at this path that uses another one.
fn using(name: &str, kind: &str, base: &str, path: &str, uses: &str) -> StructureDefinition {
    StructureDefinition::read(json::parse(&using_text(name, kind, base, path, uses)).unwrap(), None)
}

fn using_text(name: &str, kind: &str, base: &str, path: &str, uses: &str) -> String {
    let text = match (path, kind) {
        ("", _) => format!(r#"{{"path":"{kind}{uses}"}}"#),
        ("value[x]", _) => format!(r#"{{"path":"{kind}.value[x]","type":[{{"code":"Name","profile":["http://x/{uses}"]}}]}}"#),
        _ => format!(
            r#"{{"path":"{kind}.extension","slicing":{{"discriminator":[{{"type":"value","path":"url"}}],"rules":"open"}}}},
               {{"path":"{kind}.extension","sliceName":"x","type":[{{"code":"Extension","profile":["http://x/{uses}"]}}]}}"#
        ),
    };
    let text = profile_text(name, base, &text).replace(r#""type":"Person""#, &format!(r#""type":"{kind}""#));
    text.replace(r#""kind":"resource""#, r#""kind":"complex-type""#)
}

/// Three that need each other: `a` has an extension `c` whose value is a `d`, which is based on `a`. And a chain that leads there.
fn circle() -> Context {
    let mut context = context();
    let of = using;
    context.add_structure(of("a", "Name", "Name", "extension", "c"));
    context.add_structure(of("c", "Extension", "Extension", "value[x]", "d"));
    context.add_structure(of("d", "Name", "http://x/a", "", ""));
    for i in 0..40 {
        let next = if i == 39 { "e".to_string() } else { format!("chain{}", i + 1) };
        context.add_structure(of(&format!("chain{i}"), "Extension", "Extension", "extension", &next));
    }
    context.add_structure(of("e", "Extension", "Extension", "value[x]", "a"));
    context
}

#[test]
fn a_circle_can_be_made_from_one_side() {
    let context = circle();
    let is_made = |name: &str| context.fetch_structure(&format!("http://x/{name}"), None).unwrap().has_snapshot();
    // Java makes `a` once `c` is there, and not before.
    assert_eq!(["a", "a", "c", "d", "a"].map(is_made), [false, false, true, true, true]);
}

#[test]
fn who_goes_through_all_makes_a_circle() {
    let context = circle();
    context.note_all_made();
    assert!(context.fetch_structure("http://x/a", None).unwrap().has_snapshot());
}

#[test]
fn what_was_made_on_the_way_to_one_that_fails_is_there() {
    let mut context = context();
    context.add_structure(using("c", "Extension", "Extension", "", r#""},{"path":"Extension.value[x]","type":[{"code":"Name","profile":["http://x/d"]}],"short":""#));
    // This one has a fault, and `a` has none.
    context.add_structure(using("d", "Name", "http://x/a", "", "%20"));
    context.add_structure(using("a", "Name", "Name", "extension", "c"));
    context.note_all_made();
    let own = using("own", "Extension", "http://x/c", "", "");
    let Err(Error::Exception(error)) = generate(&context, &own, &Options::default(), None) else { panic!("it has a base") };
    assert!(error.starts_with("Invalid path 'Name%20' in input differential in http://x/d"), "{error}");
    assert!(context.fetch_structure("http://x/a", None).unwrap().has_snapshot());
}

#[test]
fn one_that_fails_leaves_the_other_one_of_the_circle() {
    let mut context = context();
    // The type of the slice has no code, which only shows once the profile is there.
    let a = using_text("a", "Name", "Name", "extension", "c").replace(r#"{"code":"Extension","#, r#"{"code":"","#);
    context.add_structure(StructureDefinition::read(json::parse(&a).unwrap(), None));
    context.add_structure(using("c", "Extension", "Extension", "", r#""},{"path":"Extension.value[x]","type":[{"code":"Name","profile":["http://x/a"]}],"short":""#));
    context.note_all_made();
    let is_made = |name: &str| context.fetch_structure(&format!("http://x/{name}"), None).unwrap().has_snapshot();
    assert_eq!(["c", "a", "c"].map(is_made), [true, false, true]);
}

#[test]
fn a_chain_to_a_circle_is_not_made_again_for_each_link() {
    let context = circle();
    let first = context.fetch_structure("http://x/chain0", None).unwrap();
    assert!(!first.has_snapshot());
}

/// Profiles on a type that has itself as content. Some go into the profile of that content, which may be theirs again.
fn linked(random: &mut impl FnMut(usize) -> usize) -> (Context, usize) {
    let mut context = context();
    let elements = "Link 0 *\nLink.extension 0 * Extension\nLink.a 0 1 string\nLink.next 0 1 Link\nLink.other 0 1 Link\nLink.z 0 1 string";
    context.add_structure(StructureDefinition::read(json::parse(&type_json("Link", "complex-type", "Element", elements)).unwrap(), None));
    let count = 2 + random(4);
    for i in 0..count {
        let mut stated = vec![format!(r#"{{"id":"Link.a","path":"Link.a","min":1,"short":"a of {i}"}}"#)];
        for part in ["next", "other"] {
            if random(3) == 0 {
                continue;
            }
            let path = format!("Link.{part}");
            stated.push(format!(r#"{{"id":"{path}","path":"{path}","type":[{{"code":"Link","profile":["http://x/{}"]}}]}}"#, random(count)));
            for inner in ["a", "next", "z"] {
                if random(2) == 0 {
                    stated.push(format!(r#"{{"id":"{path}.{inner}","path":"{path}.{inner}","short":"{inner} in {part} of {i}"}}"#));
                }
            }
        }
        let base = if i > 0 && random(5) == 0 { format!("http://x/{}", random(i)) } else { "Link".to_string() };
        let text = profile_text(&i.to_string(), &base, &stated.join(",")).replace(r#""type":"Person""#, r#""type":"Link""#);
        let text = text.replace(r#""kind":"resource""#, r#""kind":"complex-type""#);
        context.add_structure(StructureDefinition::read(json::parse(&text).unwrap(), None));
    }
    context.note_all_made();
    (context, count)
}

/// What is there for one in a circle does not depend on who has asked for which one before, or asks at the same time.
#[test]
fn who_comes_first_does_not_decide_for_the_others() {
    let mut state = 1u64;
    let mut random = |n: usize| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize % n
    };
    let made = |context: &Context, i: usize| {
        let sd = context.fetch_structure(&format!("http://x/{i}"), None).unwrap();
        let elements: Vec<_> = sd.elements_or_none().iter().map(|e| format!("{:?}", e.source)).collect();
        (elements, sd.generated.as_ref().and_then(|g| g.error.clone()))
    };
    let (mut failed, mut in_circles) = (0, 0);
    for _ in 0..300 {
        let (context, count) = linked(&mut random);
        let alone: Vec<_> = (0..count).map(|i| made(&context.renewed(), i)).collect();
        failed += alone.iter().filter(|a| a.0.is_empty()).count();
        in_circles += usize::from(alone.iter().any(|a| a.1.is_some()));
        for _ in 0..4 {
            let shared = context.renewed();
            for _ in 0..2 * count {
                let i = random(count);
                assert!(made(&shared, i) == alone[i], "{i} of {count}: {:?} and {:?}", made(&shared, i).1, alone[i].1);
            }
        }
        let shared = context.renewed();
        std::thread::scope(|scope| {
            for t in 0..3 {
                let (shared, alone, made) = (&shared, &alone, &made);
                scope.spawn(move || (0..count).for_each(|i| assert!(made(shared, (i + t) % count) == alone[(i + t) % count])));
            }
        });
    }
    assert!(failed > 0 && in_circles > 0, "{failed} {in_circles}");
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
    let mut a = profile("a", "Person", r#"{"path":"Person.name","min":1}"#);
    crate::tree::add_extension(&mut a.source, crate::tree::make_extension(impose, ("valueCanonical", crate::tree::string("http://x/a"))));
    context.add_structure(a);
    let stated = r#"{"path":"Thing.owner","type":[{"code":"Reference","targetProfile":["http://x/a"]}]}"#;
    let text = profile_text("b", "Thing", stated).replace(r#""type":"Person""#, r#""type":"Thing""#);
    context.add_structure(read(&text));
    let b = context.fetch_structure("http://x/b", None).unwrap();
    let made = b.generated.as_ref().unwrap();
    assert_eq!(b.elements_or_none().len(), 2, "{:?}", made.error);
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
    assert_eq!(error(r#","valueCanonical":"""#, person), "Unable to find additional base ''");
    assert!(error("", person).contains("DataType.primitiveValue()"));
    assert!(error(other, r#"{"id":"a"},{"path":"Person.name"}"#).contains("String.contains(java.lang.CharSequence)"));
    assert!(error(other, r#"{"path":"Person"},{"id":"a"}"#).contains("String.split(String)"));
    // Java adds elements for this one without an end.
    assert!(error(other, r#"{"path":"Dog"},{"path":"Person.name.use"}"#).starts_with("Invalid path 'Dog'"));
    assert!(!error(other, r#"{"path":"Person"},{"path":"Person.name.use"}"#).starts_with("Invalid path"));
}

/// Expands value sets that list their codes.
struct ListedCodes;

impl Terminology for ListedCodes {
    fn find(&self, url: &str) -> Result<Option<Resource>, String> {
        let node = json::parse(r#"{"resourceType":"ValueSet","codes":["c"]}"#).unwrap();
        Ok((url == "http://x/on-server").then(|| Resource { node: Arc::new(node), package: None }))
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

#[test]
fn types_have_to_say_once_what_they_stand_for() {
    let context = context();
    let made = |t: &str| make(&context, &format!(r#"{{"path":"Person.name","type":[{t}]}}"#));
    let fhir_type = r#"{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type","valueUrl":"Name"}"#;
    let once = json::parse(&format!(r#"{{"extension":[{fhir_type}],"code":"Name"}}"#)).unwrap();
    assert_eq!(crate::definitions::unclear_code(&once), None);
    let twice = made(&format!(r#"{{"extension":[{fhir_type},{fhir_type}],"code":"Name"}}"#));
    assert!(twice.unwrap_err().starts_with("Multiple matching extensions found for extension 'http://hl7.org/fhir/"));
    // The extension counts as soon as it is there, and then the code does not.
    let stated = |value: &str| made(&format!(r#"{{"extension":[{{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type"{value}}}],"code":"Name"}}"#));
    assert!(stated("").unwrap_err().contains("\"org.hl7.fhir.model.core.Extension.getValue()\" is null"));
    assert!(stated(r#","_valueUrl":{"id":"x"}"#).unwrap_err().contains("invalid constrained type Name from "));
    let xml = r#"{"extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-xml-type","valueString":"xsd:odd"}]}"#;
    let unknown = crate::definitions::unclear_code(&json::parse(&format!(r#"{{"code":"Name","_code":{xml}}}"#)).unwrap());
    assert_eq!(unknown, Some(("Unknown xml type 'xsd:odd'".to_string(), true)));
}

#[test]
fn a_base_can_have_an_element_without_a_path() {
    let mut context = context();
    let text = r#"{"resourceType":"StructureDefinition","url":"http://x/base","name":"base","kind":"resource","abstract":false,
        "type":"Person","baseDefinition":"http://hl7.org/fhir/StructureDefinition/Person","derivation":"constraint",
        "snapshot":{"element":[{"id":"Person","path":"Person"},{"id":"Person.id"}]}}"#;
    context.add_structure(StructureDefinition::read(json::parse(text).unwrap(), None));
    let derived = StructureDefinition::read(json::parse(&profile_text("d", "http://x/base", r#"{"path":"Person"}"#)).unwrap(), None);
    let error = generate(&context, &derived, &Options::default(), None).map_err(String::from).unwrap_err();
    assert_eq!(error, r#"Cannot invoke "String.split(String)" because "path" is null"#);
}

#[test]
fn an_id_can_have_nothing_but_an_id_of_its_own() {
    let context = context();
    let unmatched = make(&context, r#"{"_id":{"id":"a"},"path":"Person.nope"}"#).unwrap();
    let texts = errors(&unmatched);
    assert!(texts.iter().any(|t| t.starts_with("No match found for null in the generated snapshot")), "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("(id: null)")), "{texts:?}");
    let slice = r#"{"id":"Person.extension","path":"Person.extension","slicing":{"discriminator":[{"type":"value","path":"url"}],"rules":"open"}},
        {"_id":{"id":"a"},"path":"Person.extension","sliceName":"s"}"#;
    assert!(make(&context, slice).unwrap_err().contains("ElementDefinition.getId()\" is null"));
}

#[test]
fn a_type_can_be_empty() {
    let error = |own: &str| {
        let text = profile_text("p", "Person", r#"{"path":"Person"}"#).replace(r#""type":"Person""#, own);
        let sd = StructureDefinition::read(json::parse(&text).unwrap(), None);
        String::from(generate(&context(), &sd, &Options::default(), None).err().unwrap())
    };
    assert_eq!(error(r#""type":"""#), "Derived profile http://x/p has no type");
    assert!(error(r#""type":"","_type":{"id":"a"}"#).ends_with("vs http://x/p = )"));
    assert!(error(r#""_type":{"id":"a"}"#).ends_with("vs http://x/p = null)"));
}

#[test]
fn a_base_can_come_with_a_snapshot_that_lacks_values() {
    let result = |parts: &str, stated: &str| {
        let mut context = context();
        let text = format!(r#"{{"resourceType":"StructureDefinition","url":"http://x/base","name":"base","kind":"resource","abstract":false,
            "type":"Person","baseDefinition":"http://hl7.org/fhir/StructureDefinition/Person","derivation":"constraint",
            "snapshot":{{"element":[{{"id":"Person","path":"Person"}},{parts}]}}}}"#);
        context.add_structure(StructureDefinition::read(json::parse(&text).unwrap(), None));
        let derived = StructureDefinition::read(json::parse(&profile_text("d", "http://x/base", stated)).unwrap(), None);
        generate(&context, &derived, &Options::default(), None).map_err(String::from)
    };
    let name = r#"{"path":"Person.name","max":"*","type":[{"code":"Name"}]}"#;
    // A list of types in which nothing is has no types, but one with only an id has one.
    let types = |t: &str| result(&format!(r#"{{"id":"Person.name","path":"Person.name","max":"*","type":[{t}]}}"#), name);
    assert!(errors(&types("{}").unwrap()).is_empty());
    assert!(types(r#"{"_code":{"id":"a"}}"#).unwrap_err().ends_with("because \"tt\" is null"));
    let no_max = result(r#"{"id":"Person.name","path":"Person.name","type":[{"code":"Name"}]}"#, name).unwrap();
    assert_eq!(errors(&no_max), ["Element Person.name: derived max (*) cannot be greater than the base max (null)"]);
    // Java asks whether the base goes into an element if the differential does.
    let part = r#"{"id":"Person.part","path":"Person.part","min":0,"max":"*","type":[{"code":"BackboneElement"}]}"#;
    let error = result(&format!(r#"{part},{{"id":"Person.part.code"}}"#), r#"{"path":"Person"},{"path":"Person.part","max":"1"},{"path":"Person.part.code","max":"1"}"#).unwrap_err();
    assert_eq!(error, r#"Cannot invoke "String.startsWith(String)" because "path" is null"#);
}

#[test]
fn only_a_logical_model_has_a_type_with_an_address() {
    let made = |kind: &str| {
        let text = profile_text("p", "Person", r#"{"path":"m"},{"path":"m.a","max":"1","type":[{"code":"string"}]}"#)
            .replace(r#""kind":"resource","#, kind).replace(r#""type":"Person""#, r#""type":"http://x/m""#).replace("constraint", "specialization");
        generate(&context(), &StructureDefinition::read(json::parse(&text).unwrap(), None), &Options::default(), None).map_err(String::from)
    };
    assert!(made(r#""kind":"logical","#).is_ok());
    assert_eq!(made("").unwrap_err(), "Unable to find parent path m for element m.a (internal code error)");
}

#[test]
fn elements_below_one_are_those_whose_path_goes_on_from_it() {
    use super::element::{is_child, Element};
    let paths = ["A", "A.b", "A.b.c", "A.b.c.d", "A.bc.d", "A.b.e", "A.x.y", "A.x", "A.x.y", "A.x", "A.xy", "A.xy.z", "", "A"];
    let element = |p: &&str| Element::new(crate::json::parse(&format!("{{\"path\": \"{p}\"}}")).unwrap());
    let elements: Vec<_> = paths.iter().map(element).collect();
    let outline = super::engine::Outline::of(&elements);
    for (i, path) in paths.iter().enumerate() {
        let wanted: Vec<usize> = (i + 1..paths.len()).take_while(|n| is_child(paths[*n], path)).collect();
        assert_eq!(outline.below(i).collect::<Vec<_>>(), wanted, "{i} {path}");
    }
}
