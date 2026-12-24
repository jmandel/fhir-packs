//! Full-text and code-prefix search index over a CodeSystem's concepts.
use super::Indexed;
use crate::{concept_names::NamePostings, field, list, text_search};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub(crate) fn tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect()
}
#[derive(Default)]
pub(super) struct TextIndex {
    // (parent ordinal, index among siblings) addresses the original FHIR concept.
    locations: Vec<(Option<usize>, usize)>,
    /// By unique concept ordinal (first-seen order), the winning location in `locations`.
    concept_locations: Vec<usize>,
    /// For a packed code system (`Indexed::upload`), the winning node of each unique concept instead.
    packed_ids: Vec<u32>,
    pub(super) names: HashMap<String, NamePostings<usize>>,
    pub(super) codes: BTreeMap<String, Vec<usize>>,
}

impl TextIndex {
    pub(super) fn build(resource: &Indexed) -> Self {
        if let Some(packed) = &resource.packed {
            return Self::build_packed(resource, packed);
        }
        let mut index = Self::default();
        let default = resource.resource["language"].as_str().unwrap_or("en");
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut chosen: Vec<&Value> = Vec::new();
        let mut pending = Vec::new();
        let children = |node| list(node, "concept").iter().enumerate().rev();
        pending.extend(children(&resource.resource).map(|(i, node)| (None, i, node)));
        while let Some((parent, position, fact)) = pending.pop() {
            let code = field(fact, "code");
            if code.is_empty() {
                continue;
            }
            let location = index.locations.len();
            index.locations.push((parent, position));
            pending.extend(children(fact).map(|(i, node)| (Some(location), i, node)));
            if let Some(&slot) = seen.get(code) {
                index.concept_locations[slot] = location;
                chosen[slot] = fact;
            } else {
                let slot = chosen.len();
                seen.insert(code, slot);
                index.concept_locations.push(location);
                chosen.push(fact);
            }
        }
        for (slot, fact) in chosen.into_iter().enumerate() {
            index.add(slot, fact, default);
        }
        index.finish()
    }
    /// `build` over the nodes of a packed code system, in the same order.
    fn build_packed(resource: &Indexed, packed: &crate::packed::Packed) -> Self {
        let mut index = Self::default();
        let default = resource.resource["language"].as_str().unwrap_or("en");
        let mut seen: HashMap<String, usize> = HashMap::new();
        let (mut id, end) = (0u32, packed.len() as u32);
        while id < end {
            let node = packed.node(id);
            let code = field(&node, "code");
            if code.is_empty() {
                id = packed.after(id);
                continue;
            }
            if let Some(&slot) = seen.get(code) {
                index.packed_ids[slot] = id;
            } else {
                let slot = index.packed_ids.len();
                seen.insert(code.to_owned(), slot);
                index.packed_ids.push(id);
            }
            id += 1;
        }
        for slot in 0..index.packed_ids.len() {
            let node = packed.node(index.packed_ids[slot]);
            index.add(slot, &node, default);
        }
        index.finish()
    }
    fn add(&mut self, ordinal: usize, fact: &Value, default: &str) {
        let code = field(fact, "code");
        self.codes
            .entry(code.to_lowercase())
            .or_default()
            .push(ordinal);
        let mut add = |language: &str, name: &str| {
            if !name.is_empty() {
                self.names
                    .entry(text_search::primary(language))
                    .or_default()
                    .add(ordinal, name);
            }
        };
        add(default, field(fact, "display"));
        for designation in list(fact, "designation") {
            add(
                designation["language"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(default),
                field(designation, "value"),
            );
        }
    }
    fn finish(mut self) -> Self {
        for (language, postings) in &mut self.names {
            postings.finish(language);
        }
        self
    }
    /// An estimate of the bytes held (a B-tree entry of a code as about 80 bytes).
    pub(super) fn held_bytes(&self) -> usize {
        use crate::packed::allocation;
        allocation(self.locations.capacity() * 24)
            + allocation(self.concept_locations.capacity() * 8)
            + allocation(self.packed_ids.capacity() * 4)
            + self
                .codes
                .iter()
                .map(|(k, v)| 80 + allocation(k.capacity()) + allocation(v.capacity() * 8))
                .sum::<usize>()
            + self
                .names
                .iter()
                .map(|(k, p)| 64 + allocation(k.capacity()) + p.held_bytes())
                .sum::<usize>()
    }

    /// The node of `ordinal`, in `index` (whose `TextIndex` this is).
    pub(super) fn concept<'a>(
        &self,
        index: &'a Indexed,
        ordinal: usize,
    ) -> std::borrow::Cow<'a, Value> {
        match &index.packed {
            Some(packed) => std::borrow::Cow::Owned(packed.node(self.packed_ids[ordinal])),
            None => std::borrow::Cow::Borrowed(
                self.concept_in(&index.resource, self.concept_locations[ordinal]),
            ),
        }
    }
    fn concept_in<'a>(&self, resource: &'a Value, mut ordinal: usize) -> &'a Value {
        let mut path = Vec::new();
        loop {
            let (parent, position) = self.locations[ordinal];
            path.push(position);
            match parent {
                Some(p) => ordinal = p,
                None => break,
            }
        }
        let mut current = resource;
        for position in path.into_iter().rev() {
            current = &list(current, "concept")[position];
        }
        current
    }
}

#[cfg(test)]
mod text_tests {
    use super::super::*;
    use serde_json::json;
    fn system(concepts: Value) -> Indexed {
        Indexed::new(
            json!({"resourceType":"CodeSystem","url":"urn:text-search-test","content":"complete","language":"en","concept":concepts}),
        )
    }

    #[test]
    fn generic_search_ranks_whole_codes_displays_and_designations_then_traversal() {
        let index = system(json!([
            {"code":"X1","display":"Cardiac examination"},
            {"code":"X2","display":"Different", "designation":[{"value":"Card"}]},
            {"code":"X3","display":"Card"},
            {"code":"CARD","display":"Other"},
            {"code":"CARDS","display":"Unrelated"},
            {"code":"X4","display":"Cardiac examination"}
        ]));
        assert!(index.concept_index().text_index.get().is_none());
        assert_eq!(
            index.search("card"),
            ["CARD", "X3", "CARDS", "X2", "X1", "X4"]
        );
        assert!(index.concept_index().text_index.get().is_some());
        assert_eq!(
            index.supplement_search("card", Some("en")),
            ["X1", "X2", "X3", "X4"]
        );
    }

    #[test]
    fn only_code_starts_and_single_word_letters_match() {
        let index = system(json!([
            {"code":"X-A","display":"Burden"},
            {"code":"B.12","display":"Other"},
            {"code":"opaque","display":"Type B"},
            {"code":"I-3","display":"Generic"},
            {"code":"Ι-Σ","display":"Greek"}
        ]));
        assert_eq!(index.search("b"), ["B.12", "opaque"]);
        assert!(index.search("a").is_empty());
        assert_eq!(index.search("b."), ["B.12", "opaque"]);
        assert_eq!(index.search("i-"), ["I-3"]);
        assert_eq!(index.search("ι-σ"), ["Ι-Σ"]);
        assert!(index.supplement_search("I-3", None).is_empty());
    }

    #[test]
    fn posting_indexes_use_the_same_english_inflection_as_name_scoring() {
        let idx = system(json!([
            {"code":"1","display":"Ski examination"},
            {"code":"2","display":"Sky examination"},
            {"code":"3","display":"Unrelated","designation":[{"value":"Ski examination"}]}
        ]));
        assert_eq!(idx.search("skies"), ["1", "3"]);
        assert_eq!(idx.supplement_search("skies", None), ["1", "3"]);

        let drugs = system(json!([
            {"code":"a","display":"Pancrease"},
            {"code":"b","designation":[{"language":"en","value":"Pancreas extract"}]}
        ]));
        assert_eq!(drugs.supplement_search("pancrease", Some("en")), ["a"]);
        assert_eq!(drugs.supplement_search("pancreas", Some("en")), ["a", "b"]);
    }

    #[test]
    fn each_name_has_its_own_language_words_and_stems() {
        let index = system(json!([
            {"code":"aa","display":"Clinical concept", "designation":[{"language":"fr-CA","value":"Études urinaires"}]},
            {"code":"bb","display":"Étude infirmière"},
            {"code":"cc","display":"Upper vertebra", "designation":[{"value":"Lumbar region"}]},
            {"code":"dd","display":"Fracture of femur"},
            {"code":"ee","display":"The"}
        ]));
        assert_eq!(index.search_language("etude urinaire", Some("fr")), ["aa"]);
        assert!(
            index
                .search_language("etude urinaire", Some("en"))
                .is_empty()
        );
        assert_eq!(index.search_language("etude urinaire", None), ["aa"]);
        assert_eq!(index.search_language("etude urinaire", Some("*")), ["aa"]);
        assert_eq!(index.supplement_search("etude urinaire", None), ["aa"]);
        assert!(index.search("upper lumbar").is_empty());
        assert_eq!(index.search("fracture the femur"), ["dd"]);
        assert_eq!(index.search("th"), ["ee"]);
    }

    #[test]
    fn stored_expansion_rows_are_kept_as_text_and_read_back_in_place() {
        let rows = json!([{"system":"urn:s","code":"a","display":"A"}]);
        let stored = json!({"resourceType":"ValueSet","url":"urn:vs",
            "compose":{"include":[{"system":"urn:s"}]},
            "expansion":{"identifier":"urn:x","contains":rows,"total":1}});
        let index = Indexed::installed(stored.clone(), None).unwrap();
        assert!(index.resource["expansion"]["contains"].is_null());
        assert_eq!(index.whole_resource().to_string(), stored.to_string());
        // A projection that dropped the expansion stays without it.
        let mut summary = json!({"resourceType":"ValueSet","url":"urn:vs"});
        index.restore_stored_contains(&mut summary);
        assert!(summary.get("expansion").is_none());

        // Without a compose the rows decide membership and stay parsed.
        let only_rows = json!({"resourceType":"ValueSet","url":"urn:vs",
            "expansion":{"contains":rows}});
        let index = Indexed::installed(only_rows.clone(), None).unwrap();
        assert_eq!(index.resource, only_rows);
    }

    #[test]
    fn an_installed_value_set_keeps_its_compose_as_text_and_its_rows_in_its_file() {
        let stored = json!({"resourceType":"ValueSet","url":"urn:vs","name":"n",
            "compose":{"include":[{"system":"urn:s","version":"1","valueSet":["urn:other|2"]}]},
            "expansion":{"identifier":"urn:x","total":1,
                "contains":[{"system":"urn:s","code":"a","display":"A"}]}});
        let dir = std::env::temp_dir().join(format!("indexed-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ValueSet-vs.json");
        std::fs::write(&path, serde_json::to_vec_pretty(&stored).unwrap()).unwrap();
        let file = SourceFile::of(&path).unwrap();
        let index = Indexed::installed_from_file(stored.clone(), None, None, Some(&file)).unwrap();
        // in memory: the metadata, the compose as text, no rows
        assert!(index.resource.get("compose").is_none());
        assert!(index.resource["expansion"]["contains"].is_null());
        assert!(matches!(
            index.stored_contains,
            Some(StoredContains::File(..))
        ));
        let mut definition = stored.clone();
        definition["expansion"]
            .as_object_mut()
            .unwrap()
            .shift_remove("contains");
        assert_eq!(
            index.resource_with_concepts().to_string(),
            definition.to_string()
        );
        assert_eq!(index.definition_text(), definition.to_string());
        assert_eq!(index.whole_resource().to_string(), stored.to_string());
        assert_eq!(
            index
                .detached_expansion(&definition["expansion"])
                .unwrap()
                .unwrap(),
            stored["expansion"]
        );
        assert_eq!(index.compose_imports, ["urn:other"]);
        assert_eq!(
            index.include_systems,
            [("urn:s".to_owned(), Some("1".to_owned()))]
        );
        // a file changed since it was read gives no rows
        std::fs::write(&path, b"{}").unwrap();
        assert!(index.whole_resource()["expansion"]["contains"].is_null());
        // A failed fallback must not turn an unreadable file into a valid empty set.
        let error = index
            .detached_expansion(&definition["expansion"])
            .unwrap_err();
        assert_eq!(error.status, 500);
        assert_eq!(error.message, "Could not load stored expansion rows");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
