//! Checking narratives: where the text comes from, its languages, and its links.

use crate::characters::JavaText;
use super::node::El;
use super::path::Path;
use super::report::Messages;
use super::scope::Scope;
use super::specials::xhtml::{has_content, is_language_div};
use super::text::is_absolute_url;
use super::urls::TEXT_LINK;
use super::{Definition, Result, Structure, Validator};
use crate::fhirpath::text::hash_order;
use crate::message::{Severity, ValidationMessage};
use crate::tree;
use crate::xhtml::{Kind, XhtmlNode};
use crate::{check_as, hint, rule, warning};
use std::collections::BTreeSet;
use std::rc::Rc;

const SOURCE_CONTROL: &[&str] = &["http://hl7.org/fhir/StructureDefinition/narrative-source-control"];
const LANGUAGE_CONTROL: &str = "http://hl7.org/fhir/StructureDefinition/narrative-language-control";

/// The outcome of checking a narrative, which is the same for every profile.
#[derive(Clone)]
pub struct Checked {
    path: String,
    ok: bool,
    messages: Vec<ValidationMessage>,
    /// Ids that links in the narrative point to.
    refs: BTreeSet<String>,
}

fn one_line(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// The scheme a browser would see.
fn browser_scheme(href: &str) -> Option<String> {
    let mut seen = String::new();
    for c in href.chars() {
        if !(matches!(c, '\t' | '\n' | '\r') || (seen.is_empty() && c <= ' ')) {
            seen.push(c);
        }
    }
    seen.split_once(':').map(|(s, _)| s.to_lowercase())
}

fn is_active(scheme: &str) -> bool {
    matches!(scheme.to_lowercase().as_str(), "javascript" | "vbscript")
}

fn has_id(n: &XhtmlNode, id: &str) -> bool {
    n.attribute("id") == Some(id) || n.children.iter().any(|c| has_id(c, id))
}

impl Validator {
    pub(super) fn check_xhtml(
        &self,
        scope: &Scope,
        m: &mut Messages,
        path: &str,
        el: &El,
        xhtml: &XhtmlNode,
        stack: &Rc<Path>,
    ) -> bool {
        let known = self.state.borrow().narratives.get(&el.key()).filter(|c| c.path == path).cloned();
        let checked = known.unwrap_or_else(|| {
            let mut own = m.fork();
            let mut refs = BTreeSet::new();
            let apart = m.apart(true);
            let mut ok = self.check_xhtml_rules(&mut own, el, path, xhtml, stack);
            drop(apart);
            ok &= self.check_links(&mut own, el, path, "div", xhtml, &scope.root, &mut refs);
            ok &= self.check_images(&mut own, el, path, "div", xhtml, &scope.root, &mut refs);
            self.share(&mut own.list);
            let checked = Checked { path: path.to_string(), ok, messages: own.list.into_vec(), refs };
            self.keep(|state| drop(state.narratives.insert(el.key(), checked.clone())));
            checked
        });
        for id in &checked.refs {
            self.note_internal_reference(&scope.resource, id);
        }
        let mut messages = checked.messages;
        self.add_notes(&mut messages);
        m.list.extend(messages);
        checked.ok
    }

    #[allow(clippy::too_many_arguments)]
    fn check_links(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        xpath: &str,
        n: &XhtmlNode,
        resource: &El,
        refs: &mut BTreeSet<String>,
    ) -> bool {
        let mut ok = true;
        let href = n.attribute("href").filter(|_| n.is_element("a") || n.is_element("area"));
        if let Some(href) = href {
            ok = self.check_link(m, el, path, xpath, n, href, resource, refs);
        }
        for c in &n.children {
            // JAVA-BUG(errors-that-do-not-count): the outcome of nested checks does not count. Right would be that it
            // does.
            self.check_links(m, el, path, &format!("{xpath}/{}", step(c)), c, resource, refs);
        }
        ok
    }

    #[allow(clippy::too_many_arguments)]
    fn check_link(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        xpath: &str,
        n: &XhtmlNode,
        href: &str,
        resource: &El,
        refs: &mut BTreeSet<String>,
    ) -> bool {
        let at = || (el, path);
        let line = one_line(&n.all_text());
        if !rule!(m, "invalid", at(), !href.is_empty(), "TYPE_SPECIFIC_CHECKS_DT_XHTML_EMPTY_HREF", xpath, &line) {
            return true;
        }
        let text = line.java_trim();
        if let Some(id) = href.strip_prefix('#').filter(|id| !id.is_empty()) {
            refs.insert(id.to_string());
            let mut places = Vec::new();
            let count = self.count_targets(resource, id, "$", &mut places);
            rule!(m, "invalid", at(), count > 0, "Type_Specific_Checks_DT_XHTML_Resolve", href, xpath, text);
            let code = "TYPE_SPECIFIC_CHECKS_DT_XHTML_MULTIPLE_MATCHES";
            warning!(m, "invalid", at(), count <= 1, code, href, xpath, n.all_text(), places.join(", "));
            return true;
        }
        let active = "TYPE_SPECIFIC_CHECKS_DT_XHTML_ACTIVE_HREF";
        if let Some(scheme) = browser_scheme(href).filter(|s| is_active(s)) {
            return rule!(m, "invalid", at(), false, active, href, xpath, text, scheme);
        }
        let Some((scheme, _)) = href.split_once(':').filter(|_| is_absolute_url(href)) else { return true };
        let literal = !matches!(scheme, "urn" | "cid");
        if !rule!(m, "invalid", at(), !is_active(scheme), active, href, xpath, text, scheme)
            || !rule!(m, "invalid", at(), literal, "TYPE_SPECIFIC_CHECKS_DT_XHTML_LITERAL_HREF", href, xpath, text, scheme)
        {
            return false;
        }
        let known = matches!(scheme, "http" | "https" | "tel" | "mailto" | "data");
        let whole = n.all_text();
        let id = "TYPE_SPECIFIC_CHECKS_DT_XHTML_UNKNOWN_HREF";
        hint!(m, "invalid", at(), known, id, href, xpath, whole.java_trim(), scheme);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn check_images(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        xpath: &str,
        n: &XhtmlNode,
        resource: &El,
        refs: &mut BTreeSet<String>,
    ) -> bool {
        let source = n.attribute("src").filter(|_| n.is_element("img"));
        if let Some((src, id)) = source.and_then(|s| Some((s, s.strip_prefix('#')?))) {
            refs.insert(id.to_string());
            let count = self.count_ids(resource, id);
            let code = "Type_Specific_Checks_DT_XHTML_Resolve_Img";
            rule!(m, "invalid", (el, path), count > 0, code, src, xpath);
            let code = "TYPE_SPECIFIC_CHECKS_DT_XHTML_MULTIPLE_MATCHES";
            rule!(m, "invalid", (el, path), count <= 1, code, src, xpath);
        }
        for c in &n.children {
            // Java gives nested images the path of the element here.
            self.check_images(m, el, path, &format!("{path}/{}", step(c)), c, resource, refs);
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn check_narrative(
        &self,
        m: &mut Messages,
        path: &str,
        el: &El,
        resource: &El,
        profile: &Structure,
        definition: &Definition,
        stack: &Rc<Path>,
    ) -> Result<bool> {
        let div = el.child("div").and_then(|d| d.xhtml.clone());
        let mut ok = true;
        let name = format!("StructureDefinition[{}]", profile.versioned_url());
        if let (Some(level), Some(div)) = (definition.extension_text(SOURCE_CONTROL), &div) {
            ok &= check_sources(m, el, path, level, div, &name);
        }
        let controls = definition.source.list("extension").iter();
        let controls = controls.filter(|e| e.str_at("url") == Some(LANGUAGE_CONTROL));
        let languages: Vec<&str> = controls.filter_map(|e| tree::choice(e, "value")?.text()).collect();
        if !languages.is_empty() {
            ok &= check_languages(m, el, path, &languages, div.as_deref(), resource, &name);
        }
        let links = el.extensions(TEXT_LINK);
        if links.is_empty() {
            return Ok(ok);
        }
        let Some(div) = &div else {
            return Ok(rule!(m, "structure", (el, path), has_display(el), "TEXT_LINK_NO_DIV") && ok);
        };
        for link in &links {
            ok &= self.check_text_link(m, el, path, resource, stack, link, div)?;
        }
        Ok(ok)
    }

    /// Checks an extension that says which data a part of the narrative is about.
    #[allow(clippy::too_many_arguments)]
    fn check_text_link(
        &self,
        m: &mut Messages,
        el: &El,
        path: &str,
        resource: &El,
        stack: &Rc<Path>,
        link: &El,
        div: &XhtmlNode,
    ) -> Result<bool> {
        let mut ok = true;
        for part in link.extensions("htmlid") {
            let id = part.text("value");
            if !id.as_deref().is_some_and(|id| has_id(div, id)) {
                let id = id.unwrap_or_else(|| "null".into());
                ok &= rule!(m, "structure", (el, path), has_display(el), "TEXT_LINK_NO_ID", id);
            }
        }
        let mut type_name = None;
        match link.extension_text("data") {
            None => ok &= rule!(m, "structure", (el, path), has_display(el), "TEXT_LINK_NO_DATA"),
            Some(data) => {
                let (url, id) = data.split_once('#').map_or((data.as_str(), None), |(u, f)| (u, Some(f)));
                let is_here = url.is_empty() && id.is_some();
                let mut targets = if is_here { vec![resource.clone()] } else { self.entries_with_url(resource, url) };
                if !is_here {
                    ok &= check_count(m, stack, &data, targets.len());
                    type_name = targets.first().map(|t| t.fhir_type(&self.context));
                }
                if let (Some(id), Some(first)) = (id, targets.first().cloned()) {
                    targets = self.elements_with_id(&first, id);
                    ok &= check_count(m, stack, &data, targets.len());
                    type_name = targets.first().map(|t| t.fhir_type(&self.context)).or(type_name);
                }
            }
        }
        if link.extension("selector").is_some() {
            let selector = link.extension_text("selector");
            let name = resource.fhir_type(&self.context);
            let checked = self.parse(selector.as_deref().unwrap_or_default()).and_then(|e| {
                let Some(t) = &type_name else { return Ok(()) };
                let host = super::host::Functions;
                self.engine.check(&e, Some(&name), Some(&name), Some(t), &host)?;
                Ok(())
            });
            if let Err(e) = self.caught(checked) {
                ok &= rule!(m, "invalid", stack, false, "TEXT_LINK_SELECTOR_INVALID", selector.as_deref().unwrap_or("null"), e);
            }
        }
        Ok(ok)
    }

    /// Resources in the same bundle with this URL, or type and id.
    fn entries_with_url(&self, resource: &El, url: &str) -> Vec<El> {
        let Some(bundle) = self.holding_bundle(resource) else { return Vec::new() };
        let index = self.bundle_index(&bundle);
        let matches = |e: &El| {
            let r = e.child("resource")?;
            let id = r.id_text().unwrap_or_else(|| "null".into());
            let local = format!("{}/{id}", r.fhir_type(&self.context));
            (url == local || e.text("fullUrl").as_deref() == Some(url)).then_some(r)
        };
        index.entries.iter().filter_map(matches).collect()
    }

    /// Elements in a resource with this id, and resources in the same bundle.
    fn elements_with_id(&self, resource: &El, id: &str) -> Vec<El> {
        let mut found: Vec<El> = self.find_targets(resource, id).into_iter().filter_map(|t| t.element).collect();
        if let Some(bundle) = self.holding_bundle(resource) {
            let resources = self.bundle_index(&bundle).entries.iter().filter_map(|e| e.child("resource")).collect::<Vec<_>>();
            found.extend(resources.into_iter().filter(|r| r.id_text().as_deref() == Some(id)));
        }
        found
    }
}

/// The name of a node in a path; text and comments have none.
fn step(n: &XhtmlNode) -> &str {
    if n.kind == Kind::Element { &n.name } else { "null" }
}

fn has_display(el: &El) -> bool {
    el.text("display").is_some_and(|d| !d.is_empty())
}

fn check_count(m: &mut Messages, stack: &Rc<Path>, data: &str, count: usize) -> bool {
    rule!(m, "not-found", stack, count > 0, "TEXT_LINK_DATA_NOT_FOUND", data)
        && rule!(m, "invalid", stack, count == 1, "TEXT_LINK_DATA_MULTIPLE_MATCHES", data)
}

/// Every part of the narrative has to say whether it was generated.
fn check_sources(m: &mut Messages, el: &El, path: &str, level: &str, div: &XhtmlNode, profile: &str) -> bool {
    let mut ok = true;
    for n in div.children.iter().filter(|n| has_content(n)) {
        // JAVA-BUG(sources-of-a-narrative): the whole attribute is compared with its own parts, so any single class is
        // accepted, and two are not. Right would be to look for each word among the three that are allowed.
        if n.attribute("class").is_some_and(|c| !c.contains(' ')) {
            continue;
        }
        let text = n.all_text();
        let text = text.java_trim();
        let units: Vec<u16> = text.encode_utf16().collect();
        let short = match units.len() {
            0..=30 => text.to_string(),
            _ => String::from_utf16_lossy(&units[..29]) + "...",
        };
        // JAVA-BUG(level-of-a-narrative-check): each level goes on to those below it, so all end with the error. Right
        // would be the level alone.
        let levels = match level {
            "hint" | "information" => &[Severity::Information, Severity::Warning, Severity::Error][..],
            "warning" => &[Severity::Warning, Severity::Error],
            "error" => &[Severity::Error],
            _ => &[],
        };
        for severity in levels {
            let id = "XHTML_CONTROL_NO_SOURCE";
            let reported = check_as!(*severity, m, "business-rule", (el, path), false, id, &short, profile);
            ok &= reported || *severity != Severity::Error;
        }
    }
    ok
}

/// A narrative without a div has no languages. Java fails for it (`languages-without-a-div`).
fn check_languages(
    m: &mut Messages,
    el: &El,
    path: &str,
    controls: &[&str],
    div: Option<&XhtmlNode>,
    resource: &El,
    profile: &str,
) -> bool {
    let at = || (el, path);
    let mut found: Vec<&str> = Vec::new();
    for n in div.iter().flat_map(|d| &d.children).filter(|n| n.is_element("div") && is_language_div(n)) {
        found.extend(n.attribute("xml:lang").filter(|l| !found.contains(l)));
    }
    let list = hash_order(found.clone()).join(", ");
    let none = found.is_empty();
    let mut ok = true;
    for control in controls {
        let code = "business-rule";
        match *control {
            "_no" => ok &= rule!(m, code, at(), none, "XHTML_CONTROL_NO_LANGS", &list, profile),
            "_yes" => ok &= rule!(m, code, at(), !none, "XHTML_CONTROL_LANGS_REQUIRED", &list, profile),
            "_resource" => match resource.text("language") {
                None if none => {
                    let id = "XHTML_CONTROL_LANGS_NONE_NO_DEFAULT";
                    warning!(m, code, at(), false, id, None::<&str>, profile);
                }
                Some(l) if none => {
                    warning!(m, code, at(), false, "XHTML_CONTROL_LANGS_NONE", l, profile);
                }
                // Java has a warning here whose condition always holds.
                None => {}
                Some(l) => {
                    let id = "XHTML_CONTROL_LANGS_REQUIRED_DEF";
                    ok &= rule!(m, code, at(), found.contains(&l.as_str()), id, &l, &list, profile);
                }
            },
            wanted if none => {
                warning!(m, code, at(), false, "XHTML_CONTROL_LANGS_NONE2", wanted, profile);
            }
            wanted => {
                let id = "XHTML_CONTROL_LANGS_REQUIRED_LANG";
                ok &= rule!(m, code, at(), found.contains(&wanted), id, wanted, &list, profile);
            }
        }
    }
    ok
}
