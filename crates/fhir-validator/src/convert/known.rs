//! What Java's parser of each release reads of a definition, from `tools/known_elements.py`. They pass over anything else,
//! also over an element that a later release has.

use super::Release;
use crate::json::{Kind, Node};
use crate::tree;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::OnceLock;

static TABLE: &str = include_str!("../../resources/known.txt");

/// A class with its elements as in the table. For the class of all types those are their names.
struct Class {
    text: &'static str,
    elements: OnceLock<Elements>,
}

/// The names that can stand in JSON, sorted by their length and then their text.
type Elements = Vec<(String, Element)>;

#[derive(Clone, Copy)]
struct Element {
    is_list: bool,
    inner: Inner,
}

#[derive(Clone, Copy)]
enum Inner {
    Primitive,
    Resource,
    Of(&'static Class),
}

type Classes = HashMap<&'static str, Class>;

fn classes(release: Release) -> &'static Classes {
    static READ: [OnceLock<Classes>; 7] = [const { OnceLock::new() }; 7];
    let (i, label) = match release {
        Release::R3 => (0, "R3"),
        Release::R4 => (1, "R4"),
        Release::R4B => (2, "R4B"),
        Release::R5 => (3, "R5"),
        Release::R2 => (4, "R2"),
        Release::R2B => (5, "R2B"),
        Release::R6 => (6, "R6"),
    };
    let read = |line: &'static str| {
        let (releases, rest) = line.split_once(' ')?;
        let (name, text) = rest.split_once(' ').unwrap_or((rest, ""));
        releases.split(',').any(|r| r == label).then_some((name, Class { text, elements: OnceLock::new() }))
    };
    READ[i].get_or_init(|| TABLE.lines().filter_map(read).collect())
}

impl Class {
    /// What is in a property, if the parser reads that.
    fn element(&'static self, name: &str, classes: &'static Classes) -> Option<Element> {
        let elements = self.elements.get_or_init(|| self.read(classes));
        let place = elements.binary_search_by(|(n, _)| order(n, name)).ok()?;
        Some(elements[place].1)
    }

    /// The same for a name as it stands in JSON, where one that begins with _ has the id and the extensions of a primitive.
    fn property(&'static self, name: &str, classes: &'static Classes) -> Option<Element> {
        let plain = tree::plain(name);
        let own = self.element(plain, classes)?;
        if plain.len() == name.len() {
            return Some(own);
        }
        matches!(own.inner, Inner::Primitive).then_some(Element { inner: Inner::Of(classes.get("Element")?), ..own })
    }

    fn read(&self, classes: &'static Classes) -> Elements {
        let of = |class: &str| match class {
            "Resource" => Inner::Resource,
            _ => classes.get(class).map_or(Inner::Primitive, Inner::Of),
        };
        let types = || classes.get("*").into_iter().flat_map(|c| c.text.split_ascii_whitespace());
        let mut elements = Elements::new();
        for element in self.text.split_ascii_whitespace() {
            let (name, class) = element.split_once(':').unwrap_or((element, ""));
            let (name, is_list) = name.strip_suffix("[]").map_or((name, false), |n| (n, true));
            match class {
                "*" => elements.extend(types().map(|t| (format!("{name}{t}"), Element { is_list, inner: of(t) }))),
                _ => elements.push((name.to_string(), Element { is_list, inner: of(class) })),
            }
        }
        elements.sort_by(|a, b| order(&a.0, &b.0));
        elements
    }
}

fn order(a: &str, b: &str) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// What [`keep_known`] has found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// Something was removed or written in another way.
    pub is_changed: bool,
    /// Something else than a list or an object was where one belongs, or one of them where it does not. The parser stops at that. Here
    /// it was removed, so whoever builds something from the rest finds every part in the shape that it should have.
    pub is_misshapen: bool,
}

/// Removes what the parser of a release does not read of a resource, or refuses. For 1.0, 1.4 and R6 what it does not read stays.
pub fn keep_known(resource: &mut Node, release: Release) -> Found {
    let classes = classes(release);
    let is_tracking = matches!(release, Release::R4 | Release::R4B);
    let keeps_rest = matches!(release, Release::R2 | Release::R2B | Release::R6);
    let mut keeper = Keeper { classes, found: Found::default(), is_tracking, keeps_rest };
    keeper.keep(resource, Inner::Resource);
    keeper.found
}

/// What the parser of a release reads in an object, for whoever goes through the text and makes no tree.
#[derive(Clone, Copy)]
pub struct Object {
    class: &'static Class,
    classes: &'static Classes,
}

/// What belongs under a name.
pub struct Expected {
    pub is_list: bool,
    /// Nothing for a primitive.
    pub object: Option<Object>,
}

impl Object {
    /// The elements of this type. Nothing if there is no such type.
    pub fn of(type_name: &str, release: Release) -> Option<Object> {
        let classes = classes(release);
        Some(Object { class: classes.get(type_name)?, classes })
    }

    /// Nothing for a name that the parser passes over.
    pub fn under(&self, name: &str) -> Option<Expected> {
        let Element { is_list, inner } = self.class.property(name, self.classes)?;
        let object = match inner {
            Inner::Primitive => None,
            Inner::Of(class) => Some(Object { class, classes: self.classes }),
            Inner::Resource => return None,
        };
        Some(Expected { is_list, object })
    }
}

/// Java's library for JSON takes a list of one text for the text.
fn unwrap(node: &mut Node) -> bool {
    let mut is_changed = false;
    while let Kind::Array(a) = &mut node.kind {
        if !matches!(a.items.as_slice(), [only] if !matches!(only.kind, Kind::Null | Kind::Object(_))) {
            break;
        }
        *node = a.items.remove(0);
        is_changed = true;
    }
    is_changed
}

struct Keeper {
    classes: &'static Classes,
    found: Found,
    /// The parser starts with Java's `JsonTrackingParser`, see `json::tracking`.
    is_tracking: bool,
    /// What the parser passes over is not looked at, and stays.
    keeps_rest: bool,
}

impl Keeper {
    /// Whether the element has its shape.
    fn element(&mut self, node: &mut Node, Element { is_list, inner }: Element) -> bool {
        if let (Kind::Array(a), true) = (&mut node.kind, self.is_tracking) {
            // JAVA-BUG(boolean-in-a-list): right would be to refuse the file.
            let count = a.items.len();
            a.items.retain(|n| !matches!(n.kind, Kind::Boolean(_)));
            self.found.is_changed |= a.items.len() < count;
        }
        if matches!(inner, Inner::Primitive) && !is_list {
            self.found.is_changed |= unwrap(node);
        }
        let is_fit = match &mut node.kind {
            Kind::Array(a) if is_list => {
                a.items.retain_mut(|n| self.keep(n, inner));
                true
            }
            Kind::Array(_) => false,
            _ => !is_list && self.keep(node, inner),
        };
        self.fits(is_fit)
    }

    /// Whether an item has its shape.
    fn keep(&mut self, node: &mut Node, inner: Inner) -> bool {
        let classes = self.classes;
        let class = match inner {
            Inner::Primitive => {
                self.found.is_changed |= unwrap(node);
                return self.fits(!matches!(node.kind, Kind::Object(_) | Kind::Array(_)));
            }
            Inner::Of(class) => Some(class),
            // Another type of resource is an error elsewhere.
            Inner::Resource => node.str_at("resourceType").and_then(|t| classes.get(t)),
        };
        // An entry with nothing in it does no harm.
        let Kind::Object(o) = &mut node.kind else { return self.fits(matches!(node.kind, Kind::Null)) };
        let Some(class) = class else { return true };
        o.props.retain_mut(|p| {
            let Some(own) = class.property(&p.name, classes) else {
                if self.keeps_rest {
                    return true;
                }
                let is_type = tree::plain(&p.name) == "resourceType" && matches!(inner, Inner::Resource);
                self.found.is_changed |= !is_type;
                return is_type;
            };
            self.element(&mut p.value, own)
        });
        true
    }

    fn fits(&mut self, is_fit: bool) -> bool {
        self.found.is_misshapen |= !is_fit;
        is_fit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(source: &str, release: Release) -> String {
        let mut node = crate::json::parse(source).unwrap();
        let found = keep_known(&mut node, release);
        assert_eq!(found.is_changed, node.to_string() != source);
        node.to_string()
    }

    #[test]
    fn elements_of_other_releases_are_passed_over() {
        let of_r4 = r#"{"resourceType":"Questionnaire","item":[{"linkId":"1","answerOption":[{"valueTime":"10:00:00"}]}]}"#;
        assert_eq!(kept(of_r4, Release::R3), r#"{"resourceType":"Questionnaire","item":[{"linkId":"1"}]}"#);
        assert_eq!(kept(of_r4, Release::R4), of_r4);
        let of_r3 = of_r4.replace("answerOption", "option");
        assert_eq!(kept(&of_r3, Release::R3), of_r3);
        assert!(!kept(&of_r3, Release::R4B).contains("option"));
    }

    #[test]
    fn a_choice_has_the_types_of_the_release() {
        let source = r#"{"resourceType":"Patient","extension":[{"url":"a","valueCodeableReference":{"id":"x"}},{"url":"a","_valueCode":{"id":"x","b":1}}]}"#;
        assert!(kept(source, Release::R5).contains("valueCodeableReference"));
        assert!(!kept(source, Release::R4).contains("valueCodeableReference"));
        assert!(kept(source, Release::R4).contains(r#""_valueCode":{"id":"x"}"#));
        assert_eq!(kept(r#"{"resourceType":"Patient","_name":[{"id":"x"}],"_gender":{"id":"x"}}"#, Release::R4), r#"{"resourceType":"Patient","_gender":{"id":"x"}}"#);
    }

    #[test]
    fn what_is_contained_is_of_its_own_type() {
        let source = r#"{"resourceType":"ValueSet","contained":[{"resourceType":"Media","type":{"text":"a"},"answerOption":1}],"scope":{"focus":"a"}}"#;
        assert_eq!(kept(source, Release::R4), r#"{"resourceType":"ValueSet","contained":[{"resourceType":"Media","type":{"text":"a"}}]}"#);
    }

    /// The parser of the release is asked about these.
    #[test]
    fn a_list_or_an_object_in_the_wrong_place_is_noticed() {
        let is_misshapen = |rest: &str| {
            let source = format!(r#"{{"resourceType":"ValueSet",{rest}}}"#);
            keep_known(&mut crate::json::parse(&source).unwrap(), Release::R4).is_misshapen
        };
        let good = [
            r#""status":"xx","date":"x","immutable":"a","name":1"#, r#""compose":{"include":[{"system":"a","filter":[{"op":"is-a"}]},null]}"#,
            r#""contained":[{"resourceType":"Patient","gender":"male"}],"_status":{"id":"a"}"#, r#""later":{"a":[1]}"#,
            r#""status":["draft"],"compose":{"include":[{"valueSet":[["a"]]}]}"#,
        ];
        assert_eq!(good.map(is_misshapen), [false; 5]);
        let odd = [
            r#""status":["draft","active"]"#, r#""compose":{"include":{"system":"a"}}"#, r#""compose":[{}]"#, r#""compose":"a""#, r#""identifier":["a"]"#,
            r#""identifier":null"#, r#""name":{"a":1}"#, r#""_status":"a""#, r#""_status":[{"id":"a"}]"#, r#""contained":["a"]"#,
        ];
        assert_eq!(odd.map(is_misshapen), [true; 10]);
    }

    /// Whether an element is a list differs from release to release. The parser of each is asked about these.
    #[test]
    fn each_release_has_its_own_shapes() {
        let releases = [Release::R2, Release::R2B, Release::R3, Release::R4, Release::R4B, Release::R5, Release::R6];
        let refused_in = |source: &str| -> Vec<Release> {
            let is_misshapen = |r: &Release| keep_known(&mut crate::json::parse(source).unwrap(), *r).is_misshapen;
            releases.into_iter().filter(is_misshapen).collect()
        };
        let old = [Release::R2, Release::R2B];
        let item = |definition: &str| refused_in(&format!(r#"{{"resourceType":"Questionnaire","item":[{{"definition":{definition}}}]}}"#));
        assert_eq!(item(r#"["a","b"]"#), [Release::R3, Release::R4, Release::R4B, Release::R5]);
        assert_eq!(item(r#""a""#), [Release::R6]);
        let element = |rest: &str| refused_in(&format!(r#"{{"resourceType":"StructureDefinition","differential":{{"element":[{{"path":"A",{rest}}}]}}}}"#));
        assert_eq!(element(r#""binding":{"strength":"required"}"#), []);
        assert_eq!(element(r#""binding":[{"strength":"required"}]"#), releases);
        assert_eq!(element(r#""slicing":{"discriminator":["a"]}"#), releases[2..]);
        assert_eq!(element(r#""slicing":{"discriminator":[{"path":"a"}]}"#), old);
        // One that has its own parser in R6.
        let map = |element: &str| refused_in(&format!(r#"{{"resourceType":"StructureMap","group":[{{"rule":[{{"source":[{{"element":{element}}}]}}]}}]}}"#));
        assert_eq!(map(r#"["a","b"]"#), releases[1..6]);
        assert_eq!(map(r#""a""#), [Release::R6]);
    }

    #[test]
    fn what_the_parsers_for_1_0_and_1_4_and_r6_pass_over_stays() {
        let source = r#"{"resourceType":"ValueSet","later":{"a":[1]},"compose":{"include":[{"system":"a","later":1}]}}"#;
        for release in [Release::R2, Release::R2B, Release::R6] {
            assert_eq!(kept(source, release), source);
        }
    }

    #[test]
    fn the_parser_for_r4_leaves_true_and_false_out_of_lists() {
        let source = r#"{"resourceType":"ConceptMap","identifier":{"extension":[true]},"contact":[false,{"name":"a"}]}"#;
        let read = |release| {
            let mut node = crate::json::parse(source).unwrap();
            (keep_known(&mut node, release).is_misshapen, node.to_string())
        };
        let of_r4 = r#"{"resourceType":"ConceptMap","identifier":{"extension":[]},"contact":[{"name":"a"}]}"#.to_string();
        assert_eq!([Release::R4, Release::R4B].map(read), [(false, of_r4.clone()), (false, of_r4)]);
        assert!(read(Release::R3).0 && read(Release::R5).0);
        // A simple value is then a list with nothing in it.
        let source = r#"{"resourceType":"ConceptMap","title":[true]}"#;
        assert!(keep_known(&mut crate::json::parse(source).unwrap(), Release::R4).is_misshapen);
    }

    #[test]
    fn in_a_list_null_stands_for_a_primitive_without_an_id() {
        let is_misshapen = |rest: &str| {
            let source = format!(r#"{{"resourceType":"StructureDefinition","differential":{{"element":[{{{rest}}}]}}}}"#);
            keep_known(&mut crate::json::parse(&source).unwrap(), Release::R4).is_misshapen
        };
        assert!(!is_misshapen(r#""representation":["xmlAttr","xmlText"],"_representation":[null,{"id":"a"}]"#));
        assert!(is_misshapen(r#""representation":["xmlAttr"],"_representation":["a"]"#) && is_misshapen(r#""representation":"xmlAttr""#));
    }
}
