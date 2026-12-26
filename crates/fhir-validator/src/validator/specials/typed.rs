//! What Java's typed models cannot represent.
//!
//! For some checks Java writes content out and reads it again with a typed parser. That stops at numbers and
//! dates that are not valid, at codes for which the model has an enumeration without them, at narrative that is
//! not well formed, and at lists with nothing in an item.

use crate::characters::JavaText;
use crate::compose::{has_type, type_within};
use crate::context::Context;
use crate::convert::Release;
use crate::element::Element;
use crate::enumerations;
use crate::fhirpath::decimal::{decimal_error, BigDecimal};
use crate::fhirpath::temporal::{is_blank, DateTime, Kind};
use crate::fhirpath::text::ParseNumber;
use crate::json::Node;
use crate::validator::node::El;
use crate::message::Severity;
use super::{dstu2, typed_json, typed_xml};
use crate::{model, msg, parse_json, tree, xhtml};
use std::collections::HashSet;
use std::sync::Arc;

type Checked = std::result::Result<(), String>;

/// Where the definition of a child is in its structure: typed parsers go by that, and not by the content.
fn place(parent: &El, child: &El) -> usize {
    if child.special.is_some() {
        // Its own structure is that of the resource inside.
        let path = format!("{}.{}", parent.property.definition.path, child.name);
        return parent.property.structure.elements_or_none().iter().position(|e| e.path == path).unwrap_or(usize::MAX);
    }
    child.property.structure.index_of(&child.property.definition).unwrap_or(usize::MAX)
}

/// Numbers that cannot be written as such in JSON.
fn check_numbers(el: &El, context: &Context) -> Checked {
    for c in el.all_children() {
        if let Some(v) = &c.value {
            match c.fhir_type(context).as_str() {
                "integer" | "unsignedInt" | "positiveInt" if v.parse_number::<i32>().is_err() => {
                    return Err(format!("For input string: \"{v}\""));
                }
                "decimal" if BigDecimal::parse(v).is_none() => {
                    return Err(msg!("error_writing_number__to_JSON", v));
                }
                _ => {}
            }
        }
        check_numbers(&c, context)?;
    }
    Ok(())
}

/// A whole number as the parsers for JSON read it. Of a number they drop what comes after the decimal point, and of a
/// large one all but 64 bits. A text has to be one as it is.
pub(in crate::validator) fn whole_number(text: &str, is_number: bool) -> std::result::Result<i64, String> {
    let whole = || BigDecimal::parse(text).filter(|_| is_number).map(|n| n.low_bits());
    to_int(text.parse_number().ok().or_else(whole).ok_or_else(|| format!("For input string: \"{text}\""))?)
}

pub(super) fn to_int(n: i64) -> std::result::Result<i64, String> {
    match i32::try_from(n) {
        Ok(_) => Ok(n),
        Err(_) => Err(format!("{n} cannot be cast to int without changing its value.")),
    }
}

/// A value as a typed parser reads it. `literals` is there if it comes from a file, and says whether that is XML. Content
/// is written anew before it is read, by which time its numbers are checked.
pub(super) fn check_value(v: &str, path: &str, kind: &str, context: &Context, release: Release, literals: Option<bool>) -> Checked {
    match (kind, literals) {
        // The reader for JSON looks at these itself.
        ("integer" | "decimal", Some(false)) => {}
        ("integer" | "unsignedInt" | "positiveInt", Some(is_xml)) if v.parse_number::<i32>().is_err() => {
            // The parsers for R4 and R4B write a number anew before they read it as one of these.
            let number = BigDecimal::parse(v).filter(|_| !is_xml && matches!(release, Release::R4 | Release::R4B));
            let text = number.map_or_else(|| v.to_string(), |n| n.to_string());
            if text.parse_number::<i32>().is_err() {
                return Err(format!("java.lang.NumberFormatException: For input string: \"{text}\""));
            }
        }
        ("boolean", Some(true)) if !matches!(v.java_trim(), "true" | "false") => {
            return Err(format!("Invalid boolean string: '{v}'"));
        }
        ("integer64", Some(true)) if v.parse_number::<i64>().is_err() => {
            return Err(format!("java.lang.NumberFormatException: For input string: \"{v}\""));
        }
        // Also when content is written anew, as nothing looks at it before. The reader for JSON looks at it itself.
        ("integer64", None) if v.parse_number::<i64>().is_err() => {
            return Err(format!("For input string: \"{v}\""));
        }
        ("decimal", Some(true)) => {
            BigDecimal::parse(v).ok_or_else(|| decimal_error(v))?;
        }
        ("base64Binary", _) if !v.bytes().all(|b| b.is_ascii_alphanumeric() || b" \t\r\n+/-_=".contains(&b)) => {
            let units: Vec<u16> = v.encode_utf16().collect();
            return Err(match units.get(..10) {
                _ if release < Release::R5 => String::new(),
                Some(start) => format!("Invalid Base64 content: {}...", String::from_utf16_lossy(start)),
                None => format!("begin 0, end 10, length {}", units.len()),
            });
        }
        // Also a text with nothing in it, which is no narrative.
        ("xhtml", _) => return xhtml::parse(v, Some("div"), false).map(drop),
        _ => {}
    }
    if v.is_empty() {
        let is_moment = release == Release::R2 && matches!(kind, "date" | "dateTime" | "instant");
        return if is_moment { dstu2::check_moment(v, kind) } else { Ok(()) };
    }
    if let Some((name, _)) = enumerations::find(path, release).filter(|(_, known)| !known.contains(&v)) {
        return Err(format!("Unknown {name} code '{v}'"));
    }
    if release == Release::R2 && matches!(kind, "date" | "dateTime" | "instant") {
        dstu2::check_moment(v, kind)?;
    }
    let moment = |kind| {
        if is_blank(v) {
            return Ok(());
        }
        // They can read a time that ends after the minutes, which is then refused for that.
        let is_short = matches!(release, Release::R2B | Release::R3) && v.trim_matches(' ').chars().count() == 16;
        let text = if is_short { format!("{}Z", v.trim_matches(' ')) } else { v.to_string() };
        let read = DateTime::parse(kind, &text, context.time_zone).map(drop).map_err(|e| e.replace(&text, v));
        // The older parsers know no leap seconds. They look at the date and the punctuation before them first.
        let is_leap = matches!(release, Release::R2B | Release::R3) && v.get(17..19) == Some("60");
        match read {
            Err(e) if is_leap && !e.contains(" at index 19 ") => Err(e),
            _ if is_leap => Err(format!("Invalid date/time format: \"{v}\"")),
            read => read,
        }
    };
    match kind {
        "date" => moment(Kind::Date),
        "dateTime" => moment(Kind::DateTime),
        "instant" => moment(Kind::Instant),
        _ => Ok(()),
    }
}

/// The first thing that the typed parser stops at. When content is written as JSON, objects with nothing in them are
/// `null` in lists.
fn check_values(el: &El, context: &Context, release: Release) -> Checked {
    // The parser for R6 also reads content of other versions, and does not look at what it does not know.
    let own = (release == Release::R6).then(|| el.fhir_type(context).to_string());
    check_values_of(el, own.as_deref(), context, release)
}

/// The parser for R6 reads content of R4B and R5 as well. Some elements that may occur once there are lists in its model, or
/// the other way round, or have another type. In JSON such an element is not what the parser looks for.
fn check_shape(el: &El, c: &El, own: &str, is_primitive: bool) -> Checked {
    let class = own.rsplit('.').next().unwrap_or(own);
    let Some(model) = model::element(class, &c.name).filter(|e| !e.is_choice()) else { return Ok(()) };
    let (name, is_list, wants_object) = (&c.name, c.is_in_list(), model.class().is_some());
    let all = if is_list { el.children_named(name) } else { vec![c.clone()] };
    let has_value = |c: &El| is_primitive && c.value.is_some();
    let (values, extras) = (all.iter().any(has_value), all.iter().any(|c| c.has_children()));
    if !values && !extras {
        return Ok(());
    }
    // What belongs to a simple value has a name of its own.
    let written = if is_primitive && !values { format!("_{name}") } else { name.to_string() };
    let single = if values { "JsonPrimitive" } else { "JsonObject" };
    // Java's text: JsonParserBase, with the class.
    let unfit = |name: &str, class: &str, wanted: &str| Err(format!("property {name} is a class com.google.gson.{class} looking for an {wanted}"));
    match (is_list, model.is_list) {
        (false, true) => unfit(&written, single, "Array"),
        (true, false) if wants_object => unfit(&written, "JsonArray", "object"),
        (true, false) if !is_primitive => Err(if all.len() == 1 { "JsonObject".into() } else { too_long(all.len()) }),
        (true, false) if values && all.len() > 1 => Err(too_long(all.len())),
        (true, false) if extras => unfit(&format!("_{name}"), "JsonArray", "object"),
        (false, false) if wants_object && is_primitive => unfit(&written, single, "object"),
        (true, true) if wants_object && is_primitive => {
            Err(format!("The property {name}[0] is a {single} where an object was expected"))
        }
        // The text of an exception of the library for JSON is only the name of the class.
        _ if !wants_object && !is_primitive => Err("JsonObject".into()),
        _ => Ok(()),
    }
}

pub(super) fn too_long(count: usize) -> String {
    format!("Array must have size 1, but has size {count}")
}

fn check_values_of(el: &El, own: Option<&str>, context: &Context, release: Release) -> Checked {
    let own = own.filter(|t| has_type(t));
    let mut children = el.typed_children(Some(release));
    children.sort_by_cached_key(|c| place(el, c));
    // The shape is that of a whole list, so it is looked at once and not for each entry.
    let mut seen = HashSet::new();
    for (i, c) in children.iter().enumerate() {
        let type_name = own.and_then(|own| type_within(own, &c.name));
        if own.is_some() && type_name.is_none() {
            continue;
        }
        // Of a property that is written twice, the parsers for JSON see the last.
        if !c.is_in_list() && children[i + 1..].iter().any(|later| later.name == c.name) {
            continue;
        }
        if c.special.is_some() && c.is_resource(context) && c.has_children() {
            let name = c.fhir_type(context);
            if !typed_json::has_parser(context, &name, release) {
                return Err(typed_json::unknown_resource(&name, release));
            }
        }
        // Content of a logical model is written without its type.
        if c.special.is_some() && !c.is_resource(context) && c.has_children() {
            return Err(typed_json::NAMELESS.into());
        }
        let is_primitive = Element::is_primitive(c, context).unwrap_or(false);
        if let Some(own) = own.filter(|_| seen.insert((&*c.name, c.is_in_list(), is_primitive))) {
            check_shape(el, c, own, is_primitive)?;
        }
        let value = if is_primitive { c.value_read_again() } else { c.value.clone() };
        if let Some(v) = value {
            check_value(&v, &c.property.definition.path, &c.fhir_type(context), context, release, None)?;
        }
        if c.has_children() {
            let resource = (release == Release::R6 && c.is_resource(context)).then(|| c.fhir_type(context).to_string());
            check_values_of(c, resource.as_deref().or(type_name), context, release)?;
        } else if c.is_in_list() && !is_primitive {
            let name = &c.name;
            let index = el.children_named(name).iter().position(|other| other == c).unwrap_or(0);
            return Err(match release {
                Release::R2 | Release::R2B | Release::R3 | Release::R4 => "Not a JSON Object: null".into(),
                // This parser takes it for an empty object.
                Release::R5 => continue,
                _ => format!("The property {name}[{index}] is null; null is only valid in a list of primitive values, where it pairs a value up with its entry in _{name}"),
            });
        }
    }
    Ok(())
}

/// Finds a property that content from XML has twice, although it may occur once. Java writes such content as JSON with
/// both, and stops when it reads that, with the parsers for R4 and R4B. What it says about the place is made of the names that its reader has seen last.
struct Duplicates<'a> {
    context: &'a Context,
    last: String,
    states: Vec<String>,
}

impl Duplicates<'_> {
    fn check(el: &El, context: &Context) -> Checked {
        let mut d = Duplicates { context, last: String::new(), states: Vec::new() };
        d.object(el)
    }

    fn found(&self, name: &str, value: &str) -> Checked {
        let states: String = self.states.iter().map(|s| format!("/{s}")).collect();
        // Java's text: JsonTrackingParser, in two parts.
        Err(format!("Error parsing JSON source: Duplicated property name: {name} at Line 1 (path=[{states}{value}])"))
    }

    fn object(&mut self, el: &El) -> Checked {
        self.states.push(self.last.clone());
        if el.is_resource(self.context) {
            self.last = "resourceType".into();
        }
        let children: Vec<El> = el.all_children().collect();
        let mut seen: Vec<&str> = Vec::new();
        for c in &children {
            let is_again = seen.contains(&&*c.name);
            seen.push(&c.name);
            let is_primitive = Element::is_primitive(c, self.context).unwrap_or(false);
            if c.is_in_list() {
                if !is_again {
                    self.list(&children, &c.name, is_primitive)?;
                }
                continue;
            }
            if is_primitive && c.value.is_some() {
                self.last = c.name.clone();
                if is_again {
                    return self.found(&c.name, c.value.as_deref().unwrap_or_default());
                }
            }
            if c.has_children() {
                let name = if is_primitive { format!("_{}", c.name) } else { c.name.clone() };
                self.last = name.clone();
                if is_again {
                    return self.found(&name, &name);
                }
                self.object(c)?;
            }
        }
        self.states.pop();
        Ok(())
    }

    fn list(&mut self, children: &[El], name: &str, is_primitive: bool) -> Checked {
        let name = if is_primitive { format!("_{name}") } else { name.to_string() };
        let items: Vec<&El> = children.iter().filter(|c| c.name == name.trim_start_matches('_')).collect();
        self.last = name.trim_start_matches('_').to_string();
        if !items.iter().any(|i| i.has_children()) {
            return Ok(());
        }
        self.last = name.clone();
        self.states.push(format!("{name}[]"));
        for item in items.iter().filter(|item| item.has_children()) {
            self.object(item)?;
        }
        self.states.pop();
        Ok(())
    }
}

/// Whether Java can write content out and read it with the typed parser of a version, and otherwise its error. The
/// parser is not always that of the content's version: that for R6 is used for others as well.
pub(in crate::validator) fn check(el: &El, context: &Context, release: Release) -> Checked {
    check_numbers(el, context)?;
    // The other parsers take the last of them.
    if matches!(release, Release::R4 | Release::R4B) {
        Duplicates::check(el, context)?;
    }
    check_values(el, context, release)
}

/// Reads a definition that is not in a package, from JSON or XML. As in Java, whose typed parsers read these, values
/// that the model cannot hold are errors, and so is what the older parsers for XML do not know. Those for JSON drop it.
pub fn read_definition(context: &Context, text: &str, is_xml: bool) -> std::result::Result<Node, String> {
    let release = Release::of(&context.version).unwrap_or(Release::R6);
    let mut node = if is_xml { typed_xml::read(context, text, release) } else { typed_json::read(context, text, release) }?;
    // The model knows some types without a definition.
    let is_unknown = |n: &Node| n.str_at("resourceType").is_some_and(|t| context.fetch_type(t).is_none());
    if is_unknown(&node) {
        return Ok(node);
    }
    // Nothing here looks at a contained resource of such a type.
    if node.list("contained").iter().any(is_unknown) {
        let known: Vec<Node> = node.list("contained").iter().filter(|c| !is_unknown(c)).cloned().collect();
        tree::set(&mut node, "contained", tree::array(known));
    }
    let options = parse_json::Options { typed: Some(release), ..Default::default() };
    let (tree, messages) = parse_json::parse_node(context, &node, options)?;
    // Large value sets are among them, so nothing stays longer than it has to.
    drop(node);
    if let Some(m) = messages.iter().find(|m| m.severity == Severity::Fatal) {
        return Err(m.text.clone());
    }
    // Own text: content without one has a fatal error.
    let root = El { tree: Arc::new(tree.ok_or("There is no resource")?), id: 0 };
    let mut node = root.to_convertible(context, release);
    drop((root, messages));
    if release == Release::R2B {
        without_wrong_lists(&mut node);
    }
    crate::convert::check_convertible(&node, release)?;
    // Java looks at the address of what is no profile. The converters drop an empty one.
    let has_url = node.str_at("url").is_some_and(|u| !u.is_empty() || release == Release::R6);
    let is_constraint = match release {
        Release::R2 => crate::tree::has(&node, "constrainedType"),
        Release::R2B => true,
        _ => node.str_at("derivation") == Some("constraint"),
    };
    if node.str_at("resourceType") == Some("StructureDefinition") && !has_url && !is_constraint {
        let url = "org.hl7.fhir.model.core.StructureDefinition.getUrl()";
        return Err(format!("Cannot invoke \"String.startsWith(String)\" because the return value of \"{url}\" is null"));
    }
    Ok(node)
}

/// Makes single values of the elements that the definitions of 1.4 call lists (`typed_json::is_list`), and the tree here with them.
fn without_wrong_lists(node: &mut Node) {
    match &mut node.kind {
        crate::json::Kind::Object(o) => {
            let is_resource = o.get("resourceType").is_some();
            for p in &mut o.props {
                let name = p.name.trim_start_matches('_');
                let is_single = name == "id" || is_resource && crate::element::SINGLE_IN_R2B.contains(&name);
                if let (true, crate::json::Kind::Array(a)) = (is_single, &mut p.value.kind) {
                    if let Some(first) = (!a.items.is_empty()).then(|| a.items.swap_remove(0)) {
                        p.value = first;
                    }
                }
                without_wrong_lists(&mut p.value);
            }
        }
        crate::json::Kind::Array(a) => a.items.iter_mut().for_each(without_wrong_lists),
        _ => {}
    }
}

/// What the parser for R6 says about the definitions of STU3, whose contexts are texts and whose types have one
/// profile. Java reads such definitions with it when it is asked for their snapshots.
pub(in crate::validator) fn check_lists(sd: &Node) -> Result<(), String> {
    if sd.list("context").first().is_some_and(|c| c.as_object().is_none()) {
        // Java's text: JsonParserBase, with the name and the class.
        return Err("The property context[0] is a JsonPrimitive where an object was expected".into());
    }
    for part in ["snapshot", "differential"] {
        for t in sd.get(part).iter().flat_map(|p| p.list("element")).flat_map(|e| e.list("type")) {
            let single = ["profile", "targetProfile"].into_iter().find(|n| t.get(n).is_some_and(|p| p.as_array().is_none()));
            if let Some(name) = single {
                let class = "class com.google.gson.JsonPrimitive";
                return Err(format!("java.io.IOException: property {name} is a {class} looking for an Array"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_numbers_as_java_reads_them() {
        let read = |t| whole_number(t, true).map_err(|e| e.split(' ').next().unwrap_or_default().to_string());
        assert_eq!([read("5"), read("5.9"), read("-1.9"), read("1e1")], [Ok(5), Ok(5), Ok(-1), Ok(10)]);
        assert_eq!([read("x"), read("2147483648")], [Err("For".into()), Err("2147483648".into())]);
        assert_eq!(
            [read("1e400"), read("18446744073709551617"), read("-1e20")],
            [Ok(0), Ok(1), Err("-7766279631452241920".into())]
        );
        assert_eq!([whole_number("5", false), whole_number("5.0", false)], [Ok(5), Err("For input string: \"5.0\"".into())]);
    }

    #[test]
    fn spaces_are_no_date_and_other_blanks_a_wrong_one() {
        let context = Context::new(Arc::new(crate::package::Package::default()));
        let is_read = |v| check_value(v, "Patient.birthDate", "date", &context, Release::R6, None).is_ok();
        assert_eq!([" ", "\t ", "\t", "\u{2003}", "2020", "x"].map(is_read), [true, true, false, false, true, false]);
    }

    #[test]
    fn enumerations_differ_between_versions() {
        let codes = |path, release| enumerations::find(path, release).map(|(name, codes)| (*name, codes.len()));
        assert_eq!(codes("Address.use", Release::R3), Some(("AddressUse", 4)));
        assert_eq!(codes("Address.use", Release::R4), Some(("AddressUse", 5)));
        assert_eq!(codes("Patient.contact.gender", Release::R5), Some(("AdministrativeGender", 4)));
        assert_eq!(codes("ValueSet.status", Release::R2).map(|c| c.0), Some("ConformanceResourceStatus"));
        assert_eq!(codes("Patient.language", Release::R4), None);
    }

    #[test]
    fn content_is_read_by_the_parser_of_its_version() {
        use crate::parse_xml::tests::{add_type, context};
        let mut context = context();
        // R6 has no such property.
        add_type(&mut context, "resource", "SearchParameter", &[("SearchParameter.xpathUsage", "code", "")]);
        add_type(&mut context, "resource", "Additional", &[("Additional.code", "code", "")]);
        let check = |content: &str, release| {
            let (tree, _) = parse_json::parse(&context, content, Default::default()).unwrap();
            check(&El { tree: Arc::new(tree.unwrap()), id: 0 }, &context, release)
        };
        let old = r#"{"resourceType":"SearchParameter","xpathUsage":"x"}"#;
        assert_eq!(check(old, Release::R4), Err("Unknown XPathUsageType code 'x'".into()));
        assert_eq!(check(old, Release::R6), Ok(()));
        let within = |content: &str| format!(r#"{{"resourceType":"Thing","contained":[{content}]}}"#);
        assert_eq!(check(&within(old), Release::R6), Ok(()));
        // The context knows this type, but no parser does.
        let unknown = within(r#"{"resourceType":"Additional","code":"x"}"#);
        for release in [Release::R4, Release::R6] {
            let e = "Unknown.Unrecognised resource type 'Additional' (in property 'resourceType')";
            assert_eq!(check(&unknown, release), Err(e.into()));
        }
    }
}
