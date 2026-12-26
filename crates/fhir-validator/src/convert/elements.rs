//! StructureDefinition and ElementDefinition.

use super::steps::each_ok;
use super::{each, promote, promote_choice, set_primitive, take_extensions, Release};
use crate::enumerations::is_known_code;
use crate::json::{Kind, Node};
use crate::tree::{self, Choice, Primitive};

const EXT_XPATH: &str =
    "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.constraint.xpath";
const EXT_SOURCE_TYPE: &str =
    "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type";
const EXT_MODIFIER_REASON: &str =
    "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.isModifierReason";
/// Java's text, with its spelling.
const NO_MODIFIER_REASON: &str = "No Modifier Reason provideed in previous versions of FHIR";

pub fn structure_definition(node: &mut Node, release: Release) -> Result<(), String> {
    for view in ["snapshot", "differential"] {
        // Java only converts what has content, so that a list of empty elements is no list.
        if node.get(view).is_some_and(tree::is_empty) {
            tree::remove(node, view);
        }
    }
    if release < Release::R4 {
        old_structure(node, release)?;
    }
    for view in ["snapshot", "differential"] {
        let Some(view) = tree::get_mut(node, view) else { continue };
        if view.get("element").is_none() {
            continue;
        }
        let elements = tree::list_mut(view, "element");
        if release < Release::R4 {
            old_elements(elements, release)?;
        }
        for element in elements {
            element_definition(element, release)?;
        }
    }
    if release < Release::R4 {
        finish_old_structure(node, release)?;
        tree::remove(node, "_baseDefinition");
    }
    Ok(())
}

/// `BaseWorkerContext.fixOldSD`: corrections of all structures, whatever they are written for, in a context for the May 2016 version.
// JAVA-BUG(snapshots-taken-away-in-2016): extensions of later packages lose their snapshots, too, and some cannot be made again. Right would
// be to correct only those of 1.4 itself.
pub fn fix_2016_structure(node: &mut Node) {
    let url = node.str_at("url").unwrap_or_default();
    if node.str_at("derivation") == Some("constraint")
        && node.str_at("type") == Some("Extension")
        && url.starts_with("http://hl7.org/fhir/StructureDefinition/")
    {
        tree::remove(node, "snapshot");
    }
    let Some(differential) = tree::get_mut(node, "differential") else { return };
    each(differential, "element", |e| {
        let path = e.str_at("path").unwrap_or_default();
        if path == "Extension.url" || path.ends_with(".extension.url") {
            tree::set(e, "min", tree::number(1));
            if let Some(base) = tree::get_mut(e, "base") {
                tree::set(base, "min", tree::number(1));
            }
        }
        if e.str_at("sliceName") == Some("extension") {
            tree::remove_element(e, "sliceName");
        }
    });
}

/// Changes from the R4, R4B or R5 shape to that of R6. R4 and R4B hold features of later versions
/// in extensions.
fn element_definition(node: &mut Node, release: Release) -> Result<(), String> {
    if matches!(release, Release::R4B | Release::R5) {
        tree::remove(node, "modifierExtension");
    }
    let r5 = |name: &str| {
        format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.{name}")
    };
    // Java does not restore this in what is older than R4.
    let is_r4 = matches!(release, Release::R4 | Release::R4B);
    if let Some(slicing) = tree::get_mut(node, "slicing").filter(|_| is_r4) {
        each_ok(slicing, "discriminator", |d| restore_discriminator_type(d, release))?;
    }
    if release == Release::R4 {
        for name in ["defaultValue", "fixed", "pattern", "minValue", "maxValue"] {
            let has_size = name.ends_with("Value") && name != "defaultValue";
            let of_type = |e: &Node| tree::choice(e, "value").map(|v| v.type_name.to_string());
            let wrong = |t: &String| !SIZED.contains(&t.as_str());
            let url = r5(name);
            let found = node.list("extension").iter().filter(|e| has_size && e.str_at("url") == Some(&url));
            if let Some(t) = found.filter_map(of_type).find(wrong) {
                return Err(format!("Not the right type for ElementDefinition.{name}[x]: {t}"));
            }
            promote_choice(node, &url, name);
        }
        // An empty code is no code after the conversion.
        each(node, "type", |t| {
            if t.str_at("code") == Some("") {
                tree::remove(t, "code");
            }
        });
    }
    if is_r4 {
        node.list("constraint").iter().try_for_each(|c| check_restored(c, &r5("constraint.suppress"), "BooleanType", release))?;
    }
    each(node, "constraint", |c| {
        if is_r4 {
            promote(c, &r5("constraint.suppress"), "suppress", false);
        }
        let (xpath, extra) = (tree::remove(c, "xpath"), tree::remove(c, "_xpath"));
        // R5 has no such element, so Java does not read it.
        if release != Release::R5 && (xpath.is_some() || extra.is_some()) {
            let mut ext = tree::with(&[("url", tree::string(EXT_XPATH))]);
            xpath.into_iter().for_each(|x| tree::set(&mut ext, "valueString", x));
            extra.filter(|_| release == Release::R4).into_iter().for_each(|x| tree::set(&mut ext, "_valueString", x));
            tree::add_extension(c, ext);
        }
    });
    if let Some(binding) = tree::get_mut(node, "binding") {
        // From STU3, and not read by Java.
        tree::remove(binding, "valueSetReference");
    }
    if let Some(binding) = tree::get_mut(node, "binding") {
        if release == Release::R5 {
            let key = "http://hl7.org/fhir/6.0/StructureDefinition/extension-ElementDefinition.binding.additional.key";
            each(binding, "additional", |a| promote(a, key, "key", false));
        } else if release >= Release::R3 {
            let tools = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
            let mut found = take_extensions(binding, &r5("binding.additional"));
            if release >= Release::R4 {
                found.extend(take_extensions(binding, tools));
            }
            for ext in found {
                tree::list_mut(binding, "additional").push(additional_binding(ext, release)?);
            }
        }
    }
    if node.get("extension").is_some() && release != Release::R5 {
        check_restored(node, &r5("mustHaveValue"), "BooleanType", release)?;
        check_restored(node, &r5("valueAlternatives"), if release < Release::R4 { "UriType" } else { "CanonicalType" }, release)?;
        promote(node, &r5("mustHaveValue"), "mustHaveValue", false);
        promote(node, &r5("valueAlternatives"), "valueAlternatives", true);
    }
    Ok(())
}

/// The type of a discriminator that R4 lacks is in an extension of the primitive, and wins over its value.
fn restore_discriminator_type(discriminator: &mut Node, release: Release) -> Result<(), String> {
    let url = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.slicing.discriminator.type".to_string();
    let found = tree::get_mut(discriminator, "_type").map(|extra| take_extensions(extra, &url)).unwrap_or_default();
    let value = match found.as_slice() {
        [] => return Ok(()),
        [one] => tree::choice(one, "value"),
        _ if release == Release::R4 => return Err(format!("Multiple matching extensions found for {url}")),
        _ => return Err(format!("Multiple matching extensions found for extension '{url}'")),
    };
    if value.is_some_and(|v| !v.is_primitive()) {
        let named = if release == Release::R4 { url } else { format!("'{url}'") };
        return Err(format!("Extension {named} could not be converted to a string"));
    }
    match value.and_then(|v| v.text()).filter(|t| !t.is_empty()) {
        Some(code) if !is_known_code("ElementDefinition.slicing.discriminator.type", code) => return Err(format!("Unknown DiscriminatorType code '{code}'")),
        Some(code) => tree::set_text(discriminator, "type", code),
        None => drop(tree::remove(discriminator, "type")),
    }
    Ok(())
}

/// The extensions in that for an additional binding which have a text.
pub const ADDITIONAL_PARTS: [&str; 6] = ["key", "purpose", "valueSet", "documentation", "shortDoco", "any"];

fn additional_binding(mut ext: Node, release: Release) -> Result<Node, String> {
    tree::remove(&mut ext, "url");
    check_additional_binding(&ext, release)?;
    each(&mut ext, "extension", |part| {
        if let Kind::Object(o) = &mut part.kind {
            o.props.retain(|p| !matches!(p.value.kind, Kind::Null));
        }
    });
    for name in ADDITIONAL_PARTS {
        // Not converted from R4B: it stays an extension.
        if name != "key" || release == Release::R4 {
            promote(&mut ext, name, name, false);
        }
    }
    promote(&mut ext, "usage", "usage", true);
    Ok(ext)
}

/// The types of values that can be compared.
const SIZED: [&str; 10] =
    ["date", "dateTime", "instant", "time", "decimal", "integer", "integer64", "positiveInt", "unsignedInt", "Quantity"];

/// The value of an extension as the parser for the release reads it: `None` if there is none, and `Some(None)` for one without content.
fn value_in(ext: &Node, release: Release) -> Option<Option<Choice<'_>>> {
    // STU3 does not have these types.
    let is_known = |name: &str| release != Release::R3 || !matches!(name, "valueCanonical" | "valueUrl" | "valueUuid" | "valueInteger64");
    let stated = ext.as_object()?.props.iter().find(|p| p.name.trim_start_matches('_').starts_with("value"))?;
    is_known(stated.name.trim_start_matches('_')).then(|| tree::choice(ext, "value"))
}

/// What Java says when it restores an element from an extension of which there are several, or whose value has another type.
fn check_restored(node: &Node, url: &str, class: &str, release: Release) -> Result<(), String> {
    let found: Vec<&Node> = node.list("extension").iter().filter(|e| e.str_at("url") == Some(url)).collect();
    let is_single = class == "BooleanType";
    if found.len() > 1 && is_single {
        return Err(format!("Url {url} must have only one match"));
    }
    for ext in found {
        let is_primitive = value_in(ext, release).flatten().is_none_or(|v| v.is_primitive());
        // Of this Java first asks for a primitive.
        let class = if is_single && release >= Release::R3 && !is_primitive { "org.hl7.fhir.instance.model.api.IPrimitiveType" } else { class };
        check_class(ext, class, release)?;
    }
    Ok(())
}

/// Java's name for the models of a release.
fn package(release: Release) -> &'static str {
    match release {
        Release::R2 => "dstu2",
        Release::R2B => "dstu2016may",
        Release::R3 => "dstu3",
        Release::R4 => "r4",
        Release::R4B => "r4b",
        Release::R5 => "r5",
        Release::R6 => "core",
    }
}

fn null_error(call: &str, what: &str, release: Release) -> String {
    format!("Cannot invoke \"org.hl7.fhir.{}.model.{call}\" because {what} is null", package(release))
}

/// Whether the value of an extension is what Java casts it to.
fn check_class(ext: &Node, class: &str, release: Release) -> Result<(), String> {
    let v = match value_in(ext, release) {
        Some(Some(v)) => v,
        Some(None) => return Ok(()),
        None => return Err(null_error(&format!("{class}.hasValue()"), "\"src\"", release)),
    };
    let own = if v.is_primitive() { format!("{}Type", crate::fhirpath::text::capitalize(v.type_name)) } else { v.type_name.to_string() };
    let fits = own == class
        || class == "StringType" && matches!(v.type_name, "code" | "markdown")
        || class == "UriType" && matches!(v.type_name, "id" | "oid" | "uuid");
    if fits {
        return Ok(());
    }
    let full = |c: &str| if c.contains('.') { c.to_string() } else { format!("org.hl7.fhir.{}.model.{c}", package(release)) };
    Err(crate::message::cast_error(&full(&own), &full(class)))
}

/// The first thing in the extension for an additional binding that Java's conversion fails on.
fn check_additional_binding(ext: &Node, release: Release) -> Result<(), String> {
    let any = if release == Release::R4B { "DataType" } else { "Type" };
    let value_set = if release == Release::R3 { "UriType" } else { "CanonicalType" };
    let parts = [
        ("key", ""), ("purpose", ""), ("valueSet", value_set), ("documentation", "MarkdownType"), ("shortDoco", "StringType"),
        ("usage", "UsageContext"), ("any", "BooleanType"),
    ];
    // Only from R4 does Java look at the key.
    for (name, class) in parts.into_iter().filter(|(name, _)| *name != "key" || release == Release::R4) {
        let of_name: Vec<&Node> = ext.list("extension").iter().filter(|e| e.str_at("url") == Some(name)).collect();
        if of_name.len() > 1 && name != "usage" {
            return Err(format!("Url {name} must have only one match"));
        }
        for part in of_name {
            let value = value_in(part, release);
            if name == "usage" && value.is_none() {
                continue;
            }
            if !class.is_empty() {
                check_class(part, class, release)?;
                continue;
            }
            let Some(value) = value else {
                let source = format!("the return value of \"org.hl7.fhir.{}.model.Extension.getValue()\"", package(release));
                return Err(null_error(&format!("{any}.primitiveValue()"), &source, release));
            };
            // JAVA-BUG(unknown-code-in-a-definition): a code that the conversion does not know ends all checks of
            // the definition with one error. Right would be an error for the code, and the other checks. The same
            // goes for all else that converters and typed parsers refuse (`validator/specials/typed.rs`).
            let unknown = |p: &&str| !p.is_empty() && !is_known_code("ElementDefinition.binding.additional.purpose", p);
            if let Some(p) = value.and_then(|v| v.text()).filter(|p| name == "purpose" && unknown(p)) {
                return Err(format!("Unknown AdditionalBindingPurposeVS code '{p}'"));
            }
        }
    }
    Ok(())
}

fn old_structure(node: &mut Node, release: Release) -> Result<(), String> {
    // Java takes the texts of these over, and nothing else.
    for name in ["type", "fhirVersion"] {
        if release == Release::R3 && node.str_at(name).is_none_or(str::is_empty) {
            tree::remove_element(node, name);
        }
    }
    // STU3 and earlier have one context type for a list of contexts.
    let kind = match node.str_at("contextType") {
        Some("resource" | "datatype") => Some("element"),
        Some("extension") => Some("extension"),
        _ => None,
    };
    let extra = node.get("_contextType").filter(|_| release == Release::R3);
    let contexts: Vec<Node> = tree::primitives(node, "context")
        .iter()
        .map(|c| {
            let expression = c.text().map(|t| if t == "*" { "Element" } else { t });
            let mut context = tree::object();
            if let Some(kind) = kind {
                tree::set_text(&mut context, "type", kind);
            }
            if let Some(extra) = extra {
                tree::set(&mut context, "_type", extra.clone());
            }
            if let Some(e) = expression {
                tree::set_text(&mut context, "expression", e);
            }
            context
        })
        .collect();
    tree::remove_element(node, "context");
    tree::remove_element(node, "contextType");
    if !contexts.is_empty() {
        tree::set(node, "context", tree::array(contexts));
    }
    if release == Release::R3 {
        return Ok(());
    }

    let name = match release {
        Release::R2 => node.str_at("id"),
        _ => node.str_at("name"),
    };
    let is_primitive = match release {
        Release::R2 => name.is_some_and(|n| PRIMITIVES.contains(&n)),
        _ => name.is_some_and(|n| n.starts_with(|c: char| c.to_lowercase().eq([c]))),
    };
    if node.str_at("kind") == Some("datatype") {
        if release == Release::R2B && name.is_none() {
            return Err("Cannot invoke \"String.substring(int, int)\" because \"name\" is null".to_string());
        }
        let kind = if is_primitive { "primitive-type" } else { "complex-type" };
        tree::set_text(node, "kind", kind);
    }
    if release == Release::R2B {
        let from = match node.str_at("derivation") {
            Some("constraint") => "baseType",
            _ => "id",
        };
        let type_name = node.str_at(from).map(str::to_string);
        tree::remove_element(node, "baseType");
        if let Some(t) = type_name {
            tree::set_text(node, "type", &t);
        }
        return Ok(());
    }

    let constrained = tree::has(node, "constrainedType").then(|| node.str_at("constrainedType").map(str::to_string));
    let first = |view: &str| node.get(view).and_then(|v| v.list("element").first().map(|e| e.str_at("path").map(str::to_string)));
    let type_name = match (constrained.clone(), first("snapshot"), first("differential")) {
        (Some(stated), ..) => stated,
        (None, Some(path), _) => path,
        (None, None, Some(Some(path))) => path.split('.').next().map(str::to_string),
        (None, None, Some(None)) => {
            let source = "org.hl7.fhir.dstu2.model.ElementDefinition.getPath()";
            return Err(format!("Cannot invoke \"String.contains(java.lang.CharSequence)\" because the return value of \"{source}\" is null"));
        }
        // Java looks at the first element all the same.
        (None, None, None) => return Err("Index 0 out of bounds for length 0".to_string()),
    };
    tree::remove_element(node, "constrainedType");
    type_name.into_iter().for_each(|t| tree::set_text(node, "type", &t));
    tree::rename(node, "base", "baseDefinition");
    let derivation = if constrained.is_some() { "constraint" } else { "specialization" };
    tree::set_text(node, "derivation", derivation);
    Ok(())
}

fn no_path() -> String {
    let source = "org.hl7.fhir.r5.model.ElementDefinition.getPath()";
    format!("Cannot invoke \"String.contains(java.lang.CharSequence)\" because the return value of \"{source}\" is null")
}

const PRIMITIVES: [&str; 21] = [
    "boolean", "integer", "integer64", "decimal", "base64Binary", "instant", "string", "uri",
    "date", "dateTime", "time", "code", "oid", "uuid", "id", "unsignedInt", "positiveInt",
    "markdown", "xhtml", "url", "canonical",
];

fn finish_old_structure(node: &mut Node, release: Release) -> Result<(), String> {
    if release != Release::R3 {
        for name in ["snapshot", "differential"] {
            // Java looks whether the first one is that of a type.
            let is_read = release == Release::R2B && name == "differential";
            let Some(view) = tree::get_mut(node, name).filter(|v| !tree::is_empty(v)) else { continue };
            if view.get("element").is_none() {
                if is_read {
                    return Err(no_path());
                }
                continue;
            }
            if let Some(first) = tree::list_mut(view, "element").first_mut() {
                if is_read && first.str_at("path").is_none() {
                    return Err(no_path());
                }
                let is_root = !first.str_at("path").unwrap_or_default().contains('.');
                if is_root || name == "snapshot" || release == Release::R2 {
                    tree::remove(first, "type");
                }
            }
        }
    }
    if release == Release::R2 && node.str_at("kind") == Some("primitive-type") {
        let (id, type_name) = (node.str_at("id"), node.str_at("type"));
        if let (Some(id), Some(t)) = (id, type_name) {
            if id != t {
                let (id, base) = (id.to_string(), crate::definitions::type_url(t));
                tree::set_text(node, "derivation", "specialization");
                tree::set_text(node, "baseDefinition", &base);
                tree::set_text(node, "type", &id);
            }
        }
    }
    if node.str_at("derivation") == Some("specialization") {
        let Some(view) = tree::get_mut(node, "snapshot").filter(|v| v.get("element").is_some()) else { return Ok(()) };
        for e in tree::list_mut(view, "element") {
            if matches!(e.kind, Kind::Null) {
                *e = tree::object();
            }
            if e.get("base").is_none() {
                let mut base = tree::object();
                for name in ["path", "min", "max"] {
                    e.get(name).cloned().into_iter().for_each(|v| tree::set(&mut base, name, v));
                }
                // Java's model has this number for none.
                if base.get("min").is_none() {
                    if release == Release::R3 && tree::has(e, "min") {
                        let source = "org.hl7.fhir.r5.model.UnsignedIntType.getValue()";
                        return Err(format!("Cannot invoke \"java.lang.Integer.intValue()\" because the return value of \"{source}\" is null"));
                    }
                    tree::set(&mut base, "min", tree::number(0));
                }
                tree::set(e, "base", base);
            }
        }
    }
    Ok(())
}

/// Brings the elements of a structure from before R4 to the R4 shape. Some changes depend on the
/// elements around each one.
fn old_elements(elements: &mut [Node], release: Release) -> Result<(), String> {
    let slicings: Vec<Option<Node>> = match release {
        Release::R3 => Vec::new(),
        _ => (0..elements.len()).map(|i| old_slicing(elements, i, release)).collect(),
    };
    let mut slice_paths: Vec<String> = Vec::new();
    for (i, element) in elements.iter_mut().enumerate() {
        if release == Release::R3 {
            // What is lost of these are the extensions.
            ["_condition", "_alias"].iter().for_each(|n| drop(tree::remove(element, n)));
            forget_ids(element);
            if element.get("isModifier").is_none() && tree::has(element, "isModifier") {
                let value = "org.hl7.fhir.r5.model.BooleanType.getValue()";
                return Err(format!("Cannot invoke \"java.lang.Boolean.booleanValue()\" because the return value of \"{value}\" is null"));
            }
        } else {
            if let Some(slicing) = &slicings[i] {
                tree::set(element, "slicing", slicing.clone());
                slice_paths.extend(element.str_at("path").map(str::to_string));
            }
            rename_old_fields(element, release, &slice_paths);
        }
        old_types(element, release)?;
        if element.get("isModifier").and_then(Node::as_bool) == Some(true) {
            let stated = tree::extension_text(element, EXT_MODIFIER_REASON).map(str::to_string);
            let reason = stated.unwrap_or_else(|| NO_MODIFIER_REASON.to_string());
            tree::set_text(element, "isModifierReason", &reason);
        }
        if let Some(binding) = tree::get_mut(element, "binding") {
            old_binding(binding, release);
        }
    }
    Ok(())
}

/// Of ids without a value the extensions are lost, and of the sources of constraints always.
fn forget_ids(element: &mut Node) {
    let forget = |node: &mut Node, name: &str| {
        if node.get(name).is_none() {
            tree::remove(node, &format!("_{name}"));
        }
    };
    ["defaultValueId", "fixedId", "patternId"].iter().for_each(|n| forget(element, n));
    for (list, id) in [("constraint", "key"), ("mapping", "identity")] {
        each(element, list, |entry| {
            forget(entry, id);
            tree::remove(entry, "_source");
        });
        if element.get(list).is_some() {
            tree::list_mut(element, list).retain(|e| !tree::is_empty(e));
        }
        if element.list(list).is_empty() {
            tree::remove(element, list);
        }
    }
}

fn rename_old_fields(element: &mut Node, release: Release, slice_paths: &[String]) {
    tree::rename(element, "comments", "comment");
    if release == Release::R2B {
        tree::rename(element, "name", "sliceName");
    } else {
        // DSTU2 names both slices and elements that others refer to.
        if let Some(name) = tree::remove(element, "name") {
            let path = element.str_at("path").unwrap_or_default().to_string();
            tree::set(element, "id", name.clone());
            if slice_paths.contains(&path) {
                tree::set(element, "sliceName", name);
            }
        } else if element.get("id").is_none() {
            if let Some(path) = element.str_at("path").map(str::to_string) {
                tree::set_text(element, "id", &path);
            }
        }
        if let Some(name) = tree::remove(element, "nameReference") {
            let reference = format!("#{}", name.as_str().unwrap_or_default());
            tree::set_text(element, "contentReference", &reference);
        }
    }
    if release == Release::R2B && element.get("contentReference").is_some() {
        // Nothing past the reference is converted.
        for name in ["type", "constraint", "condition", "mapping", "binding", "maxLength"] {
            tree::remove(element, name);
        }
        for name in ["defaultValue", "fixed", "pattern", "example", "minValue", "maxValue"] {
            tree::remove_choice(element, name);
        }
        for name in ["meaningWhenMissing", "mustSupport", "isModifier", "isSummary"] {
            tree::remove_element(element, name);
        }
    }
    if let Some(example) = tree::choice(element, "example") {
        let property = format!("value{}", &example.property["example".len()..]);
        let mut item = tree::with(&[("label", tree::string("General"))]);
        let value =
            Primitive { value: example.value.cloned(), extra: example.extra.cloned() };
        set_primitive(&mut item, &property, value);
        tree::remove_choice(element, "example");
        tree::set(element, "example", tree::array(vec![item]));
    }
    each(element, "constraint", |c| match release {
        Release::R2 => {
            let url = "http://hl7.org/fhir/3.0/StructureDefinition/extension-ElementDefinition.constraint.expression";
            if let Some(e) = tree::extension_text(c, url).map(str::to_string) {
                tree::set_text(c, "expression", &e);
            }
        }
        _ => {
            if let Some(e) = c.str_at("expression").map(current_expression) {
                tree::set_text(c, "expression", &e);
            }
        }
    });
}

/// Expressions from 2016 predate changes to FHIRPath.
fn current_expression(old: &str) -> String {
    let mut e = old
        .replace("$context", "%context")
        .replace("$resource", "%resource")
        .replace("code+profile", "code&profile")
        .replace("path+'.'", "path&'.'")
        .replace("fullUrl+resource", "fullUrl&resource");
    if let Some(start) = e.strip_suffix(".distinct()") {
        e = format!("{start}.isDistinct()");
    }
    if let Some(start) = e.strip_suffix(".empty() or (type.count() = 1)") {
        e = format!("{start}.empty() or (type.count() <= 1)");
    }
    match e.as_str() {
        "duration >= 0" => "duration.exists() implies duration >= 0".into(),
        "period >= 0" => "period.exists() implies period >= 0".into(),
        "fullUrl.empty() xor resource" => "fullUrl.empty() xor resource.exists()".into(),
        _ => e,
    }
}

/// The path in a discriminator before a kind such as `@type`.
// JAVA-BUG(discriminator-without-a-slash): Java takes for granted that there is a / before the kind, and cuts a character off the path if
// there is none, as in some profiles of DSTU2's own. Right would be the whole path.
fn before_kind(path: &str) -> &str {
    let mut chars = path.chars();
    chars.next_back();
    chars.as_str()
}

/// Discriminators were strings, with the kind of discriminator implied.
fn old_slicing(elements: &[Node], at: usize, release: Release) -> Option<Node> {
    let mut slicing = elements[at].get("slicing")?.clone();
    let path = elements[at].str_at("path").unwrap_or_default();
    let discriminators: Vec<Node> = tree::texts(&slicing, "discriminator")
        .into_iter()
        .map(|d| {
            let is_exists = !d.contains('@') && slices_by_existence(elements, at, path, d, release);
            let kinds =
                [("@pattern", "pattern"), ("@profile", "profile"), ("@type", "type"), ("@exists", "exists")];
            let suffixed = kinds.iter().find_map(|(s, k)| d.strip_suffix(s).map(|p| (p, *k)));
            let (path, kind) = match suffixed {
                Some((p, kind)) => (before_kind(p), kind),
                None if is_exists => (d, "exists"),
                None => (d, "value"),
            };
            let path = if path.is_empty() && kind != "value" { "$this" } else { path };
            tree::with(&[("type", tree::string(kind)), ("path", tree::string(path))])
        })
        .collect();
    tree::remove_element(&mut slicing, "discriminator");
    if !discriminators.is_empty() {
        tree::set(&mut slicing, "discriminator", tree::array(discriminators));
    }
    Some(slicing)
}

/// Whether two slices differ in whether the discriminator element is present.
fn slices_by_existence(
    elements: &[Node],
    at: usize,
    path: &str,
    discriminator: &str,
    release: Release,
) -> bool {
    let mut target = format!("{path}.{discriminator}");
    let mut url = None;
    if release == Release::R2B {
        if let Some((before, after)) = target.clone().split_once(".extension(") {
            let quoted = after.split(')').next().unwrap_or_default();
            url = Some(quoted.trim_matches(['\'', '"']).to_string());
            target = format!("{before}.extension");
        }
    }
    let (mut slices, mut present, mut absent) = (0, false, false);
    for e in &elements[at + 1..] {
        if e.str_at("path") == Some(path) {
            slices += 1;
        } else if e.str_at("path") == Some(&target) {
            let profile = e.list("type").first().and_then(|t| tree::texts(t, "profile").first().copied());
            if url.is_some() && profile != url.as_deref() {
                continue;
            }
            let min = e.get("min").and_then(Node::primitive_text).is_some_and(|m| m != "0");
            let fixed = release == Release::R2B && tree::choice(e, "fixed").is_some();
            if min && !fixed {
                present = true;
            } else if e.str_at("max") == Some("0") {
                absent = true;
            }
        }
    }
    (slices == 2 && present && absent) || (slices == 1 && present != absent)
}

/// Types were repeated for each profile or target; they are combined by code.
fn old_types(element: &mut Node, release: Release) -> Result<(), String> {
    if element.get("type").is_none() {
        return Ok(());
    }
    let mut types: Vec<Node> = Vec::new();
    for old in element.list("type") {
        let code = old.str_at("code").unwrap_or_default();
        if release == Release::R3 && types.iter().any(|t| t.str_at("code").is_none_or(str::is_empty)) {
            let call = "org.hl7.fhir.r5.model.ElementDefinition$TypeRefComponent.getCode()";
            return Err(format!("Cannot invoke \"String.equals(Object)\" because the return value of \"{call}\" is null"));
        }
        let position = types.iter().position(|t| t.str_at("code").unwrap_or_default() == code);
        let index = position.unwrap_or_else(|| {
            let mut new = tree::object();
            for name in ["id", "extension", "code", "_code"] {
                // Java copies only the value for DSTU2.
                let is_lost = release == Release::R2 && name == "_code";
                if let Some(v) = old.get(name).filter(|_| !is_lost) {
                    tree::set(&mut new, name, v.clone());
                }
            }
            types.push(new);
            types.len() - 1
        });
        let new = &mut types[index];
        let mut has_none = false;
        let has_target = matches!(code, "Reference" | "canonical" | "CodeableReference");
        // STU3 has separate targets; before that, a reference's profile is its target.
        let profile_as = match release {
            Release::R3 => "profile",
            Release::R2B if has_target && code != "Reference" => "profile",
            _ if has_target => "targetProfile",
            _ => "profile",
        };
        let given: Vec<String> = tree::primitives(new, "profile").iter().map(|p| p.text().unwrap_or("null").to_string()).collect();
        let mut add = |name: &str, items: Vec<Primitive>| {
            if !items.is_empty() {
                let mut all = tree::primitives(new, name);
                all.extend(items);
                tree::set_primitives(new, name, all);
            }
        };
        // Of those in STU3 Java copies only the text.
        let addresses = |name: &str| match release {
            Release::R3 if !tree::has(old, name) => Vec::new(),
            Release::R3 => vec![old.str_at(name).map(Primitive::new).unwrap_or_default()],
            _ => tree::primitives(old, name),
        };
        let mut own = addresses("profile");
        if release == Release::R3 {
            // Java adds each only once here.
            own.retain(|p| !given.iter().any(|g| g == p.text().unwrap_or("null")));
        }
        add(profile_as, own);
        add("targetProfile", addresses("targetProfile"));
        if release == Release::R2B && has_target {
            let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.type.profile";
            let extensions = old.list("extension").iter().filter(|e| e.str_at("url") == Some(url));
            let texts = extensions.filter_map(|e| tree::choice(e, "value")?.text());
            add("profile", texts.map(Primitive::new).collect());
        }
        if release == Release::R3 {
            // Java puts what belongs to the code to the type.
            let mut seen: Vec<String> = tree::texts(new, "aggregation").into_iter().map(str::to_string).collect();
            let all = tree::primitives(old, "aggregation");
            let model = "org.hl7.fhir.r5.model";
            if let Some(i) = all.iter().position(|a| a.text().is_none()) {
                if super::table::is_nothing(&all[i]) {
                    return Err(format!("Cannot invoke \"{model}.Enumeration.getValue()\" because \"a\" is null"));
                }
                // Java compares the next one with it.
                if i + 1 < all.len() {
                    let value = format!("the return value of \"{model}.Enumeration.getValue()\"");
                    return Err(format!("Cannot invoke \"{model}.ElementDefinition$AggregationMode.equals(Object)\" because {value} is null"));
                }
            }
            for a in all {
                let Some(code) = a.text().map(str::to_string) else {
                    has_none = true;
                    continue;
                };
                if seen.contains(&code) {
                    continue;
                }
                seen.push(code);
                if let Some(id) = a.extra.as_ref().and_then(|e| e.get("id")) {
                    tree::set(new, "id", id.clone());
                }
                a.extra.iter().flat_map(|e| e.list("extension")).for_each(|e| tree::add_extension(new, e.clone()));
            }
        }
        let known = tree::texts(new, "aggregation").into_iter().map(str::to_string);
        let mut aggregation: Vec<String> = known.collect();
        for a in tree::texts(old, "aggregation") {
            if !aggregation.iter().any(|k| k == a) {
                aggregation.push(a.to_string());
            }
        }
        if has_none || !aggregation.is_empty() {
            let mut items: Vec<Primitive> = aggregation.iter().map(|a| Primitive::new(a)).collect();
            items.extend(has_none.then(Primitive::default));
            tree::set_primitives(new, "aggregation", items);
        }
        if old.get("versioning").is_some() || release == Release::R3 && tree::has(old, "versioning") {
            tree::copy_element(old, new, "versioning");
        }
    }
    types.retain(|t| release == Release::R3 || !tree::is_empty(t));
    tree::set(element, "type", tree::array(types));
    Ok(())
}

fn old_binding(binding: &mut Node, release: Release) {
    let Some(value) = tree::choice(binding, "valueSet") else { return };
    let (url, kind) = match value.value.map(|v| (&v.kind, v)) {
        Some((Kind::Object(_), v)) => (v.str_at("reference"), "Reference"),
        Some((_, v)) => (v.primitive_text(), "uri"),
        None => (None, "uri"),
    };
    let url = url.map(value_set_for).map(str::to_string);
    tree::remove_choice(binding, "valueSet");
    if let Some(url) = url {
        tree::set_text(binding, "valueSet", &url);
        if release == Release::R3 {
            let ext = tree::make_extension(EXT_SOURCE_TYPE, ("valueUrl", tree::string(kind)));
            tree::set(binding, "_valueSet", tree::with(&[("extension", tree::array(vec![ext]))]));
        }
    }
}

/// Some bindings named the publisher of a code system; value sets were defined for them later.
pub fn value_set_for(url: &str) -> &str {
    match url {
        "http://www.genenames.org" => "http://hl7.org/fhir/ValueSet/genenames",
        "http://varnomen.hgvs.org/" => "http://hl7.org/fhir/ValueSet/variants",
        "http://www.ncbi.nlm.nih.gov/nuccore?db=nuccore" => {
            "http://hl7.org/fhir/ValueSet/ref-sequences"
        }
        "http://www.ensembl.org/" => "http://hl7.org/fhir/ValueSet/ensembl",
        "http://www.ncbi.nlm.nih.gov/clinvar/variation" => "http://hl7.org/fhir/ValueSet/clinvar",
        "http://cancer.sanger.ac.uk/cancergenome/projects/cosmic/" => {
            "http://hl7.org/fhir/ValueSet/cosmic"
        }
        "http://www.ncbi.nlm.nih.gov/projects/SNP/" => "http://hl7.org/fhir/ValueSet/bbsnp",
        "http://www.sequenceontology.org/" => "http://hl7.org/fhir/ValueSet/sequenceontology",
        "http://www.ebi.ac.uk/" => "http://hl7.org/fhir/ValueSet/allelename",
        "https://www.iso.org/iso-4217-currency-codes.html" => {
            "http://hl7.org/fhir/ValueSet/currencies"
        }
        "http://www.rfc-editor.org/bcp/bcp13.txt" => "http://hl7.org/fhir/ValueSet/mimetypes",
        _ => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::convert::to_current;
    use crate::json::parse;

    fn element(json: &str, version: &str) -> Node {
        let sd = format!(
            r#"{{"resourceType":"StructureDefinition","derivation":"constraint","id":"x","type":"T",
            "constrainedType":"T","differential":{{"element":[{{"path":"T"}},{json}]}}}}"#
        );
        let sd = to_current(parse(&sd).unwrap(), version).unwrap();
        sd.get("differential").unwrap().list("element")[1].clone()
    }

    #[test]
    fn r5_quantities_of_some_kinds_are_forgotten() {
        let e = r#"{"path":"A.b","fixedDuration":{"value":1},"patternQuantity":{"value":2}}"#;
        let e = element(e, "5.0.0");
        assert_eq!((e.get("fixedDuration").is_some(), e.get("patternQuantity").is_some()), (false, true));
        // STU3 is converted to R5 first, but not R4.
        let kept = |version| element(r#"{"path":"A.b","fixedDuration":{"value":1}}"#, version).get("fixedDuration").is_some();
        assert_eq!(["3.0.2", "4.0.1", "4.3.0"].map(kept), [false, true, true]);
    }

    #[test]
    fn lists_of_empty_elements_are_dropped() {
        for version in ["3.0.2", "4.0.1", "4.3.0", "5.0.0"] {
            let sd = r#"{"resourceType":"StructureDefinition","type":"T","snapshot":{"element":[{"path":"T"}]},"differential":{"element":[{}]}}"#;
            let sd = to_current(parse(sd).unwrap(), version).unwrap();
            assert_eq!((sd.get("snapshot").is_some(), sd.get("differential").is_some()), (true, false), "{version}");
        }
    }

    #[test]
    fn codes_and_types_that_java_stops_at() {
        let fails = |json: &str, version: &str| {
            let sd = format!(
                r#"{{"resourceType":"StructureDefinition","type":"T","differential":{{"element":[{json}]}}}}"#
            );
            to_current(parse(&sd).unwrap(), version).unwrap_err()
        };
        let url = "http://hl7.org/fhir/tools/StructureDefinition/additional-binding";
        let binding = format!(
            r#"{{"path":"A","binding":{{"extension":[{{"url":"{url}","extension":[{{"url":"purpose","valueCode":"nope"}}]}}]}}}}"#
        );
        assert_eq!(fails(&binding, "4.0.1"), "Unknown AdditionalBindingPurposeVS code 'nope'");
        assert!(fails(r#"{"path":"A","type":[{"profile":"x"},{"code":"b"}]}"#, "3.0.2").contains("getCode()"));
    }

    #[test]
    fn elements_that_r6_lacks_become_extensions() {
        let e = element(r#"{"path":"A.b","patternRelatedArtifact":{"type":"cite","publicationStatus":"draft"}}"#, "5.0.0");
        let value = e.get("patternRelatedArtifact").unwrap();
        assert_eq!((value.get("publicationStatus").is_none(), value.list("extension").len()), (true, 1));
    }

    #[test]
    fn stu3_types_are_combined() {
        let e = element(
            r#"{"path":"T.a","type":[{"code":"Reference","targetProfile":"A"},
            {"code":"Reference","targetProfile":"B","aggregation":["bundled"]},
            {"code":"Quantity","profile":"Q"},{"code":"Quantity","profile":"Q"}],
            "binding":{"strength":"required","valueSetReference":{"reference":"http://x"}}}"#,
            "3.0.2",
        );
        assert_eq!(e.list("type").len(), 2);
        assert_eq!(tree::texts(&e.list("type")[0], "targetProfile"), ["A", "B"]);
        assert_eq!(tree::texts(&e.list("type")[1], "profile"), ["Q"]);
        assert_eq!(e.get("binding").unwrap().str_at("valueSet"), Some("http://x"));
    }

    #[test]
    fn dstu2_names_and_discriminators() {
        let e = element(
            r#"{"path":"T.a","slicing":{"discriminator":["code/@type"],"rules":"open"},
            "type":[{"code":"Reference","profile":["A"]}]},{"path":"T.a","name":"s"}"#,
            "1.0.2",
        );
        let d = &e.get("slicing").unwrap().list("discriminator")[0];
        assert_eq!((d.str_at("type"), d.str_at("path")), (Some("type"), Some("code")));
        assert_eq!(tree::texts(&e.list("type")[0], "targetProfile"), ["A"]);
    }

    #[test]
    fn later_features_come_out_of_extensions() {
        let base = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition";
        let e = element(
            &format!(
                r#"{{"path":"T.a","extension":[{{"url":"{base}.mustHaveValue","valueBoolean":true}}],
                "constraint":[{{"key":"k","xpath":"x"}}],
                "binding":{{"extension":[{{"url":"{base}.binding.additional","extension":[
                  {{"url":"purpose","valueCode":"maximum"}},{{"url":"valueSet","valueCanonical":"V"}}]}}]}}}}"#
            ),
            "4.0.1",
        );
        assert_eq!(e.get("mustHaveValue").and_then(Node::as_bool), Some(true));
        assert!(e.get("extension").is_none());
        let additional = &e.get("binding").unwrap().list("additional")[0];
        assert_eq!(additional.str_at("valueSet"), Some("V"));
        assert_eq!(tree::extension_text(&e.list("constraint")[0], EXT_XPATH), Some("x"));
    }

    fn converted_binding(version: &str, extension: &str) -> Result<Node, String> {
        let text = format!(r#"{{"resourceType":"StructureDefinition","differential":{{"element":[{{"path":"X.a","binding":{{"strength":"required","extension":[{extension}]}}}}]}}}}"#);
        let made = crate::convert::to_current(crate::json::parse(&text).unwrap(), version)?;
        Ok(made.get("differential").unwrap().list("element")[0].get("binding").unwrap().clone())
    }

    /// Java's converters differ in what they restore, and the models in the types of the values.
    #[test]
    fn what_is_restored_depends_on_the_release() {
        let base = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition";
        let read = |of: &str, more: &str, version: &str| {
            let element = format!(
                r#"{{"path":"T.a",{more}"constraint":[{{"key":"k","extension":[{{"url":"{base}.constraint.suppress","valueBoolean":true}}]}}],
                "binding":{{"extension":[{{"url":"{base}.binding.additional","extension":[{{"url":"purpose","valueCode":"maximum"}},{{"url":"valueSet","{of}":"V"}}]}}]}}}}"#
            );
            let sd = format!(r#"{{"resourceType":"StructureDefinition","type":"T","differential":{{"element":[{element}]}}}}"#);
            to_current(parse(&sd).unwrap(), version).map(|sd| {
                let e = &sd.get("differential").unwrap().list("element")[0];
                (e.get("binding").unwrap().list("additional").len(), e.list("constraint")[0].get("suppress").is_some())
            })
        };
        assert_eq!(read("valueUri", "", "3.0.2"), Ok((1, false)));
        assert_eq!(read("valueCanonical", "", "4.0.1"), Ok((1, true)));
        assert_eq!(read("valueUri", "", "1.4.0"), Ok((0, false)));
        let wrong = read("valueUri", "", "4.3.0").unwrap_err();
        assert!(wrong.starts_with("class org.hl7.fhir.r4b.model.UriType cannot be cast to class org.hl7.fhir.r4b.model.CanonicalType"), "{wrong}");
        let must = format!(r#""extension":[{{"url":"{base}.mustHaveValue","valueString":"true"}}],"#);
        assert!(read("valueUri", &must, "3.0.2").unwrap_err().contains("StringType cannot be cast to class org.hl7.fhir.dstu3.model.BooleanType"));
    }

    #[test]
    fn a_discriminator_without_a_slash_is_cut() {
        let kinds = [("code/@type", "code"), ("type@profile", "typ"), ("@type", "$this")];
        assert!(kinds.iter().all(|(given, path)| {
            let e = element(&format!(r#"{{"path":"T.a","slicing":{{"discriminator":["{given}"],"rules":"open"}}}}"#), "1.0.2");
            e.get("slicing").unwrap().list("discriminator")[0].str_at("path") == Some(*path)
        }));
    }

    #[test]
    fn a_part_of_an_additional_binding_can_have_an_empty_text() {
        let tools = r#""url":"http://hl7.org/fhir/tools/StructureDefinition/additional-binding""#;
        for (url, value) in [("purpose", r#","valueCode":"""#), ("valueSet", r#","valueCanonical":"""#), ("documentation", r#","valueMarkdown":"""#), ("shortDoco", r#","valueString":"""#)] {
            let part = |value: &str| format!(r#"{{{tools},"extension":[{{"url":"{url}"{value}}}]}}"#);
            let binding = converted_binding("4.0.1", &part(value)).unwrap();
            assert!(binding.list("extension").is_empty() && !tree::has(&binding.list("additional")[0], url));
            assert!(converted_binding("4.0.1", &part("")).unwrap_err().contains("is null"));
        }
    }

    #[test]
    fn extensions_with_nothing_in_any_are_lost() {
        // STU3 has no such type.
        assert!(converted_binding("3.0.2", r#"{"url":"","valueCanonical":"http://x.org/v"}"#).unwrap().get("extension").is_none());
        assert_eq!(converted_binding("3.0.2", r#"{"id":"x"}"#).unwrap().list("extension").len(), 1);
    }

    #[test]
    fn types_of_stu3_can_lack_what_they_are_for() {
        let text = r#"{"resourceType":"StructureDefinition","differential":{"element":[{"path":"X.a","type":[
            {"code":"Reference","_targetProfile":{"id":"x"},"_aggregation":[{"id":"x"}]},{"code":""}]}]}}"#;
        let made = crate::convert::to_current(crate::json::parse(text).unwrap(), "3.0.2").unwrap();
        let element = &made.get("differential").unwrap().list("element")[0];
        let types = element.list("type");
        assert!(types.len() == 2 && types[1].str_at("code").is_none());
        for name in ["targetProfile", "aggregation"] {
            assert_eq!(tree::primitives(&types[0], name), [Primitive::default()], "{name}");
        }
    }

    #[test]
    fn types_of_discriminators_in_extensions() {
        const URL: &str = "http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.slicing.discriminator.type";
        let with = |value: &str, version: &str| {
            let of_type = format!(r#"{{"path":"code","type":"value","_type":{{"extension":[{{"url":"{URL}",{value}}}]}}}}"#);
            let element = format!(r#"{{"path":"T.a","slicing":{{"discriminator":[{of_type}],"rules":"open"}}}}"#);
            let sd = format!(r#"{{"resourceType":"StructureDefinition","url":"u","differential":{{"element":[{element}]}}}}"#);
            to_current(parse(&sd).unwrap(), version)
        };
        for version in ["4.0.1", "4.3.0"] {
            let sd = with(r#""valueCode":"position""#, version).unwrap();
            let element = &sd.get("differential").unwrap().list("element")[0];
            assert_eq!(element.get("slicing").unwrap().list("discriminator")[0].str_at("type"), Some("position"));
            assert_eq!(with(r#""valueCode":"nope""#, version).unwrap_err(), "Unknown DiscriminatorType code 'nope'");
            assert!(with(r#""valueCoding":{"code":"value"}"#, version).unwrap_err().ends_with("could not be converted to a string"));
        }
    }

    #[test]
    fn values_of_types_that_there_are_not_any_more() {
        let with = |fixed: &str, version: &str| {
            let sd = format!(r#"{{"resourceType":"StructureDefinition","url":"u","differential":{{"element":[{{"path":"T.a",{fixed}}}]}}}}"#);
            to_current(parse(&sd).unwrap(), version).map(|sd| sd.get("differential").unwrap().list("element")[0].clone())
        };
        let element = with(r#""fixedPopulation":{"ageRange":{"low":{"value":1}},"gender":{"text":"x"}}"#, "4.0.1").unwrap();
        let kept = &element.list("extension")[0];
        assert_eq!(kept.str_at("url"), Some("http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.fixed"));
        let parts: Vec<_> = kept.list("extension").iter().filter_map(|e| e.str_at("url")).collect();
        assert_eq!(parts, ["age", "gender", "http://hl7.org/fhir/tools/StructureDefinition/original-datatype"]);
        assert!(kept.list("extension")[0].get("valueRange").is_some() && element.get("fixedPopulation").is_none());
        let refused = |fixed: &str, version: &str| with(fixed, version).unwrap_err();
        assert_eq!(refused(r#""patternNarrative":{"status":"empty"}"#, "4.0.1"), "Not the right type for Extension.value[x]: Narrative");
        assert_eq!(refused(r#""patternContributor":{"name":"x"}"#, "3.0.2"), "Not the right type for ElementDefinition.pattern[x]: Contributor");
    }
}
