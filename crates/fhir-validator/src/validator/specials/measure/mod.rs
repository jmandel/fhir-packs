//! Measure and MeasureReport, from Java's `MeasureValidator` and `MeasureContext`.

mod report;

use crate::validator::specials::resolution_rule;
use crate::json::Node;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::text::decode_base64;
use crate::validator::nulls::null_pointer;
use crate::validator::{Result, Validator};
use crate::xml::{self, Document};
use crate::{hint, rule, warning};
use std::rc::Rc;
use std::sync::Arc;

const ELM: &str = "urn:hl7-org:elm:r1";
/// Java reads the XML without asking whether there is any (`XMLUtil.parseToDom`).
const NO_DATA: &str = r#"Cannot read the array length because "buf" is null"#;

/// A library that a measure uses, with its CQL in compiled form.
struct Library {
    node: Arc<Node>,
    elm: Option<std::result::Result<Document, String>>,
}

impl Library {
    /// Reads the compiled CQL. The last attachment counts.
    fn read(node: Arc<Node>) -> Result<Library> {
        let mut elm = None;
        for content in node.list("content").iter().filter(|c| c.str_at("contentType") == Some("application/elm+xml")) {
            elm = Some(match content.str_at("data") {
                Some(data) => xml::parse(&decode_base64(data)?).map_err(|e| e.text),
                // JAVA-BUG(library-without-compiled-content): an attachment with only a URL is read all the same, and the
                // message has the text of the null pointer. Right would be that there is no compiled content here.
                None => Err(NO_DATA.to_string()),
            });
        }
        Ok(Library { node, elm })
    }

    fn url(&self) -> Option<&str> {
        self.node.str_at("url")
    }
}

fn is_elm(document: &Document) -> bool {
    let root = document.element(document.root());
    root.is_some_and(|e| e.name == "library" && e.ns.as_deref() == Some(ELM))
}

fn defines(document: &Document, name: &str) -> bool {
    let children = |id, name: &'static str| {
        document.child_elements(id).filter(move |(_, e)| e.local() == name || e.name == name)
    };
    let Some((statements, _)) = children(document.root(), "statements").next() else { return false };
    let found = children(statements, "def").any(|(_, e)| e.attr("name").unwrap_or_default() == name);
    found
}

impl Validator {
    pub(super) fn check_measure(&self, m: &mut Messages, el: &El, path: &Rc<Path>) -> Result<bool> {
        let mut ok = true;
        let mut libraries = Vec::new();
        for library in el.children_named("library") {
            // Before R4 this is a Reference.
            let reference = library.value.clone().or_else(|| library.text("reference")).filter(|r| !r.is_empty());
            let Some(reference) = reference else { continue };
            resolution_rule(Some(&library))?;
            let found = self.context.fetch_resource("Library", &reference, None);
            let at = (&library, path.literal());
            hint!(m, "not-found", at, found.is_some(), "MEASURE_M_LIB_UNKNOWN", &reference);
            if let Some(found) = found {
                libraries.push(Library::read(found.node)?);
            }
        }
        let groups = el.children_named("group");
        warning!(m, "required", (el, path.literal()), !groups.is_empty(), "MEASURE_M_NO_GROUPS");
        for (i, group) in groups.iter().enumerate() {
            let at = self.enter_measure(path, group, Some(i));
            let coded = groups.len() == 1 || group.has_child("code");
            warning!(m, "required", &at, coded, "MEASURE_M_GROUP_CODE");
            let populations = group.children_named("population");
            warning!(m, "required", &at, !populations.is_empty(), "MEASURE_M_GROUP_POP");
            ok &= self.check_measure_parts(m, &populations, &at, "MEASURE_M_GROUP_POP_NO_CODE", &libraries)?;
            let stratifiers = group.children_named("stratifier");
            // JAVA-BUG(components-of-stratifiers): the components of the group, which R6 has, are taken for those of each
            // stratifier. Right would be `part.children_named("component")`.
            let components = group.children_named("component");
            for (i, part) in stratifiers.iter().enumerate() {
                let at = self.enter_measure(&at, part, Some(i));
                let coded = stratifiers.len() == 1 || part.has_child("code");
                warning!(m, "required", &at, coded, "MEASURE_M_GROUP_STRATA_NO_CODE");
                ok &= self.check_criteria(m, part, &at, &libraries)?;
                ok &= self.check_measure_parts(m, &components, &at, "MEASURE_M_GROUP_STRATA_COMP_NO_CODE", &libraries)?;
            }
        }
        for (i, data) in el.children_named("supplementalData").iter().enumerate() {
            let at = self.enter_measure(path, data, Some(i));
            ok &= self.check_criteria(m, data, &at, &libraries)?;
        }
        if self.settings.for_publication && !path.is_contained() {
            ok &= self.check_shareable_measure(m, el, path);
        }
        Ok(ok)
    }

    fn enter_measure(&self, path: &Rc<Path>, el: &El, count: Option<usize>) -> Rc<Path> {
        path.push(&self.context, el.clone(), count, None, None)
    }

    /// Checks populations or components. If there are several, they need codes.
    fn check_measure_parts(
        &self,
        m: &mut Messages,
        parts: &[El],
        path: &Rc<Path>,
        no_code: &str,
        libraries: &[Library],
    ) -> Result<bool> {
        let mut ok = true;
        for (i, part) in parts.iter().enumerate() {
            let at = self.enter_measure(path, part, Some(i));
            warning!(m, "required", &at, parts.len() == 1 || part.has_child("code"), no_code);
            ok &= self.check_criteria(m, part, &at, libraries)?;
        }
        Ok(ok)
    }

    /// Checks that the CQL function that a criterion names exists.
    fn check_criteria(&self, m: &mut Messages, holder: &El, path: &Rc<Path>, libraries: &[Library]) -> Result<bool> {
        let Some(criteria) = holder.child("criteria") else { return Ok(true) };
        let at = self.enter_measure(path, &criteria, None);
        let Some(language) = criteria.text("language").filter(|l| !l.is_empty()) else { return Ok(true) };
        if !language.starts_with("text/cql") || language.starts_with("text/cql-expression") {
            warning!(m, "required", &at, false, "MEASURE_M_CRITERIA_UNKNOWN", language);
            return Ok(true);
        }
        if !rule!(m, "invalid", &at, !libraries.is_empty(), "MEASURE_M_CRITERIA_CQL_NO_LIB") {
            return Ok(false);
        }
        let no_expression = || null_pointer("String.contains(java.lang.CharSequence)", "\"cqlRef\"");
        let expression = criteria.text("expression").ok_or_else(no_expression)?;
        let mut ok = true;
        let (library, name) = match expression.split_once('.') {
            Some((namespace, name)) => {
                let mut found = None;
                for l in libraries.iter().filter(|l| l.node.str_at("name") == Some(namespace)) {
                    // Java gives no name here.
                    if rule!(m, "invalid", &at, found.is_none(), "MEASURE_M_CRITERIA_CQL_LIB_DUPL") {
                        found = Some(l);
                    } else {
                        ok = false;
                    }
                }
                let id = "MEASURE_M_CRITERIA_CQL_LIB_NOT_FOUND";
                ok &= rule!(m, "invalid", &at, found.is_some(), id, namespace);
                (found, name)
            }
            None => {
                let only = libraries.first().filter(|_| libraries.len() == 1);
                ok &= rule!(m, "invalid", &at, only.is_some(), "MEASURE_M_CRITERIA_CQL_ONLY_ONE_LIB");
                (only, expression.as_str())
            }
        };
        let Some(library) = library else { return Ok(ok) };
        let id = "MEASURE_M_CRITERIA_CQL_NO_ELM";
        warning!(m, "invalid", &at, library.elm.is_some(), id, library.url());
        ok &= match &library.elm {
            None => false,
            Some(Err(e)) => {
                rule!(m, "invalid", &at, false, "MEASURE_M_CRITERIA_CQL_ERROR", library.url(), e)
            }
            Some(Ok(elm)) => {
                let id = "MEASURE_M_CRITERIA_CQL_ELM_NOT_VALID";
                // JAVA-BUG(errors-that-do-not-count): an invalid library does not count against the Measure. Right
                // would be that it does.
                !rule!(m, "invalid", &at, is_elm(elm), id, library.url(), name)
                    || rule!(m, "invalid", &at, defines(elm, name), "MEASURE_M_CRITERIA_CQL_NOT_FOUND", library.url(), name)
            }
        };
        Ok(ok)
    }

    fn check_shareable_measure(&self, m: &mut Messages, el: &El, path: &Path) -> bool {
        const FIELDS: [&str; 8] =
            ["url", "version", "name", "title", "status", "experimental", "publisher", "description"];
        let is_hl7 = el.text("url").is_some_and(|u| u.contains("hl7"));
        let mut ok = true;
        // Java has the last two the other way round for others.
        let others = ["url", "version", "name", "title", "status", "experimental", "description", "publisher"];
        for field in if is_hl7 { FIELDS } else { others } {
            let at = (el, path.literal());
            let present = el.has_child(field);
            let id = match (field, is_hl7) {
                ("name", true) => "MEASURE_SHAREABLE_EXTRA_MISSING_HL7",
                ("name", false) => "MEASURE_SHAREABLE_EXTRA_MISSING",
                (_, true) => "MEASURE_SHAREABLE_MISSING_HL7",
                (_, false) => "MEASURE_SHAREABLE_MISSING",
            };
            if is_hl7 && field != "title" {
                ok &= rule!(m, "required", at, present, id, field);
            } else {
                warning!(m, "required", at, present, id, field);
            }
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_attachment_with_compiled_cql_counts() {
        let elm = |content: &str| {
            let library = format!(r#"{{"resourceType":"Library","content":[{{"contentType":"text/cql"}}{content}]}}"#);
            Library::read(Arc::new(crate::json::parse(&library).unwrap())).unwrap().elm.map(|e| e.map(|d| is_elm(&d)))
        };
        let good = r#",{"contentType":"application/elm+xml","data":"PGxpYnJhcnkgeG1sbnM9InVybjpobDctb3JnOmVsbTpyMSIvPg=="}"#;
        let empty = r#",{"contentType":"application/elm+xml"}"#;
        assert_eq!([elm(""), elm(good)], [None, Some(Ok(true))]);
        assert_eq!([elm(empty), elm(&format!("{good}{empty}"))], [Some(Err(NO_DATA.into())), Some(Err(NO_DATA.into()))]);
        assert_eq!(elm(&format!("{empty}{good}")), Some(Ok(true)));
    }
}
