//! What becomes of the elements of a definition when Java converts it to its model of today, by the table that
//! `tools/synth/conversions.py` makes from what Java's converters give. The notation is described there.

use super::{steps, Release};
use super::restored::{self, Restored};
use crate::json::{self, Kind, Node};
use crate::model;
use crate::tree::{self, Primitive};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

static TEXT: &str = include_str!("../../resources/conversions.txt");

/// The rules by release and type. They are read when a definition first has the type.
type Table = BTreeMap<&'static str, HashMap<&'static str, Lazy>>;

struct Lazy {
    name: &'static str,
    successor: Option<&'static str>,
    text: &'static str,
    read: OnceLock<Section>,
}

/// The rules for a type of resource or data.
pub struct Section {
    name: &'static str,
    /// What the type is called now.
    successor: Option<&'static str>,
    root: Place,
    /// What all of this type get.
    always: Vec<Rule>,
}

/// What is said about an element, or about the object itself, and the elements in it of which something is said.
#[derive(Default)]
pub struct Place {
    path: &'static str,
    inner: Vec<(&'static str, Place)>,
    rules: Vec<Rule>,
    /// For the values after the first.
    later: Vec<Rule>,
    /// It has others with rules in it.
    is_parent: bool,
    /// The order in which Java converts elements that become entries of the same lists. The extensions of the object itself are `.`.
    order: Vec<&'static str>,
    /// Extensions that become elements.
    restored: Vec<Restored>,
    /// Java does not convert its extensions.
    is_unread: bool,
    /// An entry in which there is nothing is an extension all the same.
    is_kept: bool,
    /// Java stops when it writes an entry in which there is nothing. This is the class of the entries.
    stops: Option<&'static str>,
}

struct Rule {
    described: Described,
    /// Where the extensions and the id of an object go, if not with it.
    own: Option<Vec<Target>>,
    /// The values that it is for; none for all others.
    codes: Vec<&'static str>,
    said: Said,
}

#[derive(Clone, Copy)]
enum Described {
    Here,
    /// Its type has rules.
    Type(&'static str),
    /// As another element of the same type.
    Like(&'static str),
}

enum Said {
    Stays,
    Goes(Vec<Target>),
    Stops(&'static str),
}

type Steps = Vec<(&'static str, Entry)>;

#[derive(Clone)]
struct Target {
    /// How many steps up it is from where the parent went.
    up: usize,
    steps: Steps,
    what: What,
}

#[derive(Clone, Copy, PartialEq)]
enum Entry {
    /// No list.
    Single,
    /// The n-th that is added.
    New(usize),
    /// One that is added after all that is in the element is there.
    Late,
    Last,
}

#[derive(Clone)]
enum What {
    All,
    Part(Vec<&'static str>),
    Text,
    Day,
    Extensions,
    Constant(Node),
}

/// The way to a place in what is made.
type Spot = Vec<(String, Option<usize>)>;

/// The rules for a type, if it has any.
fn section(release: &str, name: &str) -> Option<&'static Section> {
    static TABLE: OnceLock<Table> = OnceLock::new();
    let make = || {
        let mut table = Table::new();
        // A section starts with the release.
        for section in TEXT.split("\n\n").filter(|s| s.starts_with('R')) {
            let (heading, text) = section.split_once('\n').unwrap_or((section, ""));
            let (heading, successor) = heading.split_once(" > ").map_or((heading, None), |(h, s)| (h, Some(s)));
            let (release, name) = heading.split_once(' ').unwrap_or((heading, ""));
            table.entry(release).or_default().insert(name, Lazy { name, successor, text, read: OnceLock::new() });
        }
        table
    };
    let section = TABLE.get_or_init(make).get(release)?.get(name)?;
    Some(section.read.get_or_init(|| section.parse()))
}

impl Lazy {
    fn parse(&self) -> Section {
        let mut section = Section { name: self.name, successor: self.successor, root: Place::default(), always: Vec::new() };
        self.text.lines().filter(|l| !l.is_empty()).for_each(|l| section.add(l));
        section
    }
}

impl Rule {
    /// Whether it is for this code and not for all others.
    fn is_for(&self, value: &Primitive) -> bool {
        value.text().is_some_and(|t| self.codes.contains(&t))
    }

    fn makes_extension(&self) -> bool {
        let first = if let Said::Goes(targets) = &self.said { targets.first() } else { None };
        first.is_some_and(|t| t.steps.first().is_some_and(|s| s.0 == "extension"))
    }

    fn is_code_only(&self) -> bool {
        matches!(&self.said, Said::Goes(targets) if !targets.is_empty() && targets.iter().all(|t| matches!(t.what, What::Constant(_))))
    }
}

impl Section {
    fn add(&mut self, line: &'static str) {
        if let Some(paths) = line.strip_prefix("unread ") {
            return paths.split(' ').for_each(|p| self.root.make(p, false).is_unread = true);
        }
        if let Some(paths) = line.strip_prefix("kept ") {
            return paths.split(' ').for_each(|p| self.root.make(p, false).is_kept = true);
        }
        if let Some((class, paths)) = line.strip_prefix("stops ").and_then(|l| l.split_once(' ')) {
            return paths.split(' ').for_each(|p| self.root.make(p, false).stops = Some(class));
        }
        if let Some((path, versions)) = line.split_once(" + ") {
            let place = self.root.make(path.trim_matches('.'), true);
            place.is_parent = true;
            place.restored = versions.split(" ; ").flat_map(Restored::read).collect();
            return;
        }
        if let Some((path, names)) = line.split_once(" order ") {
            let place = self.root.make(path.trim_matches('.'), true);
            place.is_parent = true;
            place.order = names.split(' ').collect();
            return;
        }
        let (left, said) = match (line.split_once(" > "), line.split_once(" ! ")) {
            (Some((left, "-")), _) => (left, Said::Goes(Vec::new())),
            (Some((left, places)), _) => (left, Said::Goes(places.split(" ; ").map(Target::read).collect())),
            (None, Some((left, message))) => (left, Said::Stops(message)),
            (None, None) => (line, Said::Stays),
        };
        if let Some(path) = left.strip_suffix('^') {
            let Said::Goes(targets) = said else { return };
            let rules = &mut self.root.make(path, true).rules;
            if rules.is_empty() {
                rules.push(Rule { described: Described::Here, own: None, codes: Vec::new(), said: Said::Stays });
            }
            rules.iter_mut().for_each(|r| r.own = Some(targets.clone()));
            return;
        }
        let (left, codes) = left.split_once('=').map_or((left, Vec::new()), |(l, c)| (l, c.split('|').collect()));
        let (path, described) = match left.split_once(':') {
            Some((path, kind)) => (path, kind.strip_prefix('#').map_or(Described::Type(kind), Described::Like)),
            None => (left, Described::Here),
        };
        let rule = Rule { described, own: None, codes, said };
        match path.strip_suffix('*') {
            _ if path == "." => self.always.push(rule),
            Some(path) => self.root.make(path, true).later.push(rule),
            None => self.root.make(path, true).rules.push(rule),
        }
    }
}

impl Place {
    /// The place at a path from here. With `has_rules`, those on the way are its parents.
    fn make(&mut self, path: &'static str, has_rules: bool) -> &mut Place {
        let mut place = self;
        let mut end = 0;
        for name in path.split('.').filter(|n| !n.is_empty()) {
            place.is_parent |= has_rules;
            end += name.len();
            let at = place.inner.iter().position(|(n, _)| *n == name).unwrap_or_else(|| {
                place.inner.push((name, Place { path: &path[..end], ..Place::default() }));
                place.inner.len() - 1
            });
            place = &mut place.inner[at].1;
            end += 1;
        }
        place
    }

    fn inner(&self, name: &str) -> Option<&Place> {
        self.inner.iter().find(|(n, _)| *n == name).map(|(_, p)| p)
    }

    fn at(&self, path: &str) -> Option<&Place> {
        path.split('.').try_fold(self, |place, name| place.inner(name))
    }

    fn has_rules(&self) -> bool {
        self.is_parent || !self.rules.is_empty()
    }

    /// Whether the rules change anything in a value of the element, or in those of a list. Most elements stay as they are, and
    /// copying what they have only to find that out would be the largest part of a conversion.
    fn is_changing(&self, release: &str, section: &'static Section, value: &Node) -> bool {
        if self.rules.len() > 1 || self.rules.iter().chain(&self.later).any(|r| r.own.is_some() || !matches!(r.said, Said::Stays)) {
            return true;
        }
        let (section, place) = match self.rules.first().map(|r| r.described) {
            Some(Described::Type(kind)) => match self::section(release, kind) {
                Some(section) => (section, &section.root),
                None => return false,
            },
            Some(Described::Like(other)) => match section.root.at(other) {
                Some(place) => (section, place),
                None => return false,
            },
            _ => (section, self),
        };
        let items = value.as_array().unwrap_or(std::slice::from_ref(value));
        items.iter().filter(|v| v.as_object().is_some()).any(|v| place.is_changing_in(release, section, v))
    }

    fn is_changing_in(&self, release: &str, section: &'static Section, object: &Node) -> bool {
        let mut properties = object.as_object().into_iter().flat_map(|o| &o.props);
        properties.any(|p| self.inner(tree::plain(&p.name)).is_some_and(|k| k.has_rules() && k.is_changing(release, section, &p.value)))
            || !self.restored.is_empty() && restored::is_needed(object, &self.restored)
    }

    /// The entry of a list in which an element goes that has a value.
    fn new_entry(&self) -> Option<(usize, &[(&'static str, Entry)])> {
        let default = self.rules.iter().find(|r| r.codes.is_empty())?;
        let Said::Goes(targets) = &default.said else { return None };
        targets.iter().filter(|t| matches!(t.what, What::All)).find_map(|t| {
            let last = t.steps.iter().rposition(|(_, e)| matches!(e, Entry::New(_)))?;
            Some((t.up, &t.steps[..=last]))
        })
    }

    /// The rule for the n-th value of an element, and how what is in it is described.
    fn find(&self, n: usize, value: &Primitive) -> (Option<&Rule>, Option<Described>) {
        let code = value.value.is_none().then_some("?").or(value.text());
        // Without a value there is no other code to write.
        let fits = |r: &&Rule| r.codes.is_empty() && (value.value.is_some() || !r.is_code_only());
        let rule = self.rules.iter().find(|r| code.is_some_and(|c| r.codes.contains(&c))).or_else(|| self.rules.iter().find(fits));
        let described = rule.map(|r| r.described).filter(|d| !matches!(d, Described::Here) || self.is_parent);
        let rule = self.later.first().filter(|_| n > 0).or(rule);
        (rule, described.or(self.is_parent.then_some(Described::Here)))
    }
}

impl Target {
    fn is_late(&self) -> bool {
        self.steps.iter().any(|(_, e)| *e == Entry::Late)
    }

    fn read(text: &'static str) -> Target {
        let (place, what) = if let Some((place, part)) = text.split_once(" = $.") {
            (place, What::Part(part.split('.').collect()))
        } else if let Some(place) = text.strip_suffix(" = text($)") {
            (place, What::Text)
        } else if let Some(place) = text.strip_suffix(" = day($)") {
            (place, What::Day)
        } else if let Some(place) = text.strip_suffix(" = extension($)") {
            (place, What::Extensions)
        } else if let Some((place, constant)) = text.match_indices('=').find(|(i, _)| !text[..*i].ends_with('[')).map(|(i, _)| (&text[..i], &text[i + 1..])) {
            let mut value = json::parse(constant).expect("a constant is JSON");
            if let Kind::String(s) = &mut value.kind {
                *s = s.replacen('~', "http://hl7.org/fhir/", 1);
            }
            (place, What::Constant(value))
        } else {
            (text, What::All)
        };
        let rest = place.trim_start_matches('^');
        let step = |s: &'static str| match s.strip_suffix(']').and_then(|s| s.split_once('[')) {
            Some((name, "=")) => (name, Entry::Last),
            Some((name, "+")) => (name, Entry::Late),
            Some((name, n)) => (name, Entry::New(n.parse().expect("the number of an entry"))),
            None => (s, Entry::Single),
        };
        Target { up: place.len() - rest.len(), steps: rest.split('.').filter(|s| !s.is_empty()).map(step).collect(), what }
    }
}

/// A property of an object that is being converted.
struct Moving {
    name: String,
    place: Option<&'static Place>,
    is_list: bool,
    values: Vec<Primitive>,
    /// It is still in the object.
    stay: bool,
    /// How many entries of others are before its own in the list.
    shift: usize,
}

/// Where the id and the extensions of an object go, if not with it.
#[derive(Clone, Copy)]
struct Own<'a> {
    targets: &'a [Target],
    /// There is no rule of its own for the modifying ones.
    has_modifiers: bool,
}

impl Own<'_> {
    fn names(&self) -> &'static [&'static str] {
        if self.has_modifiers { &["id", "extension", "modifierExtension"] } else { &["id", "extension"] }
    }

    fn take(&self, node: &mut Node) -> Node {
        let mut taken = tree::object();
        for name in self.names() {
            tree::remove(node, name).into_iter().for_each(|v| tree::set(&mut taken, name, v));
        }
        taken
    }

    fn without(&self, node: &Node) -> Node {
        let mut node = node.clone();
        self.take(&mut node);
        node
    }
}

struct Converter {
    release: &'static str,
    /// The type, if it is a value and no resource.
    kind: &'static str,
    /// Why Java cannot write the result.
    unwritten: Option<String>,
    made: Node,
}

/// Converts a resource, but not what is contained in it. Returns why Java cannot write the result, if it is so.
pub fn convert(node: &mut Node, version: Release) -> Result<Option<String>, String> {
    let Some(release) = label(version) else { return Ok(None) };
    convert_extensions(node, version)?;
    let Some(name) = node.str_at("resourceType") else { return Ok(None) };
    let Some(section) = section(release, name) else { return Ok(None) };
    if let Some(successor) = section.successor {
        tree::set_text(node, "resourceType", successor);
    }
    let mut converter = Converter { release, kind: "", unwritten: None, made: std::mem::replace(node, tree::object()) };
    let result = converter.apply(section, Some(&section.root), &Vec::new(), None).and_then(|_| {
        section.always.iter().filter_map(|r| match &r.said { Said::Goes(targets) => Some(targets), _ => None }).for_each(|t| {
            converter.place("", t, &Primitive::default(), &Vec::new(), None, false);
        });
        Ok(())
    });
    *node = converter.made;
    result.map(|_| converter.unwritten)
}

fn label(release: Release) -> Option<&'static str> {
    Some(match release {
        Release::R2 => "R2",
        Release::R2B => "R2B",
        Release::R3 => "R3",
        Release::R4 => "R4",
        Release::R4B => "R4B",
        Release::R5 => "R5",
        _ => return None,
    })
}

/// An object or element and what the table says about it, for those that only go through a definition.
#[derive(Clone, Copy)]
pub struct Known {
    section: Option<&'static Section>,
    place: Option<&'static Place>,
}

impl Known {
    pub fn of(release: Release, class: &str) -> Known {
        let section = label(release).and_then(|r| section(r, class));
        Known { section, place: section.map(|s| &s.root) }
    }

    /// Whether there are rules for the type.
    pub fn is_any(self) -> bool {
        self.section.is_some()
    }

    pub fn inner(self, name: &str) -> Known {
        Known { place: self.place.and_then(|p| p.inner(name)), ..self }
    }

    /// Whether Java converts the extensions of the element.
    pub fn is_read(self) -> bool {
        self.place.is_none_or(|p| !p.is_unread)
    }

    /// Whether an extension of it becomes an element in it.
    pub fn is_restored(self, extension: &Node) -> bool {
        let (Some(section), Some(place)) = (self.section, self.place) else { return false };
        place.restored.iter().any(|r| r.is_for(section.name, place.path, extension))
    }

    /// Where what is in the element is described. `None` if the element is lost.
    pub fn described(self, release: Release) -> Option<Known> {
        let Some(rule) = self.place.and_then(|p| p.rules.iter().find(|r| r.codes.is_empty())) else { return Some(self) };
        match (&rule.said, rule.described) {
            (Said::Goes(targets), _) if targets.is_empty() => None,
            (_, Described::Type(kind)) => Some(Known::of(release, kind)),
            (_, Described::Like(other)) => Some(Known { place: self.section.and_then(|s| s.root.at(other)), ..self }),
            _ => Some(self),
        }
    }
}

/// When Java writes a definition it stops at an entry in which there is nothing, in some lists. Contained resources have
/// their own turn.
pub fn check_entries(resource: &Node, release: Release) -> Result<(), String> {
    fn check(node: &Node, release: Release, known: Known) -> Result<(), String> {
        for p in node.as_object().into_iter().flat_map(|o| &o.props).filter(|p| p.name != "contained") {
            let name = tree::plain(&p.name);
            let known = known.inner(name);
            if let Some(class) = known.place.and_then(|p| p.stops) {
                if tree::primitives(node, name).iter().any(is_nothing) {
                    return Err(steps::no_entry(class));
                }
            }
            if let Some(known) = known.described(release) {
                p.value.as_array().unwrap_or(std::slice::from_ref(&p.value)).iter().try_for_each(|v| check(v, release, known))?;
            }
        }
        Ok(())
    }
    check(resource, release, Known::of(release, resource.str_at("resourceType").unwrap_or_default()))
}

pub(super) fn is_nothing(entry: &Primitive) -> bool {
    [&entry.value, &entry.extra].into_iter().flatten().all(tree::is_empty)
}

/// Converts a value of a type of data.
pub fn convert_type(value: &mut Node, kind: &str, release: Release) -> Result<(), String> {
    let Some((release, section)) = label(release).and_then(|r| Some((r, section(r, kind)?))) else { return Ok(()) };
    let mut converter = Converter { release, kind: section.name, unwritten: None, made: std::mem::replace(value, tree::object()) };
    let result = converter.apply(section, Some(&section.root), &Vec::new(), None);
    *value = converter.made;
    if release == "R3" && kind == "Dosage" {
        steps::join_rate(value);
    }
    result
}

/// The values of extensions and those in definitions of elements are converted wherever they are.
pub fn convert_extensions(node: &mut Node, release: Release) -> Result<(), String> {
    match &mut node.kind {
        Kind::Array(a) => return a.items.iter_mut().try_for_each(|n| convert_extensions(n, release)),
        Kind::Object(o) => o.props.iter_mut().filter(|p| p.name != "contained").try_for_each(|p| convert_extensions(&mut p.value, release))?,
        _ => return Ok(()),
    }
    const CHOICES: [&str; 5] = ["defaultValue", "fixed", "pattern", "minValue", "maxValue"];
    // Most objects have none of these.
    let names = || node.as_object().into_iter().flat_map(|o| &o.props).map(|p| tree::plain(&p.name));
    if !names().any(|n| matches!(n, "extension" | "modifierExtension" | "example") || CHOICES.iter().any(|c| n.starts_with(c))) {
        return Ok(());
    }
    if release == Release::R4 {
        restored::state_type(node);
    }
    for name in ["extension", "modifierExtension"] {
        if node.list(name).is_empty() {
            continue;
        }
        for extension in tree::list_mut(node, name) {
            if release == Release::R4 {
                steps::lost_value(extension, "value", "Extension.value");
            }
            convert_choice(extension, "value", release)?;
        }
    }
    for name in CHOICES {
        convert_choice(node, name, release)?;
    }
    if node.list("example").iter().any(|e| tree::choice(e, "value").is_some()) {
        tree::list_mut(node, "example").iter_mut().try_for_each(|e| convert_choice(e, "value", release))?;
    }
    Ok(())
}

/// Converts a value that can have any type.
fn convert_choice(node: &mut Node, name: &str, release: Release) -> Result<(), String> {
    let Some(value) = tree::choice(node, name) else { return Ok(()) };
    let (property, kind) = (value.property.to_string(), value.type_name.to_string());
    tree::get_mut(node, &property).map_or(Ok(()), |value| convert_type(value, &kind, release))
}

impl Converter {
    /// Converts what is in the object that went to a place. `known` is what the section says about it. An object
    /// whose place is that of its parent is `source`, and not there yet.
    fn apply(&mut self, section: &'static Section, known: Option<&'static Place>, at: &Spot, source: Option<Node>) -> Result<(), String> {
        let is_there = source.is_none();
        let mut properties = self.take_properties(section, known, at, source);
        match known.map(|p| &p.order).filter(|o| !o.is_empty()) {
            Some(order) => self.put_in_order(order, &mut properties, at, is_there),
            None => modifiers_first(&mut properties),
        }
        for mut property in properties {
            if property.name == "." {
                property.values.into_iter().filter_map(|v| v.value).for_each(|e| tree::add_extension(node_at(&mut self.made, at), e));
                continue;
            }
            if property.is_list && !property.stay {
                property.shift = find(&self.made, at).map_or(0, |n| tree::primitives(n, &property.name).len());
            }
            for (i, value) in property.values.iter().enumerate() {
                self.convert_value(section, &property, i, value, at)?;
            }
        }
        let Some(place) = known.filter(|p| !p.restored.is_empty() && restored::is_needed(node_at(&mut self.made, at), &p.restored)) else { return Ok(()) };
        let of = self.made.str_at("resourceType").unwrap_or(self.kind).to_string();
        let class = at.iter().try_fold(of.as_str(), |class, (name, _)| model::class_in(class, name));
        let Some(class) = class.map(str::to_string) else { return Ok(()) };
        let unwritten = restored::restore(node_at(&mut self.made, at), section.name, place.path, &class, &place.restored, self.release == "R4")?;
        self.unwritten = self.unwritten.take().or(unwritten);
        Ok(())
    }

    /// Sorts the properties; one that has no turn keeps its place. What stays where it is, but behind what others become, is taken out for its turn. The
    /// extensions at the place are those of another object if this one goes into its parent.
    fn put_in_order(&mut self, order: &[&str], properties: &mut Vec<Moving>, at: &Spot, has_extensions: bool) {
        let is = |n: &str, name: &str| n.strip_suffix("[x]").map_or(n == name, |n| name.strip_prefix(n).is_some_and(|t| t.starts_with(char::is_uppercase)));
        let turn = |name: &str| order.iter().position(|n| is(n, name)).unwrap_or(order.len());
        let Some(first) = properties.iter().map(|p| turn(&p.name)).min() else { return };
        let object = node_at(&mut self.made, at);
        for property in properties.iter_mut().filter(|p| p.stay && p.is_list && (first + 1..order.len()).contains(&turn(&p.name))) {
            tree::remove_element(object, &property.name);
            property.stay = false;
        }
        let (mut listed, others): (Vec<(usize, Moving)>, Vec<(usize, Moving)>) =
            std::mem::take(properties).into_iter().enumerate().partition(|(_, p)| turn(&p.name) < order.len());
        let places: Vec<usize> = listed.iter().map(|(i, _)| *i).collect();
        listed.sort_by_key(|(_, p)| turn(&p.name));
        let mut all: Vec<(usize, Moving)> = places.into_iter().zip(listed.into_iter().map(|(_, p)| p)).chain(others).collect();
        all.sort_by_key(|(i, _)| *i);
        properties.extend(all.into_iter().map(|(_, p)| p));
        let own = turn(".");
        if has_extensions && (first + 1..order.len()).contains(&own) {
            let own_ones = tree::remove(object, "extension").and_then(|n| n.as_array().map(<[Node]>::to_vec)).unwrap_or_default();
            let values = own_ones.into_iter().map(|e| Primitive { value: Some(e), extra: None }).collect();
            let place = properties.iter().position(|p| (own + 1..order.len()).contains(&turn(&p.name))).unwrap_or(properties.len());
            properties.insert(place, Moving { name: ".".into(), place: None, is_list: true, values, stay: false, shift: 0 });
        }
        modifiers_first(properties);
    }

    /// The properties of an object that have rules. Those that do not all stay are taken out.
    fn take_properties(&mut self, section: &'static Section, known: Option<&'static Place>, at: &Spot, mut source: Option<Node>) -> Vec<Moving> {
        let is_moved = source.is_some();
        if !is_moved && known.is_none() {
            return Vec::new();
        }
        let release = self.release;
        let object = source.as_mut().unwrap_or_else(|| node_at(&mut self.made, at));
        // One that stays as it is can still have its turn among others.
        let is_ordered = known.is_some_and(|k| !k.order.is_empty());
        let is_changing = |n: &str, value: &Node| {
            known.and_then(|k| k.inner(n)).is_some_and(|k| k.has_rules() && (is_ordered || k.is_changing(release, section, value)))
        };
        let mut names: Vec<String> = Vec::new();
        for p in object.as_object().into_iter().flat_map(|o| &o.props) {
            let n = tree::plain(&p.name);
            if (is_moved || is_changing(n, &p.value)) && !names.iter().any(|known| known == n) {
                names.push(n.to_string());
            }
        }
        let mut moving = Vec::new();
        for name in names {
            let place = known.and_then(|k| k.inner(&name));
            let is_list = [name.as_str(), &format!("_{name}")].iter().any(|n| object.get(n).is_some_and(|v| v.as_array().is_some()));
            let mut values = tree::primitives(object, &name);
            if let Some(place) = place {
                // Java makes no extension of an entry in which there is nothing.
                if is_list && !place.is_kept && values.iter().any(is_nothing) && place.find(0, &values[0]).0.is_some_and(Rule::makes_extension) {
                    values.retain(|v| !is_nothing(v));
                }
                // The first is the first that has something, if the others go elsewhere.
                if !place.later.is_empty() {
                    values.drain(..values.iter().position(|v| !is_nothing(v)).unwrap_or(values.len()));
                }
            }
            let stay = !is_moved && values.iter().enumerate().all(|(i, v)| place.and_then(|p| p.find(i, v).0).is_none_or(|r| matches!(r.said, Said::Stays)));
            if !stay {
                tree::remove_element(object, &name);
            }
            moving.push(Moving { name, place, is_list, values, stay, shift: 0 });
        }
        moving
    }

    /// Converts the value of a property, one of several if that is a list, and what is in it.
    fn convert_value(&mut self, section: &'static Section, property: &Moving, i: usize, value: &Primitive, at: &Spot) -> Result<(), String> {
        let Moving { name, place: known, is_list, shift, .. } = property;
        let (rule, described) = known.map_or((None, None), |p| p.find(i, value));
        let own = rule.and_then(|r| r.own.as_deref());
        let own = own.map(|targets| Own { targets, has_modifiers: known.and_then(|p| p.inner("modifierExtension")).is_none_or(|p| p.rules.is_empty()) });
        let mut same = at.clone();
        same.push((name.clone(), is_list.then_some(shift + i)));
        let mut late: &[Target] = &[];
        let place = match rule.map(|r| &r.said) {
            Some(Said::Stops(_)) if is_nothing(value) => None,
            Some(Said::Stops(message)) if message.contains(".setModelContext(") => {
                self.unwritten.get_or_insert_with(|| message.to_string());
                None
            }
            Some(Said::Stops(message)) => return Err(message.replace("'$'", &format!("'{}'", value.text().unwrap_or("null")))),
            // A code that has nothing but its value is lost, and else Java writes one that means none.
            Some(Said::Goes(targets)) if targets.is_empty() && rule.is_some_and(|r| r.is_for(value)) && value.extra.is_some() => {
                put(&mut self.made, &same, Primitive { value: Some(tree::string("?")), ..value.clone() });
                None
            }
            // In a list there is still an entry, though it has lost its extensions.
            Some(Said::Goes(targets)) if targets.is_empty() && *is_list && value.value.is_none() => {
                if i > 0 && known.is_some_and(|p| !p.later.is_empty()) {
                    return Ok(());
                }
                if let Some((up, steps)) = known.and_then(Place::new_entry) {
                    let spot = self.spot(&at[..at.len().saturating_sub(up)], steps, &mut HashMap::new());
                    put(&mut self.made, &spot, Primitive::default());
                }
                None
            }
            Some(Said::Goes(targets)) => {
                let split = targets.iter().position(Target::is_late).unwrap_or(targets.len());
                late = &targets[split..];
                self.place(name, &targets[..split], value, at, own, i > 0)
            }
            said => {
                if !property.stay {
                    put(&mut self.made, &same, value.clone());
                }
                if let (Some(_), Some(own)) = (said, own) {
                    let taken = own.take(node_at(&mut self.made, &same));
                    self.put_own(taken, own.targets, at, &mut HashMap::new());
                }
                Some(same)
            }
        };
        if let (Some(place), Some(object)) = (place, value.value.as_ref().filter(|v| v.as_object().is_some())) {
            // What went into its parent is not there as an object.
            let source = at.starts_with(&place).then(|| own.map_or_else(|| object.clone(), |own| own.without(object)));
            let rules = match described {
                Some(Described::Here) => Some((section, *known)),
                Some(Described::Like(other)) => Some((section, section.root.at(other))),
                Some(Described::Type(kind)) => self::section(self.release, kind).map(|s| (s, Some(&s.root))),
                None => None,
            };
            match (rules, source) {
                (Some((section, known)), source) => self.apply(section, known, &place, source)?,
                (None, Some(source)) => put(&mut self.made, &place, Primitive { value: Some(source), extra: None }),
                (None, None) => {}
            }
        }
        if !late.is_empty() {
            self.place(name, late, value, at, None, false);
        }
        Ok(())
    }

    /// Puts the extensions and the id of an object where they belong.
    fn put_own(&mut self, taken: Node, own: &[Target], parent: &Spot, lengths: &mut HashMap<String, usize>) {
        if tree::is_empty(&taken) {
            return;
        }
        for target in own {
            let spot = self.spot(&parent[..parent.len().saturating_sub(target.up)], &target.steps, lengths);
            let value = if let What::Constant(c) = &target.what { c.clone() } else { taken.clone() };
            put(&mut self.made, &spot, Primitive { value: Some(value), extra: None });
        }
    }

    /// Where these steps lead from an object. `lengths` has how many entries the lists had before.
    fn spot(&self, parent: &[(String, Option<usize>)], steps: &[(&'static str, Entry)], lengths: &mut HashMap<String, usize>) -> Spot {
        let mut spot = parent.to_vec();
        for (name, entry) in steps {
            // Values and their extensions are one list.
            let plain = tree::plain(name);
            let count = || find(&self.made, &spot).map_or(0, |h| tree::primitives(h, plain).len());
            let index = match entry {
                Entry::Single => None,
                Entry::Last => Some(count().saturating_sub(1)),
                Entry::Late => Some(*lengths.entry(format!("{spot:?}.{plain}")).or_insert_with(count)),
                Entry::New(n) => Some(*lengths.entry(format!("{spot:?}.{plain}")).or_insert_with(count) + n),
            };
            spot.push((name.to_string(), index));
        }
        spot
    }

    /// The last extension is only meant if it has the address that the rule gives it. Else there is a new one.
    fn own_entry(&mut self, target: &Target, parent: &Spot) {
        let (What::Constant(url), [steps @ .., (list, Entry::Last), ("url", Entry::Single)]) = (&target.what, target.steps.as_slice()) else { return };
        let holder = self.spot(&parent[..parent.len().saturating_sub(target.up)], steps, &mut HashMap::new());
        let last = find(&self.made, &holder).and_then(|h| h.list(list).last()?.get("url").cloned());
        if last.is_some_and(|l| !tree::same(&l, url)) {
            tree::list_mut(node_at(&mut self.made, &holder), list).push(tree::object());
        }
    }

    /// Puts a value and its constants where they belong. Returns where the value went.
    /// The entry of a list replaces those before it if the place is for one.
    #[allow(clippy::too_many_arguments)]
    fn place(&mut self, name: &str, targets: &[Target], value: &Primitive, parent: &Spot, own: Option<Own>, is_later: bool) -> Option<Spot> {
        let mut lengths: HashMap<String, usize> = HashMap::new();
        let mut extra = value.extra.clone().filter(|_| !targets.iter().any(|t| matches!(t.what, What::Extensions)));
        // A code that goes into an extension on its successor leaves there what it had before.
        let companion = format!("_{name}");
        if let Some(kept) = extra.take_if(|_| targets.iter().any(|t| t.steps.len() > 1 && t.steps[0].0 == companion)) {
            let mut spot = parent.to_vec();
            spot.push((companion, None));
            put(&mut self.made, &spot, Primitive { value: Some(kept), extra: None });
        }
        targets.iter().for_each(|t| self.own_entry(t, parent));
        // Another code in the same place has the extensions of the first one.
        let is_code_only = targets.iter().all(|t| matches!(t.what, What::Constant(_)));
        let is_object = value.value.as_ref().is_some_and(|v| v.as_object().is_some());
        // What goes to a place as a whole has its extensions there.
        let is_kept = targets.iter().any(|t| matches!(t.what, What::All));
        let mut whole = None;
        for target in targets {
            let spot = self.spot(&parent[..parent.len().saturating_sub(target.up)], &target.steps, &mut lengths);
            if is_object && matches!(target.what, What::All) && parent.starts_with(&spot) {
                // The caller puts what is in it into its parent.
                whole = Some(spot);
                continue;
            }
            let is_same = is_code_only && value.value.is_some() && target.up == 0 && target.steps.len() == 1 && target.steps[0].0 == name;
            let what = match &target.what {
                What::Constant(c) if is_same => Some(Primitive { value: Some(c.clone()), extra: extra.clone() }),
                What::All => Some(Primitive { value: value.value.clone(), extra: extra.clone() }),
                What::Extensions if target.steps.first().is_some_and(|(name, _)| *name == "-") => None,
                What::Extensions => Some(Primitive { value: value.extra.clone(), extra: None }),
                What::Constant(c) => Some(Primitive { value: Some(c.clone()), extra: None }),
                What::Text => Some(Primitive { value: value.text().map(tree::string), extra: extra.clone() }),
                What::Day => Some(Primitive { value: value.text().and_then(|t| t.split('T').next()).map(tree::string), extra: extra.clone() }),
                What::Part(names) => part(value, names).map(|p| Primitive { extra: p.extra.filter(|_| own.is_none() && !is_kept), ..p }),
            };
            let is_entry = target.steps.last().is_some_and(|(_, e)| matches!(e, Entry::New(_)));
            let is_reference = matches!(&target.what, What::Part(names) if *names == ["reference"]);
            // A reference without an address is an entry of the list too.
            if let Some(what) = what.or((is_reference && is_entry).then(Primitive::default)) {
                if is_later && matches!(target.what, What::All) && target.up == 0 && !target.steps.is_empty() && target.steps.iter().all(|(_, e)| *e == Entry::Single) {
                    if let Some((last, holder)) = spot.split_last() {
                        tree::remove_element(node_at(&mut self.made, holder), &last.0);
                    }
                }
                put(&mut self.made, &spot, what);
            }
            if matches!(target.what, What::All) && whole.is_none() {
                whole = Some(spot);
            }
        }
        if let Some(own) = own {
            let taken = match (&whole, &value.value) {
                // The object that went into its parent is not there.
                (Some(spot), Some(v)) if is_object && parent.starts_with(spot) => own.take(&mut v.clone()),
                (Some(spot), _) => own.take(node_at(&mut self.made, spot)),
                (None, Some(v)) => own.take(&mut v.clone()),
                _ => tree::object(),
            };
            self.put_own(taken, own.targets, parent, &mut lengths);
        }
        whole
    }
}

/// The modifying extensions follow the others at once.
fn modifiers_first(properties: &mut Vec<Moving>) {
    if let Some(at) = properties.iter().position(|p| p.name == "modifierExtension") {
        let modifiers = properties.remove(at);
        let own = properties.iter().position(|p| p.name == ".").map_or(0, |i| i + 1);
        properties.insert(own, modifiers);
    }
}

/// An element in a value, if it is there. What was a reference and is an address keeps the extensions.
fn part(value: &Primitive, names: &[&str]) -> Option<Primitive> {
    let (last, before) = names.split_last()?;
    let holder = before.iter().try_fold(value.value.as_ref()?, |n, name| n.get(name))?;
    let mut found = tree::primitives(holder, last).into_iter().next().unwrap_or_default();
    if names == ["reference"] {
        let kept = ["id", "extension"].iter().filter_map(|n| Some((*n, holder.get(n)?.clone())));
        found.extra = Some(tree::with(&kept.collect::<Vec<_>>())).filter(|e| !tree::is_empty(e));
    }
    (found != Primitive::default()).then_some(found)
}

fn find<'n>(root: &'n Node, spot: &Spot) -> Option<&'n Node> {
    spot.iter().try_fold(root, |node, (name, index)| match index {
        None => node.get(name),
        Some(i) => node.get(name)?.as_array()?.get(*i),
    })
}

/// The object at a place, which is created if there is none.
fn node_at<'n>(root: &'n mut Node, spot: &[(String, Option<usize>)]) -> &'n mut Node {
    spot.iter().fold(root, |node, (name, index)| match index {
        None => tree::child_mut(node, name),
        Some(i) => {
            let list = tree::list_mut(node, name);
            while list.len() <= *i {
                list.push(tree::object());
            }
            if matches!(list[*i].kind, Kind::Null) {
                list[*i] = tree::object();
            }
            &mut list[*i]
        }
    })
}

/// Puts a value at a place. Of an object that is there already, what the value does not have is kept.
fn put(root: &mut Node, spot: &Spot, value: Primitive) {
    let Some(((name, index), holder)) = spot.split_last() else { return };
    let holder = node_at(root, holder);
    if let Some(Node { kind: Kind::Object(o), .. }) = value.value {
        let target = node_at(holder, &[(name.clone(), *index)]);
        for p in o.props {
            tree::set(target, &p.name, p.value);
        }
        return;
    }
    let Some(i) = index else {
        if let Some(v) = value.value {
            tree::set(holder, name, v);
        }
        if let Some(e) = value.extra {
            tree::set(holder, &format!("_{name}"), e);
        }
        return;
    };
    let mut all = tree::primitives(holder, name);
    all.resize_with(all.len().max(i + 1), Primitive::default);
    all[*i] = value;
    tree::set_primitives(holder, name, all);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn try_convert(rules: &'static str, source: &str) -> Result<Node, String> {
        let lazy = Lazy { name: "Some", successor: None, text: rules, read: OnceLock::new() };
        let mut converter = Converter { release: "R4", kind: "", unwritten: None, made: json::parse(source).unwrap() };
        let section: &'static Section = Box::leak(Box::new(lazy.parse()));
        converter.apply(section, Some(&section.root), &Vec::new(), None).map(|_| converter.made)
    }

    fn assert_converted(rules: &'static str, source: &str, wanted: &str) {
        let made = try_convert(rules, source).unwrap();
        assert!(tree::same(&made, &json::parse(wanted).unwrap()), "{rules}\n{source}\n{made:?}");
    }

    #[test]
    fn values_move_with_their_extensions() {
        assert_converted("a > b", r#"{"a": "x", "_a": {"id": "i"}}"#, r#"{"b": "x", "_b": {"id": "i"}}"#);
        assert_converted("a > b[0].c", r#"{"a": ["x", "y"]}"#, r#"{"b": [{"c": "x"}, {"c": "y"}]}"#);
        assert_converted("a > -", r#"{"a": "x", "z": 1}"#, r#"{"z": 1}"#);
        assert_converted("a.b > ^c", r#"{"a": {"b": "x", "d": "y"}}"#, r#"{"a": {"d": "y"}, "c": "x"}"#);
        assert_converted("a > - = extension($) ; b", r#"{"a": "x", "_a": {"id": "i"}}"#, r#"{"b": "x"}"#);
    }

    #[test]
    fn a_code_has_rules_of_its_own() {
        const RULES: &str = "a=x|y > b=\"new\"\na=? > c = extension($)\na > b";
        assert_converted(RULES, r#"{"a": "x"}"#, r#"{"b": "new"}"#);
        assert_converted(RULES, r#"{"a": "z"}"#, r#"{"b": "z"}"#);
        assert_converted(RULES, r#"{"_a": {"id": "i"}}"#, r#"{"c": {"id": "i"}}"#);
    }

    #[test]
    fn an_object_can_go_into_its_parent() {
        // The element that it has by the same name is another one.
        assert_converted("a > .\na.code > b", r#"{"code": "own", "a": {"code": "x", "c": "y"}}"#, r#"{"code": "own", "b": "x", "c": "y"}"#);
        assert_converted("a > .\na.c > d\na^ > -", r#"{"a": {"id": "i", "b": "x"}}"#, r#"{"b": "x"}"#);
    }

    #[test]
    fn values_after_the_first_can_go_elsewhere() {
        assert_converted("a > b\na* > c[0].d ; c[0].e=\"k\"", r#"{"a": ["x", "y"]}"#, r#"{"b": "x", "c": [{"d": "y", "e": "k"}]}"#);
    }

    #[test]
    fn entries_have_an_order() {
        // One for what is in the element comes before that for the element.
        const LATE: &str = "a > e[0] ; e[=].e[+].u=\"late\"\na.b > e[0].v";
        assert_converted(LATE, r#"{"a": {"b": "x"}}"#, r#"{"e": [{"e": [{"v": "x"}, {"u": "late"}]}]}"#);
        const AFTER: &str = ". order b . a\na > extension[0].v\nb > extension[0].v";
        assert_converted(AFTER, r#"{"a": "1", "b": "2", "extension": [{"v": "own"}]}"#, r#"{"extension": [{"v": "2"}, {"v": "own"}, {"v": "1"}]}"#);
    }

    /// Java 7.0.10 writes such a dosage back with both (tests/commands/snapshot-R3).
    #[test]
    fn a_dose_and_its_rate_stay_together() {
        let mut dosage = crate::json::parse(r#"{"doseQuantity": {"value": 3}, "rateRange": {"low": {"value": 4}}}"#).unwrap();
        convert_type(&mut dosage, "Dosage", Release::R3).unwrap();
        let [both] = dosage.list("doseAndRate") else { panic!("{dosage:?}") };
        assert!(both.get("doseQuantity").is_some() && both.get("rateRange").is_some());
    }

    #[test]
    fn java_stops_at_some_elements() {
        assert_eq!(try_convert("a=x ! no x\na > b", r#"{"a": "x"}"#).unwrap_err(), "no x");
        assert!(try_convert("a=x ! no x\na > b", r#"{"a": "y"}"#).is_ok());
    }

    #[test]
    fn all_sections_can_be_read() {
        let headings = TEXT.split("\n\n").filter(|s| s.starts_with('R')).map(|s| s.lines().next().unwrap_or(s));
        for heading in headings {
            let (release, name) = heading.split(" > ").next().and_then(|h| h.split_once(' ')).unwrap();
            assert!(section(release, name).is_some(), "{heading}");
        }
    }
}
