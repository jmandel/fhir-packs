//! StructureDefinition and ElementDefinition.

use super::{each, promote, promote_choice, set_primitive, take_extensions, Release};
use crate::enumerations::is_known_code;
use crate::json::{Kind, Node};
use crate::tree::{self, Primitive};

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
    if release == Release::R2B {
        fix_2016_structure(node);
    }
    if release < Release::R4 {
        finish_old_structure(node, release);
        tree::remove(node, "_baseDefinition");
    }
    Ok(())
}

/// `BaseWorkerContext.fixOldSD`: corrections for the May 2016 version.
fn fix_2016_structure(node: &mut Node) {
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
    let r5 = |name: &str| {
        format!("http://hl7.org/fhir/5.0/StructureDefinition/extension-ElementDefinition.{name}")
    };
    if node.get("extension").is_some() && release != Release::R5 {
        promote(node, &r5("mustHaveValue"), "mustHaveValue", false);
        promote(node, &r5("valueAlternatives"), "valueAlternatives", true);
        if release == Release::R4 {
            for name in ["defaultValue", "fixed", "pattern", "minValue", "maxValue"] {
                promote_choice(node, &r5(name), name);
            }
        }
    }
    if release == Release::R4 {
        // An empty code is no code after the conversion.
        each(node, "type", |t| {
            if t.str_at("code") == Some("") {
                tree::remove(t, "code");
            }
        });
    }
    for name in ["fixedRelatedArtifact", "patternRelatedArtifact", "fixedDosage", "patternDosage"] {
        if let Some(value) = tree::get_mut(node, name) {
            keep_dropped_elements(value, release, name.ends_with("Dosage"));
        }
    }
    each(node, "constraint", |c| {
        if release != Release::R5 {
            promote(c, &r5("constraint.suppress"), "suppress", false);
        }
        // R5 has no such element, so Java does not read it.
        if let Some(xpath) = tree::remove(c, "xpath").filter(|_| release != Release::R5) {
            let mut ext = tree::make_extension(EXT_XPATH, ("valueString", xpath));
            if let Some(extra) = tree::remove(c, "_xpath") {
                tree::set(&mut ext, "_valueString", extra);
            }
            tree::add_extension(c, ext);
        }
    });
    if let Some(binding) = tree::get_mut(node, "binding") {
        // From STU3, and not read by Java.
        tree::remove(binding, "valueSetReference");
    }
    if let Some(slicing) = tree::get_mut(node, "slicing") {
        each(slicing, "discriminator", |d| {
            // The extension is on the primitive, whose value was lost.
            let Some(extra) = tree::get_mut(d, "_type") else { return };
            let found = take_extensions(extra, &r5("slicing.discriminator.type"));
            if let Some(code) = found.first().and_then(|e| tree::choice(e, "value")?.text()) {
                tree::set_text(d, "type", code);
            }
        });
    }
    if let Some(binding) = tree::get_mut(node, "binding") {
        if release == Release::R5 {
            let key = "http://hl7.org/fhir/6.0/StructureDefinition/extension-ElementDefinition.binding.additional.key";
            each(binding, "additional", |a| promote(a, key, "key", false));
        } else {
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
    Ok(())
}

/// What R6 no longer has in a data type becomes extensions.
fn keep_dropped_elements(value: &mut Node, release: Release, is_dosage: bool) {
    let dropped: &[(&str, &str)] = match (release, is_dosage) {
        (Release::R4, true) => &[("4.0/StructureDefinition/extension-Dosage.sequence", "valueInteger")],
        (Release::R5, false) => &[
            ("5.0/StructureDefinition/extension-RelatedArtifact.publicationStatus", "valueCode"),
            ("5.0/StructureDefinition/extension-RelatedArtifact.publicationDate", "valueDate"),
        ],
        _ => &[],
    };
    for (url, property) in dropped {
        let name = url.rsplit('.').next().unwrap_or_default();
        if let Some(old) = tree::remove(value, name) {
            tree::add_extension(value, tree::make_extension(&format!("http://hl7.org/fhir/{url}"), (property, old)));
        }
    }
}

fn additional_binding(mut ext: Node, release: Release) -> Result<Node, String> {
    tree::remove(&mut ext, "url");
    check_additional_binding(&ext, release)?;
    for name in ["key", "purpose", "valueSet", "documentation", "shortDoco", "any"] {
        // Not converted from R4B: it stays an extension.
        if name != "key" || release == Release::R4 {
            promote(&mut ext, name, name, false);
        }
    }
    promote(&mut ext, "usage", "usage", true);
    Ok(ext)
}

/// The first thing in the extension for an additional binding that Java's conversion fails on.
fn check_additional_binding(ext: &Node, release: Release) -> Result<(), String> {
    let (package, any) = if release == Release::R4 { ("r4", "Type") } else { ("r4b", "DataType") };
    let null = |call: String, what: &str| Err(format!("Cannot invoke \"org.hl7.fhir.{package}.model.{call}\" because {what} is null"));
    let parts = [
        ("key", ""), ("purpose", ""), ("valueSet", "CanonicalType"), ("documentation", "MarkdownType"), ("shortDoco", "StringType"),
        ("usage", "UsageContext"), ("any", "BooleanType"),
    ];
    for (name, class) in parts {
        for part in ext.list("extension").iter().filter(|e| e.str_at("url") == Some(name)) {
            match tree::choice(part, "value") {
                None if name == "usage" || (name == "key" && release != Release::R4) => {}
                None if class.is_empty() => {
                    return null(format!("{any}.primitiveValue()"), &format!("the return value of \"org.hl7.fhir.{package}.model.Extension.getValue()\""));
                }
                None => return null(format!("{class}.hasValue()"), "\"src\""),
                Some(v) => {
                    let own = if v.is_primitive() { format!("{}Type", crate::fhirpath::text::capitalize(v.type_name)) } else { v.type_name.to_string() };
                    let fits = class.is_empty() || own == class || class == "StringType" && matches!(v.type_name, "code" | "markdown");
                    if !fits {
                        let (own, class) = (format!("org.hl7.fhir.{package}.model.{own}"), format!("org.hl7.fhir.{package}.model.{class}"));
                        return Err(format!("class {own} cannot be cast to class {class} ({own} and {class} are in unnamed module of loader 'app')"));
                    }
                    let unknown = |p: &&str| !p.is_empty() && !is_known_code("ElementDefinition.binding.additional.purpose", p);
                    if let Some(p) = v.text().filter(|p| name == "purpose" && unknown(p)) {
                        return Err(format!("Unknown AdditionalBindingPurposeVS code '{p}'"));
                    }
                }
            }
            // Only the first counts for those that may occur once.
            if name != "usage" {
                break;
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
    let contexts: Vec<Node> = tree::primitives(node, "context")
        .iter()
        .map(|c| {
            let expression = c.text().map(|t| if t == "*" { "Element" } else { t });
            let mut context = tree::object();
            if let Some(kind) = kind {
                tree::set_text(&mut context, "type", kind);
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

    tree::rename(node, "display", "title");
    tree::rename(node, "requirements", "purpose");
    tree::remove(node, "code");
    let name = match release {
        Release::R2 => node.str_at("id"),
        _ => node.str_at("name"),
    };
    let is_primitive = match release {
        Release::R2 => name.is_some_and(|n| PRIMITIVES.contains(&n)),
        _ => name.is_some_and(|n| n.starts_with(|c: char| c.to_lowercase().eq([c]))),
    };
    if node.str_at("kind") == Some("datatype") {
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

    let first_path = |view: &str| {
        let element = node.get(view)?.list("element").first()?;
        element.str_at("path").map(str::to_string)
    };
    let constrained = node.str_at("constrainedType").map(str::to_string);
    let type_name = match (&constrained, first_path("snapshot"), first_path("differential")) {
        (Some(t), ..) => t.clone(),
        (_, Some(path), _) => path,
        (_, _, Some(path)) => path.split('.').next().unwrap_or(&path).to_string(),
        _ => return Err("StructureDefinition has no type and no elements".to_string()),
    };
    tree::remove_element(node, "constrainedType");
    tree::set_text(node, "type", &type_name);
    tree::rename(node, "base", "baseDefinition");
    let derivation = if constrained.is_some() { "constraint" } else { "specialization" };
    tree::set_text(node, "derivation", derivation);
    Ok(())
}

const PRIMITIVES: [&str; 21] = [
    "boolean", "integer", "integer64", "decimal", "base64Binary", "instant", "string", "uri",
    "date", "dateTime", "time", "code", "oid", "uuid", "id", "unsignedInt", "positiveInt",
    "markdown", "xhtml", "url", "canonical",
];

fn finish_old_structure(node: &mut Node, release: Release) {
    if release != Release::R3 {
        for name in ["snapshot", "differential"] {
            let Some(view) = tree::get_mut(node, name).filter(|v| v.get("element").is_some())
            else {
                continue;
            };
            if let Some(first) = tree::list_mut(view, "element").first_mut() {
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
        let Some(view) = tree::get_mut(node, "snapshot").filter(|v| v.get("element").is_some())
        else {
            return;
        };
        for e in tree::list_mut(view, "element") {
            if e.get("base").is_none() {
                let mut base = tree::object();
                for name in ["path", "min", "max"] {
                    tree::copy_element(e, &mut base, name);
                }
                tree::set(e, "base", base);
            }
        }
    }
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
        if release != Release::R3 {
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
                Some((p, kind)) => (p.strip_suffix('/').unwrap_or(p), kind),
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
        let has_target = matches!(code, "Reference" | "canonical" | "CodeableReference");
        // STU3 has separate targets; before that, a reference's profile is its target.
        let profile_as = match release {
            Release::R3 => "profile",
            Release::R2B if has_target && code != "Reference" => "profile",
            _ if has_target => "targetProfile",
            _ => "profile",
        };
        let mut add = |name: &str, items: Vec<Primitive>| {
            if !items.is_empty() {
                let mut all = tree::primitives(new, name);
                all.extend(items);
                tree::set_primitives(new, name, all);
            }
        };
        add(profile_as, tree::primitives(old, "profile"));
        add("targetProfile", tree::primitives(old, "targetProfile"));
        if release == Release::R2B && has_target {
            let url = "http://hl7.org/fhir/4.0/StructureDefinition/extension-ElementDefinition.type.profile";
            let extensions = old.list("extension").iter().filter(|e| e.str_at("url") == Some(url));
            let texts = extensions.filter_map(|e| tree::choice(e, "value")?.text());
            add("profile", texts.map(Primitive::new).collect());
        }
        let known = tree::texts(new, "aggregation").into_iter().map(str::to_string);
        let mut aggregation: Vec<String> = known.collect();
        for a in tree::texts(old, "aggregation") {
            if !aggregation.iter().any(|k| k == a) {
                aggregation.push(a.to_string());
            }
        }
        if !aggregation.is_empty() {
            let items = aggregation.iter().map(|a| Primitive::new(a)).collect();
            tree::set_primitives(new, "aggregation", items);
        }
        if old.get("versioning").is_some() {
            tree::copy_element(old, new, "versioning");
        }
    }
    types.retain(|t| !tree::is_empty(t));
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
            {"code":"Quantity","profile":"Q"}],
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
}
