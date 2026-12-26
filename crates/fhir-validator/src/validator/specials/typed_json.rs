//! What Java's typed parsers for JSON stop at when they read a definition from a file. They go through the
//! properties that the model has, in its order, and take each for what it should be: an object, a list or a value.

use super::own_types;
use super::typed::{check_value, to_int, too_long};
use crate::compose;
use crate::context::Context;
use crate::convert::{choices, Release};
use crate::definitions::{SdKind, StructureDefinition};
use crate::element::{type_in_model, Property};
use crate::fhirpath::decimal::{decimal_error, decimal_of_json, BigDecimal};
use crate::fhirpath::text::ParseNumber;
use crate::json::{gson, tracking, Gson, Kind, Node, Object};
use crate::tree;
use crate::version::is_core_package;

type Checked = Result<(), String>;

/// What the definitions of R4B have and Java's model for it does not, as that was made before the last changes.
const NOT_IN_MODEL: [&str; 10] = [
    "Citation.summary.style",
    "ClinicalUseDefinition.indication.duration[x]",
    "Ingredient.substance.strength.textConcentration",
    "Ingredient.substance.strength.textPresentation",
    "ProductShelfLife.identifier",
    "ProductShelfLife.period",
    "SubscriptionTopic.canFilterBy.filterDefinition",
    "SubstanceDefinition.moiety.measurementType",
    "SubstanceDefinition.relationship.comparator",
    "SubstanceDefinition.relationship.ratioHighLimitAmount",
];

/// The model has this, too, and the parser for XML reads it, but not the one for JSON.
const NOT_IN_JSON: &str = "ElementDefinition.modifierExtension";

/// The other way round: what only the model has, by the element that it belongs to.
const ONLY_IN_MODEL: [(&str, &str); 9] = [
    ("ClinicalUseDefinition.indication", "duration"),
    ("Ingredient.substance.strength", "concentrationText"),
    ("Ingredient.substance.strength", "presentationText"),
    ("ProductShelfLife", "periodDuration"),
    ("ProductShelfLife", "periodString"),
    ("SubscriptionStatus", "eventsInNotification"),
    ("SubstanceDefinition.moiety", "amountType"),
    ("SubstanceDefinition.relationship", "amountRatioHighLimit"),
    ("SubstanceDefinition.relationship", "amountType"),
];

/// Whether an element is a list in the model. The definitions of 1.4 say of these that they are, but only with `base.max`.
pub(super) fn is_list(p: &Property, release: Release) -> bool {
    p.is_list() && !p.is_single_in_model(release)
}

/// Whether the parsers for a version read a property that its definitions have.
pub(super) fn is_in_model(p: &Property, release: Release) -> bool {
    release != Release::R4B || !NOT_IN_MODEL.contains(&p.definition.path.as_str())
}

fn is_in_json(p: &Property, release: Release) -> bool {
    is_in_model(p, release) && !(release == Release::R4B && p.definition.path == NOT_IN_JSON)
}

/// Whether a parser reads something although the definitions do not have it.
pub(super) fn is_only_in_model(parent: &str, name: &str, release: Release) -> bool {
    release == Release::R4B && ONLY_IN_MODEL.contains(&(parent, name))
}

pub(super) const NAMELESS: &str = "Unable to find resource type - maybe not a FHIR resource?";

/// The class of the library that Java reads JSON with.
fn class(node: &Node) -> &'static str {
    match node.kind {
        Kind::Object(_) => "JsonObject",
        Kind::Array(_) => "JsonArray",
        Kind::Null => "JsonNull",
        _ => "JsonPrimitive",
    }
}

/// Whether this is of one of the types that Java's model for R6 has outside of the core.
fn has_own_parser(path: &str) -> bool {
    path.split('.').next().and_then(own_types::definition).is_some()
}

fn cannot_be_cast(node: &Node, to: &str) -> String {
    let class = |name: &str| format!("com.google.gson.{name}");
    crate::message::cast_error(&class(self::class(node)), &class(to))
}

fn not_a_list(node: &Node, name: &str) -> String {
    // Java's text: JsonParserBase, with the class.
    format!("property {name} is a class com.google.gson.{} looking for an Array", class(node))
}

/// Whether the parser of a release knows a type of resources.
pub(super) fn has_parser(context: &Context, name: &str, release: Release) -> bool {
    match (release, name) {
        (Release::R6, "Resource" | "DomainResource" | "CanonicalResource" | "MetadataResource") => false,
        // The class for it has another name.
        (Release::R6, "List") => true,
        (Release::R6, _) => compose::has_type(name),
        _ => resource_root(context, name, release).is_some(),
    }
}

/// What the parsers say of a type for which they have none.
pub(super) fn unknown_resource(name: &str, release: Release) -> String {
    let between = if release == Release::R5 { '/' } else { '.' };
    format!("Unknown{between}Unrecognised resource type '{name}' (in property 'resourceType')")
}

pub(super) struct Reader<'a> {
    pub context: &'a Context,
    pub release: Release,
}

/// Where the elements of a resource start that Java has a parser for.
pub(super) fn resource_root(context: &Context, name: &str, release: Release) -> Option<Property> {
    if let Some(own) = own_types::definition(name).filter(|_| release == Release::R6) {
        return Property::root(own);
    }
    // A package or a file can define more types of resources, but Java's models do not have those.
    let is_core = |sd: &StructureDefinition| sd.package.as_ref().is_some_and(|p| is_core_package(&p.id)) || context.is_core_type(name);
    let is_resource = |sd: &StructureDefinition| sd.kind == SdKind::Resource && !sd.is_abstract && sd.type_name == name;
    context.fetch_type(name).filter(|sd| is_resource(sd) && is_core(sd)).and_then(Property::root)
}

/// Reads a text as the parser for a version of FHIR does. The result is what that takes it for.
pub(super) fn read(context: &Context, text: &str, release: Release) -> Result<Node, String> {
    // Java takes these marks out wherever they are.
    let text = &text.replace('\u{feff}', "");
    let mut node = match release {
        Release::R4 | Release::R4B => tracking::parse(text)?,
        _ => gson::parse(text)?,
    };
    if node.as_object().is_none() {
        return Err(match release < Release::R4 {
            true => format!("Not a JSON Object: {}", Gson(&node)),
            false => cannot_be_cast(&node, "JsonObject"),
        });
    }
    Reader { context, release }.resource(&mut node)?;
    Ok(node)
}

/// The value that a list with one value stands for.
fn only(mut node: &Node) -> &Node {
    while let Some([one]) = node.as_array() {
        node = one;
    }
    node
}

/// The text of a simple value.
fn text(node: &Node) -> Result<&str, String> {
    let node = only(node);
    match &node.kind {
        Kind::Array(a) => Err(too_long(a.items.len())),
        Kind::Object(_) | Kind::Null => Err(class(node).into()),
        _ => Ok(node.primitive_text().unwrap_or_default()),
    }
}

impl Reader<'_> {
    /// Gives a number the text that it has for the parsers for R4 and R4B where it is not a decimal.
    fn write_anew(&self, node: &mut Node) {
        if let (Kind::Number(number), Release::R4 | Release::R4B) = (&only(node).kind, self.release) {
            node.kind = Kind::Number(tracking::written_anew(number));
        }
    }

    /// What a message shows of a value.
    fn shown(&self, node: &Node) -> String {
        fn all(r: &Reader, node: &mut Node) {
            match &mut node.kind {
                Kind::Object(o) => o.props.iter_mut().for_each(|p| all(r, &mut p.value)),
                Kind::Array(a) => a.items.iter_mut().for_each(|i| all(r, i)),
                _ => r.write_anew(node),
            }
        }
        let mut node = node.clone();
        all(self, &mut node);
        Gson(&node).to_string()
    }

    fn resource(&self, node: &mut Node) -> Checked {
        let name = node.as_object_mut().and_then(|o| o.get_mut("resourceType")).ok_or(NAMELESS)?;
        self.write_anew(name);
        let name = text(name)?.to_string();
        if name.is_empty() {
            return Err(NAMELESS.into());
        }
        let Some(root) = resource_root(self.context, &name, self.release) else {
            return Err(unknown_resource(&name, self.release));
        };
        if let Some(value) = node.as_object_mut().and_then(|o| o.get_mut("resourceType")) {
            value.kind = Kind::String(name);
        }
        self.object(node, &root, "")
    }

    fn object(&self, node: &mut Node, property: &Property, name: &str) -> Checked {
        if property.holds_resource() && !name.is_empty() {
            return self.resource(node);
        }
        // The older parsers do not look at what belongs to the ids of elements.
        let is_element = property.structure.kind != SdKind::Resource || property.definition.path.contains('.');
        let is_seen = |p: &Property| !(is_element && self.release <= Release::R4 && p.name() == "id");
        // What belongs to a simple value cannot have another.
        let is_value = |p: &Property| p.structure.kind == SdKind::Primitive && p.name() == "value";
        for p in property.children(self.context, name, None)?.iter().filter(|p| !is_value(p) && is_in_json(p, self.release)) {
            match p.name().strip_suffix("[x]") {
                None => self.property(node, p, p.name(), is_seen(p))?,
                Some(base) => {
                    // Java looks for one type after the other, and leaves the rest.
                    let found = node.as_object().into_iter().flat_map(|o| &o.props);
                    let names = found.map(|n| n.name.strip_prefix('_').unwrap_or(&n.name));
                    let ranked = names.filter_map(|n| Some((choices::rank(n.strip_prefix(base)?, self.release), n)));
                    let Some((_, name)) = ranked.filter(|(rank, _)| *rank < usize::MAX).min() else { continue };
                    let name = name.to_string();
                    match self.other_type(p, base, &name) {
                        None => self.property(node, p, &name, true)?,
                        Some(other) => {
                            let root = type_in_model(self.context, &other).and_then(Property::root);
                            let value = node.as_object_mut().and_then(|o| o.get_mut(&name));
                            // Java reads it first, and only then asks whether it fits.
                            match (root, value) {
                                (Some(root), Some(value)) if Context::has_primitive(&other) => self.value(value, &root, &other)?,
                                (Some(root), Some(value)) => self.single(value, &root, "", &name)?,
                                _ => {}
                            }
                            if !self.fits(p, &other) {
                                return Err(format!("Not the right type for {}: {other}", p.definition.path));
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The type that a name has for a choice which does not allow it.
    pub fn other_type(&self, p: &Property, base: &str, name: &str) -> Option<String> {
        let suffix = &name[base.len()..];
        if p.definition.types.iter().any(|t| t.code.eq_ignore_ascii_case(suffix)) {
            return None;
        }
        let first = suffix.chars().next()?;
        let lower = format!("{}{}", first.to_ascii_lowercase(), &suffix[first.len_utf8()..]);
        Some(if Context::has_primitive(&lower) { lower } else { suffix.to_string() })
    }

    /// Whether Java's model takes a type that the definition does not have: some are special cases of others, and the
    /// older models do not check the choices that are open for all.
    pub fn fits(&self, p: &Property, kind: &str) -> bool {
        let general = match kind {
            "Age" | "Count" | "Distance" | "Duration" | "SimpleQuantity" => "Quantity",
            "Money" if self.release <= Release::R3 => "Quantity",
            "code" | "markdown" => "string",
            "id" | "oid" | "uuid" | "url" | "canonical" => "uri",
            "positiveInt" | "unsignedInt" => "integer",
            _ => "",
        };
        let types = &p.definition.types;
        // The choices of all types have one more in the model of R4B than in its definitions.
        let is_added = kind == "Meta" && self.release == Release::R4B && types.len() > 30;
        is_added || p.takes_any_type(self.release) || types.iter().any(|t| t.code == general)
    }

    /// Reads a property, and what belongs to it (`_name`) if Java looks at that.
    fn property(&self, node: &mut Node, p: &Property, name: &str, is_companion_seen: bool) -> Checked {
        // The parser for R4B has forgotten it.
        if self.release == Release::R4B && p.definition.path == "ElementDefinition.modifierExtension" {
            return Ok(());
        }
        let kind = p.type_name(self.context, name)?.unwrap_or_default();
        let is_primitive = Context::has_primitive(&kind);
        let Some(object) = node.as_object_mut() else { return Ok(()) };
        let is_list = is_list(p, self.release);
        let count = object.get(name).and_then(Node::as_array).map_or(0, <[Node]>::len);
        if let Some(value) = object.get_mut(name) {
            // The model for R4B still has a coding there.
            if self.release == Release::R4B && p.definition.path == "Ingredient.manufacturer.role" {
                // Java's text: JsonParserBase, with the class.
                return Err(format!("property {name} is a class com.google.gson.{} looking for an object", class(value)));
            }
            match (is_list, is_primitive) {
                (false, true) => self.value(value, p, &kind)?,
                (false, false) => self.single(value, p, name, name)?,
                (true, _) => {
                    for (i, item) in self.list(value, name)?.iter_mut().enumerate() {
                        self.item(item, i, p, name, Some(&*kind).filter(|_| is_primitive))?;
                    }
                }
            }
        }
        let companion = format!("_{name}");
        let is_seen = is_primitive && is_companion_seen && kind != "xhtml";
        let is_text = is_primitive && !matches!(&*kind, "boolean" | "decimal" | "integer" | "positiveInt" | "unsignedInt");
        let is_enumerated = ENUMERATED.contains(&name);
        if is_enumerated && self.release == Release::R6 {
            state_nulls(object, name, |_| true);
        }
        let Some(extra) = object.get_mut(&companion).filter(|_| is_seen) else {
            if is_list && is_text {
                state_entries(object, name, &companion, self.release);
            }
            return Ok(());
        };
        if !is_list {
            return self.single(extra, p, name, &companion);
        }
        for (i, item) in self.list(extra, &companion)?.iter_mut().enumerate() {
            // Java makes a value of nothing for it, which fails for this type.
            if i >= count && kind == "integer" && self.release <= Release::R5 {
                return Err("Cannot invoke \"java.lang.Long.longValue()\" because \"theValue\" is null".into());
            }
            if item.as_object().is_some() {
                self.object(item, p, name)?;
            }
        }
        if is_list && is_text {
            state_entries(object, name, &companion, self.release);
        }
        if is_enumerated && matches!(self.release, Release::R4B | Release::R5) {
            let has_extra = |n: &Node| n.as_object().is_some_and(|o| !o.props.is_empty());
            let extras: Vec<bool> = object.get(&companion).and_then(Node::as_array).unwrap_or(&[]).iter().map(has_extra).collect();
            state_nulls(object, name, |i| extras.get(i) == Some(&true));
        }
        Ok(())
    }

    /// An item of a list, with its type if it is a simple one.
    fn item(&self, item: &mut Node, i: usize, p: &Property, name: &str, primitive: Option<&str>) -> Checked {
        match (primitive, &item.kind) {
            (Some(_), Kind::Null) if self.release <= Release::R2B => Err("JsonNull".into()),
            (Some(_), Kind::Null) => Ok(()),
            (Some(kind), _) => self.value(item, p, kind),
            (None, Kind::Object(_)) => self.object(item, p, name),
            (None, _) if self.release == Release::R6 => Err(self.not_an_object(item, i, p, name)),
            // This parser takes it for an empty object.
            (None, Kind::Null) if self.release >= Release::R5 => {
                item.kind = tree::object().kind;
                if p.holds_resource() { Err(NAMELESS.into()) } else { Ok(()) }
            }
            (None, _) if self.release >= Release::R5 => {
                // Java's text: JsonParserBase, with the class.
                Err(format!("Array item {i} is a class com.google.gson.{} looking for an Object", class(item)))
            }
            (None, _) => Err(format!("Not a JSON Object: {}", self.shown(item))),
        }
    }

    /// What the parser for R6 says about something else in a list of objects. Some types have parsers of their own.
    fn not_an_object(&self, item: &Node, i: usize, p: &Property, name: &str) -> String {
        let is_common = matches!(name, "contained" | "extension" | "modifierExtension");
        match item.kind {
            _ if has_own_parser(&p.definition.path) && !is_common => format!("Not a JSON Object: {}", Gson(item)),
            Kind::Null => format!("The property {name}[{i}] is null; null is only valid in a list of primitive values, where it pairs a value up with its entry in _{name}"),
            _ => format!("The property {name}[{i}] is a {} where an object was expected", class(item)),
        }
    }

    fn single(&self, node: &mut Node, p: &Property, name: &str, written: &str) -> Checked {
        match node.kind {
            Kind::Object(_) => self.object(node, p, name),
            _ if self.release >= Release::R4B && p.is_choice() && written.starts_with('_') => Err(cannot_be_cast(node, "JsonObject")),
            Kind::Null if self.release >= Release::R5 => Err("Cannot invoke \"com.google.gson.JsonObject.has(String)\" because \"json\" is null".into()),
            // Java's text: JsonParserBase, with the class.
            _ => Err(format!("property {written} is a class com.google.gson.{} looking for an object", class(node))),
        }
    }

    fn list<'n>(&self, node: &'n mut Node, name: &str) -> Result<&'n mut [Node], String> {
        if node.as_array().is_none() {
            return Err(match self.release >= Release::R4B {
                true => not_a_list(node, name),
                false => cannot_be_cast(node, "JsonArray"),
            });
        }
        match &mut node.kind {
            Kind::Array(a) => Ok(&mut a.items),
            _ => Ok(&mut []),
        }
    }

    fn value(&self, node: &mut Node, p: &Property, kind: &str) -> Checked {
        if kind == "decimal" && node.kind == Kind::Null && self.release >= Release::R4 {
            return Ok(());
        }
        if kind != "decimal" {
            self.write_anew(node);
        }
        let text = text(node)?;
        check_value(text, &p.definition.path, kind, self.context, self.release, Some(false))?;
        let is_number = matches!(only(node).kind, Kind::Number(_));
        let decimal = || match self.release {
            // Their reader makes the number, and has no limits.
            Release::R4 | Release::R4B if is_number => BigDecimal::parse(text).ok_or_else(|| decimal_error(text)),
            _ => decimal_of_json(text),
        };
        let long = || match text.parse_number::<i64>() {
            Ok(n) => Ok(n),
            Err(_) if is_number => Ok(decimal()?.low_bits()),
            Err(_) => Err(format!("For input string: \"{text}\"")),
        };
        node.kind = match kind {
            "boolean" => Kind::Boolean(text.eq_ignore_ascii_case("true")),
            "integer" => Kind::Number(to_int(long()?)?.to_string()),
            "decimal" if self.release <= Release::R3 => {
                Kind::Number(decimal()?.to_plain_string())
            }
            // What cannot stand in JSON like this is written as the number that it is.
            "decimal" => {
                let number = decimal()?;
                Kind::Number(if gson::is_number(text) { text.to_string() } else { number.to_string() })
            }
            "integer64" if self.release >= Release::R5 => Kind::Number(long()?.to_string()),
            _ => only(node).kind.clone(),
        };
        Ok(())
    }
}

/// The lists of codes that are enumerations in Java's models from R4B on.
const ENUMERATED: [&str; 17] = [
    "aggregation", "allowedType", "comparator", "conformance", "dayOfWeek", "daysOfWeek", "fhirVersion", "listMode", "modifier", "operator",
    "permittedDataType", "purpose", "referencePolicy", "representation", "scope", "supportedInteraction", "when",
];

/// Java makes an entry of whatever is in a list of texts, also of a `null` for which there is nothing beside it. An empty text is
/// one, which the converters turn into an entry without a value. For R6 nothing converts them, so the two differ. No definition
/// has a list of numbers.
fn state_entries(object: &mut Object, name: &str, companion: &str, release: Release) {
    let nothing = || if release == Release::R6 { crate::tree::null() } else { crate::tree::string("") };
    let is_nothing = |n: &Node| matches!(n.kind, Kind::Null) || n.as_object().is_none_or(|o| o.props.is_empty());
    let has_extra: Vec<bool> = object.get(companion).and_then(Node::as_array).unwrap_or(&[]).iter().map(|n| !is_nothing(n)).collect();
    if let Some(Node { kind: Kind::Array(values), .. }) = object.get_mut(name) {
        let entries = values.items.iter_mut().enumerate().filter(|(i, v)| matches!(v.kind, Kind::Null) && !has_extra.get(*i).is_some_and(|has| *has));
        entries.for_each(|(_, v)| *v = nothing());
    }
    let count = object.get(name).and_then(Node::as_array).map_or(0, <[Node]>::len);
    let has_value = object.get(name).and_then(Node::as_array).unwrap_or(&[]).iter().any(|v| !matches!(v.kind, Kind::Null) && v.as_str() != Some(""));
    let count = count.max(has_extra.len());
    if count == 0 || has_value || has_extra.contains(&true) {
        return;
    }
    // What is beside them makes entries, too.
    let mut entries = object.get(name).and_then(Node::as_array).unwrap_or(&[]).to_vec();
    entries.resize_with(count, nothing);
    let Some(at) = object.props.iter().position(|p| p.name == name || p.name == companion) else { return };
    object.props[at].name = name.into();
    object.props[at].value = crate::tree::array(entries);
    object.props.retain(|p| p.name != companion);
}

/// Of a `null` in the list Java makes a code that means none, and writes it as `?`: up to R5 if there are extensions for it.
fn state_nulls(object: &mut Object, name: &str, is_written: impl Fn(usize) -> bool) {
    let Some(Node { kind: Kind::Array(codes), .. }) = object.get_mut(name) else { return };
    for (_, code) in codes.items.iter_mut().enumerate().filter(|(i, c)| matches!(c.kind, Kind::Null) && is_written(*i)) {
        *code = crate::tree::string("?");
    }
}
