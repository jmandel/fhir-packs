//! Relative links in markdown that moves from the base's pages into a derived profile.

use super::element::El;
use super::engine::Engine;
use crate::characters::unit::is_whitespace;
use crate::definitions::is_absolute_url;
use crate::tree;
use crate::version;

/// Pages of the FHIR specification that definitions link to.
const SPEC_PAGES: &str = include_str!("../../resources/spec-pages.txt");

impl Engine<'_, '_> {
    /// Makes links in a definition's texts absolute, so that they work in a derived profile.
    pub fn update_urls(&self, el: &El, url: &str, web_url: Option<&str>, relative: bool) -> Result<(), String> {
        self.expand_local_references(el, url)?;
        if web_url.is_none() {
            return Ok(());
        }
        for name in ["definition", "comment", "requirements", "meaningWhenMissing"] {
            // Java takes "" for a text that has only an id or extensions, and sets that, which removes it.
            if el.node().get(name).is_none() && tree::has(&el.node(), name) {
                tree::remove_element(&mut el.edit(), name);
                continue;
            }
            let old = el.node().str_at(name).filter(|t| has_link(t)).map(str::to_string);
            let Some(old) = old else { continue };
            let new = self.fix_links(&old, web_url, relative);
            el.set_text(name, &new);
            if new != old && name != "meaningWhenMissing" {
                el.original_text.borrow_mut().entry(name).or_insert(old);
            }
        }
        let mut node = el.edit();
        if let Some(binding) = tree::get_mut(&mut node, "binding") {
            if binding.get("description").is_none() {
                tree::remove(binding, "_description");
            }
            if let Some(old) = binding.str_at("description").filter(|t| has_link(t)) {
                let new = self.fix_links(old, web_url, relative);
                tree::set_text(binding, "description", &new);
            }
        }
        if node.list("extension").iter().any(|e| e.get("valueMarkdown").is_some()) {
            for ext in tree::list_mut(&mut node, "extension") {
                if let Some(old) = ext.str_at("valueMarkdown") {
                    let new = self.fix_links(old, web_url, relative);
                    tree::set_text(ext, "valueMarkdown", &new);
                }
            }
        }
        Ok(())
    }

    /// References to contained resources, which are relative to the profile that states them.
    fn expand_local_references(&self, el: &El, url: &str) -> Result<(), String> {
        let mut node = el.edit();
        // Java asks each of them how it begins, also one that is there without a value.
        let no_text = |of: &str| format!("Cannot invoke \"String.startsWith(String)\" because the return value of \"org.hl7.fhir.model.core.{of}()\" is null");
        if let Some(binding) = tree::get_mut(&mut node, "binding") {
            if binding.str_at("valueSet").is_none() && tree::has(binding, "valueSet") {
                return Err(no_text("ElementDefinition$ElementDefinitionBindingComponent.getValueSet"));
            }
            if let Some(local) = binding.str_at("valueSet").filter(|v| v.starts_with('#')) {
                let full = format!("{url}{local}");
                tree::set_text(binding, "valueSet", &full);
            }
        }
        let names = ["profile", "targetProfile"];
        let has_no_text = |t| names.iter().any(|n| tree::primitives(t, n).iter().any(|p| p.text().is_none()));
        if node.list("type").iter().any(has_no_text) {
            return Err(no_text("UriType.getValue"));
        }
        let is_local = |p: &tree::Primitive| p.text().is_some_and(|t| t.starts_with('#'));
        let any = |t| names.iter().any(|n| tree::primitives(t, n).iter().any(is_local));
        if !node.list("type").iter().any(any) {
            return Ok(());
        }
        for t in tree::list_mut(&mut node, "type") {
            for name in names {
                let mut items = tree::primitives(t, name);
                for i in 0..items.len() {
                    if is_local(&items[i]) {
                        // Java appends the whole list, printed, not the reference.
                        let list = super::element::print_list(&items);
                        items[i].value = Some(tree::string(&format!("{url}{list}")));
                    }
                }
                tree::set_primitives(t, name, items);
            }
        }
        Ok(())
    }

    pub fn fix_links(&self, markdown: &str, web_url: Option<&str>, relative: bool) -> String {
        let spec = spec_url(&self.context().version);
        let is_spec = |url: &str| self.is_spec_page(url, web_url);
        fix_links(markdown, web_url, spec, is_spec, relative)
    }

    /// Whether a relative link looks like one to the FHIR specification.
    fn is_spec_page(&self, url: &str, web_url: Option<&str>) -> bool {
        if web_url.is_some_and(|w| !w.starts_with("http://hl7.org/fhir/R")) {
            let is_resource = |name: &String| {
                let page = url.strip_prefix(&name.to_lowercase());
                page.is_some_and(|p| p.starts_with(".html") || p.starts_with("-definitions.html"))
            };
            if self.context().resource_names().iter().any(is_resource) {
                return true;
            }
        }
        let Some((page, _)) = url.split_once(".html") else { return false };
        SPEC_PAGES.lines().any(|p| p == page) || url.starts_with("extension-")
    }
}

/// Texts without links do not change, except for white space at the end and texts that Java loses.
fn has_link(text: &str) -> bool {
    text.contains('[') || text.len() <= 4 && text.chars().count() == 1 || text.ends_with(is_whitespace)
}

pub fn spec_url(fhir_version: &str) -> &'static str {
    match version::maj_min(fhir_version).as_deref() {
        Some("1.0") => "http://hl7.org/fhir/DSTU2",
        Some("1.4") => "http://hl7.org/fhir/2016May",
        Some("3.0") => "http://hl7.org/fhir/STU3",
        Some("4.0") => "http://hl7.org/fhir/R4",
        Some("4.3") => "http://hl7.org/fhir/R4B",
        Some("5.0") => "http://hl7.org/fhir/R5",
        Some("6.0") => "http://build.fhir.org",
        _ => "http://hl7.org/fhir",
    }
}

fn with_slash(url: &str) -> String {
    match url.is_empty() || url.ends_with('/') {
        true => url.to_string(),
        false => format!("{url}/"),
    }
}

/// Follows Java's scanner, including how it treats reference-style links.
fn fix_links(
    markdown: &str,
    web_url: Option<&str>,
    spec: &str,
    is_spec: impl Fn(&str) -> bool,
    relative: bool,
) -> String {
    const NESTED: usize = usize::MAX;
    let text: Vec<char> = markdown.chars().chain([' ']).collect();
    let slice = |a: usize, b: usize| text[a..b].iter().collect::<String>();
    let mut out = String::with_capacity(markdown.len());
    let mut anchors: Vec<String> = Vec::new();
    let mut open: Option<usize> = None;
    let mut in_target = false;
    let mut target_start: Option<usize> = None;
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if c == '[' {
            open = Some(if open.is_none() { i } else { NESTED });
        }
        if c == ']' {
            if let Some(start) = open.filter(|o| *o != NESTED && text[i + 1] != '(') {
                let name = slice(start + 1, i);
                if anchors.contains(&name) && text[i + 1] == ':' {
                    in_target = true;
                } else {
                    anchors.push(name);
                }
            }
            open = None;
        }
        if in_target {
            match target_start {
                None if c != ']' && c != ':' && !is_whitespace(c) => target_start = Some(i),
                None => out.push(c),
                Some(start) if is_whitespace(c) => {
                    let url = slice(start, i);
                    if is_spec(&url) {
                        out += &with_slash(spec);
                    }
                    out += &url;
                    out.push(c);
                    target_start = None;
                }
                Some(_) => {}
            }
            i += 1;
            continue;
        }
        if i + 3 < text.len() && c == ']' && text[i + 1] == '(' {
            let end = text[i + 2..].iter().position(|c| *c == ')').map(|n| i + 2 + n);
            let url = end.map(|e| slice(i + 2, e));
            if let Some(url) = url.filter(|u| !is_absolute_url(u) && !u.starts_with("..")) {
                out += "](";
                if is_spec(&url) {
                    out += &with_slash(spec);
                } else if let Some(web) = web_url.filter(|_| relative) {
                    out += &with_slash(web);
                }
                i += 2;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    let trimmed = out.trim_end_matches(is_whitespace);
    // JAVA-BUG(definition-of-one-character): a text of one character is lost. Right would be to keep it.
    if trimmed.chars().count() <= 1 { String::new() } else { trimmed.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_links_absolute() {
        let fix = |s: &str| fix_links(s, Some("http://w"), "http://spec", |u| u == "terms.html", true);
        assert_eq!(fix("see [a](terms.html) "), "see [a](http://spec/terms.html)");
        assert_eq!(fix("see [a](x.html)"), "see [a](http://w/x.html)");
        assert_eq!(fix("see [a](http://b) and [c](../d)"), "see [a](http://b) and [c](../d)");
        assert_eq!(fix("[a] [b]"), "[a] [b]");
    }
}
