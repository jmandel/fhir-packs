//! Questionnaires as data, in the R6 shape that definitions are converted to.

use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::text::ParseNumber;
use crate::json::Node;
use crate::package::PackageInfo;
use crate::tree::{self, Choice};
use crate::validator::node::El;
use crate::validator::Failure;
use std::collections::HashMap;
use std::sync::Arc;

pub const ITEM_TYPE: &str = "http://hl7.org/fhir/4.0/StructureDefinition/extension-questionnaire.item.type";

/// The questionnaire that a response answers.
pub struct Source {
    pub node: Arc<Node>,
    pub package: Option<Arc<PackageInfo>>,
    /// The response that contains the questionnaire, with its path.
    pub container: Option<(El, String)>,
}

/// An item of a questionnaire. Items are the same if they are in the same place.
#[derive(Debug, Clone, Copy)]
pub struct Question<'q>(pub &'q Node);

impl PartialEq for Question<'_> {
    fn eq(&self, other: &Question) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

/// The items of a questionnaire or of an item.
pub fn items(node: &Node) -> impl Iterator<Item = Question<'_>> {
    node.list("item").iter().map(Question)
}

/// Extensions with this URL. As in Java, modifier extensions count for an item, and come last, and not for a resource.
pub fn extensions<'q, 'u>(node: &'q Node, url: &'u str) -> impl Iterator<Item = &'q Node> + use<'q, 'u> {
    let modifiers = if node.get("resourceType").is_some() { &[][..] } else { node.list("modifierExtension") };
    let all = node.list("extension").iter().chain(modifiers);
    all.filter(move |e| e.str_at("url") == Some(url))
}

/// The first extension with this URL, as Java's `ExtensionHelper` finds it: among modifier extensions first.
pub fn extension<'q>(node: &'q Node, url: &str) -> Option<&'q Node> {
    let mut all = node.list("modifierExtension").iter().chain(node.list("extension"));
    all.find(|e| e.str_at("url") == Some(url))
}

/// The value of an extension.
pub fn value(extension: &Node) -> Option<Choice<'_>> {
    tree::choice(extension, "value")
}

/// Finds an item by its link id, at any depth.
pub fn find<'q>(node: &'q Node, link_id: &str) -> Option<Question<'q>> {
    items(node).find_map(|q| if q.link_id() == Some(link_id) { Some(q) } else { find(q.0, link_id) })
}

/// Where the items of a questionnaire are. A response asks for each of its items, and each condition for two.
#[derive(Default)]
pub struct Index<'q> {
    /// The first item with a link id, as [`find`] gives it.
    first: HashMap<&'q str, Question<'q>>,
    /// The item that holds another one.
    holders: HashMap<*const Node, Question<'q>>,
}

impl<'q> Index<'q> {
    pub fn new(questionnaire: &'q Node) -> Self {
        let mut index = Self::default();
        index.add(questionnaire, None);
        index
    }

    fn add(&mut self, node: &'q Node, holder: Option<Question<'q>>) {
        for item in items(node) {
            if let Some(link) = item.link_id() {
                self.first.entry(link).or_insert(item);
            }
            if let Some(holder) = holder {
                self.holders.insert(item.0, holder);
            }
            self.add(item.0, Some(item));
        }
    }

    pub fn find(&self, link_id: &str) -> Option<Question<'q>> {
        self.first.get(link_id).copied()
    }

    /// The item itself, and those that it is in, from the inside out.
    fn around(&self, item: Question<'q>) -> impl Iterator<Item = Question<'q>> + use<'_, 'q> {
        std::iter::successors(Some(item), |i| self.holders.get(&std::ptr::from_ref(i.0)).copied())
    }

    /// The innermost item that has both, or is one of them and has the other.
    pub fn common_group(&self, a: Question<'q>, b: Question<'q>) -> Option<Question<'q>> {
        self.around(a).find(|group| self.around(b).any(|other| other == *group))
    }
}

impl<'q> Question<'q> {
    pub fn link_id(self) -> Option<&'q str> {
        self.0.str_at("linkId")
    }

    /// The type, or `?` for one that has no current equivalent.
    pub fn kind(self) -> Option<&'q str> {
        let is_old = || tree::extra(self.0, "type").and_then(|t| tree::extension_text(t, ITEM_TYPE)).is_some();
        self.0.str_at("type").filter(|t| !t.is_empty()).or_else(|| is_old().then_some("?"))
    }

    pub fn is_group(self) -> bool {
        self.kind() == Some("group")
    }

    fn is_true(self, name: &str) -> bool {
        self.0.get(name).and_then(Node::primitive_text) == Some("true")
    }

    pub fn required(self) -> bool {
        self.is_true("required")
    }

    pub fn repeats(self) -> bool {
        self.is_true("repeats")
    }

    pub fn max_length(self) -> Option<i32> {
        self.0.get("maxLength")?.primitive_text()?.parse_number().ok()
    }

    /// What answers can be besides the options.
    pub fn constraint(self) -> &'q str {
        self.0.str_at("answerConstraint").unwrap_or("optionsOnly")
    }

    pub fn value_set(self) -> Option<&'q str> {
        self.0.str_at("answerValueSet").filter(|s| !s.is_empty())
    }

    pub fn options(self) -> &'q [Node] {
        self.0.list("answerOption")
    }

    pub fn extension(self, url: &str) -> Option<&'q Node> {
        extension(self.0, url)
    }

    /// The extension with a URL, of which there may be one.
    pub fn single(self, url: &str) -> Result<Option<&'q Node>, String> {
        let mut all = extensions(self.0, url);
        match (all.next(), all.next()) {
            (_, Some(_)) => Err(format!("Url {url} must have only one match")),
            (first, None) => Ok(first),
        }
    }

    /// The number in an extension, or -1 if it is not there. Java fails if it has another type.
    pub fn integer(self, url: &str) -> Result<i32, Failure> {
        let Some(extension) = self.extension(url) else { return Ok(-1) };
        let value = value(extension);
        if let Some(v) = value.filter(|v| v.text().is_none()) {
            // Java unboxes what is not there.
            match v.type_name {
                "integer" => return Err(no_number("java.lang.Integer", "IntegerType").into()),
                "decimal" => return Err(no_number("java.math.BigDecimal", "DecimalType").into()),
                _ => {}
            }
        }
        let number = value.and_then(|v| match v.type_name {
            "integer" => v.text()?.parse_number().ok(),
            // `BigDecimal.intValue`, which leaves out what does not fit.
            "decimal" => Some(BigDecimal::parse(v.text()?)?.low_bits() as i32),
            _ => None,
        });
        number.ok_or_else(|| Failure::Fatal(format!("Unable to read extension {url} as an integer")))
    }
}

fn no_number(class: &str, element: &str) -> String {
    format!(
        "Cannot invoke \"{class}.intValue()\" because the return value of \"org.hl7.fhir.model.core.{element}.getValue()\" is null"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn finds_the_group_two_questions_share() {
        let q = parse(
            r#"{"item":[{"linkId":"g","item":[{"linkId":"a"},{"linkId":"h","item":[{"linkId":"b"},{"linkId":"c"}]}]},{"linkId":"d"}]}"#,
        )
        .unwrap();
        let index = Index::new(&q);
        let item = |id| index.find(id).unwrap();
        let shared = |a, b| index.common_group(item(a), item(b)).and_then(|g| g.link_id());
        assert_eq!(shared("b", "c"), Some("h"));
        assert_eq!(shared("a", "c"), Some("g"));
        assert_eq!(shared("h", "b"), Some("h"));
        assert_eq!(shared("a", "d"), None);
        assert_eq!(shared("d", "d"), Some("d"));
    }

    #[test]
    fn an_index_finds_the_first_item_with_an_id() {
        let q = parse(r#"{"item":[{"linkId":"g","item":[{"linkId":"a","text":"1"},{"text":"2"}]},{"linkId":"a","text":"3"},{"linkId":"g","text":"4"}]}"#).unwrap();
        let index = Index::new(&q);
        for id in ["g", "a", "b"] {
            assert!(index.find(id) == find(&q, id), "{id}");
        }
    }

    /// In R6 an empty text stays in a definition: a type without a value is none, but an option with an empty text is a text.
    #[test]
    fn empty_types_and_options() {
        let q = parse(r#"{"item":[{"linkId":"a","type":"","answerOption":[{"valueString":""}]}]}"#).unwrap();
        let a = find(&q, "a").unwrap();
        assert_eq!(a.kind(), None);
        let option = &a.options()[0];
        assert!(tree::choice(option, "value").is_none());
        assert_eq!(tree::stated_choice(option, "value").and_then(|v| v.text()), Some(""));
    }

    /// `ExtensionUtilities.readStringExtension` and its like give the modifier extension where both are there.
    #[test]
    fn modifier_extensions_come_first() {
        let q = parse(r#"{"extension":[{"url":"u","valueInteger":1}],"modifierExtension":[{"url":"u","valueInteger":2}]}"#).unwrap();
        assert_eq!(Question(&q).integer("u"), Ok(2));
        assert!(Question(&q).single("u").is_err());
    }

    /// `limit-without-a-value` in docs/adjudications.json: for the limits of a question ours fails as Java does.
    #[test]
    fn a_limit_without_a_value_is_no_number() {
        let integer = |value: &str| {
            let q = parse(&format!(r#"{{"item":[{{"linkId":"a","extension":[{{"url":"http://x/most"{value}}}]}}]}}"#)).unwrap();
            find(&q, "a").unwrap().integer("http://x/most")
        };
        assert_eq!(integer(r#","valueInteger":3"#), Ok(3));
        assert!(integer(r#","_valueInteger":{"id":"x"}"#).unwrap_err().text().contains("IntegerType.getValue()"));
        assert!(integer(r#","_valueDecimal":{"id":"x"}"#).unwrap_err().text().contains("BigDecimal.intValue()"));
        let refused = Failure::Fatal("Unable to read extension http://x/most as an integer".into());
        assert_eq!(integer("").unwrap_err(), refused);
        assert_eq!(integer(r#","valueString":"3""#).unwrap_err(), refused);
    }
}
