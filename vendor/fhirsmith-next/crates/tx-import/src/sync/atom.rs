//! Pure Atom syndication feed XML parsing and entry deduplication.

use super::{BinaryKind, Result};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use url::Url;

pub const ATOM_NS: &str = "http://www.w3.org/2005/Atom";
pub const NCTS_NS: &str = "http://ns.electronichealth.net.au/ncts/syndication/asf/extensions/1.0.0";
pub const FH_NS: &str = "http://purl.org/syndication/history/1.0";
pub const NCTS_SCHEME: &str = "http://ns.electronichealth.net.au/ncts/syndication/asf/scheme/1.0.0";
pub const FHIRSMITH_SCHEME: &str = "http://healthintersections.com.au/syndication/fhirsmith/1.0.0";

/// A single `<entry>` parsed from a FHIRsmith / NCTS Atom syndication feed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedEntry {
    pub id: String,
    pub title: String,
    pub updated: String,
    pub published: Option<String>,
    pub summary: Option<String>,
    pub rights: Option<String>,
    pub category_scheme: Option<String>,
    pub category_term: String,
    pub category_label: Option<String>,
    pub href: String,
    pub content_type: Option<String>,
    pub length: Option<u64>,
    pub sha256: Option<String>,
    pub identifier: Option<String>,
    pub version: Option<String>,
    pub fhir_version: Option<String>,
}

impl FeedEntry {
    /// Extracts the last path segment (filename) from `self.href`.
    pub fn filename(&self) -> Option<&str> {
        let stripped = self
            .href
            .split('#')
            .next()
            .unwrap_or(&self.href)
            .split('?')
            .next()
            .unwrap_or(&self.href);
        let seg = stripped.rsplit('/').next()?;
        if seg.is_empty() { None } else { Some(seg) }
    }

    /// Maps binary category terms (`SNOMED_CACHE`, `LOINC_DB`, ...) to `BinaryKind`.
    pub fn binary_kind(&self) -> Option<BinaryKind> {
        BinaryKind::from_category_term(&self.category_term)
    }

    pub fn is_package(&self) -> bool {
        self.category_term == "FHIR_Package"
    }

    pub fn is_fhir_resource(&self) -> bool {
        matches!(
            self.category_term.as_str(),
            "FHIR_CodeSystem" | "FHIR_ValueSet" | "FHIR_ConceptMap"
        )
    }
}

/// One Atom document page (either the current feed or an RFC 5005 archive page).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedPage {
    pub id: Option<String>,
    pub title: Option<String>,
    pub updated: Option<String>,
    pub is_archive: bool,
    pub prev_archive: Option<String>,
    pub entries: Vec<FeedEntry>,
}

/// Normalizes an endpoint or syndication URL so it ends with `/syndication`.
pub fn normalize_feed_url(endpoint: &str) -> Result<Url> {
    let trimmed = endpoint.trim();
    if trimmed.is_empty() {
        return Err("Syndication feed URL must not be empty".to_string());
    }
    let mut url =
        Url::parse(trimmed).map_err(|e| format!("Invalid syndication URL '{trimmed}': {e}"))?;
    let trimmed_path = url.path().trim_end_matches('/').to_string();
    if !trimmed_path.ends_with("/syndication") {
        let new_path = if trimmed_path.is_empty() {
            "/syndication".to_string()
        } else {
            format!("{trimmed_path}/syndication")
        };
        url.set_path(&new_path);
    } else if url.path().ends_with('/') {
        url.set_path(&trimmed_path);
    }
    Ok(url)
}

fn is_atom_tag(node: roxmltree::Node<'_, '_>, local: &str) -> bool {
    node.is_element()
        && node.tag_name().name() == local
        && matches!(node.tag_name().namespace(), Some(ATOM_NS) | None)
}

fn is_ns_tag(node: roxmltree::Node<'_, '_>, ns: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().name() == local && node.tag_name().namespace() == Some(ns)
}

fn child_text(parent: roxmltree::Node<'_, '_>, ns: Option<&str>, local: &str) -> Option<String> {
    for child in parent.children() {
        if !child.is_element() || child.tag_name().name() != local {
            continue;
        }
        let ns_ok = match ns {
            Some(ATOM_NS) => matches!(child.tag_name().namespace(), Some(ATOM_NS) | None),
            Some(expected) => child.tag_name().namespace() == Some(expected),
            None => true,
        };
        if ns_ok {
            let text = child.text().unwrap_or("").trim();
            if !text.is_empty() {
                return Some(text.to_string());
            }
        }
    }
    None
}

fn resolve_href(base: &Url, raw_href: &str) -> Result<String> {
    let trimmed = raw_href.trim();
    if trimmed.is_empty() {
        return Err("Empty href in Atom feed".to_string());
    }
    if let Ok(abs) = Url::parse(trimmed) {
        return Ok(abs.to_string());
    }
    base.join(trimmed)
        .map(|u| u.to_string())
        .map_err(|e| format!("Failed to resolve href '{trimmed}' against '{base}': {e}"))
}

/// Parses a single Atom syndication feed XML document into a [`FeedPage`].
pub fn parse_atom_page(xml: &str, page_url: &Url) -> Result<FeedPage> {
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| format!("Failed to parse Atom XML from {page_url}: {e}"))?;
    let root = doc.root_element();
    if !is_atom_tag(root, "feed") {
        return Err(format!(
            "Expected Atom <feed> root element from {page_url}, found <{}>",
            root.tag_name().name()
        ));
    }

    let id = child_text(root, Some(ATOM_NS), "id");
    let title = child_text(root, Some(ATOM_NS), "title");
    let updated = child_text(root, Some(ATOM_NS), "updated");
    let mut is_archive = false;
    let mut prev_archive = None;
    let mut entries = Vec::new();

    for child in root.children() {
        if !child.is_element() {
            continue;
        }
        if is_ns_tag(child, FH_NS, "archive") {
            is_archive = true;
        } else if is_atom_tag(child, "link") {
            if child.attribute("rel") == Some("prev-archive")
                && let Some(raw_href) = child.attribute("href")
            {
                prev_archive = Some(resolve_href(page_url, raw_href)?);
            }
        } else if is_atom_tag(child, "entry")
            && let Some(entry) = parse_atom_entry(child, page_url)?
        {
            entries.push(entry);
        }
    }

    Ok(FeedPage {
        id,
        title,
        updated,
        is_archive,
        prev_archive,
        entries,
    })
}

fn parse_atom_entry(
    entry_node: roxmltree::Node<'_, '_>,
    page_url: &Url,
) -> Result<Option<FeedEntry>> {
    let id = child_text(entry_node, Some(ATOM_NS), "id").unwrap_or_default();
    let title = child_text(entry_node, Some(ATOM_NS), "title").unwrap_or_default();
    let updated = child_text(entry_node, Some(ATOM_NS), "updated").unwrap_or_default();
    let published = child_text(entry_node, Some(ATOM_NS), "published");
    let summary = child_text(entry_node, Some(ATOM_NS), "summary");
    let rights = child_text(entry_node, Some(ATOM_NS), "rights");

    let mut category_scheme = None;
    let mut category_term = None;
    let mut category_label = None;

    let mut chosen_link: Option<roxmltree::Node<'_, '_>> = None;
    for child in entry_node.children() {
        if !child.is_element() {
            continue;
        }
        if is_atom_tag(child, "category") && category_term.is_none() {
            category_scheme = child.attribute("scheme").map(str::to_string);
            category_term = child.attribute("term").map(str::to_string);
            category_label = child.attribute("label").map(str::to_string);
        } else if is_atom_tag(child, "link") && child.attribute("href").is_some() {
            let rel = child.attribute("rel").unwrap_or("alternate");
            if rel == "alternate" || rel == "enclosure" || chosen_link.is_none() {
                chosen_link = Some(child);
            }
        }
    }

    let Some(link_node) = chosen_link else {
        return Ok(None);
    };
    let raw_href = link_node.attribute("href").unwrap_or_default();
    let href = resolve_href(page_url, raw_href)?;
    let content_type = link_node.attribute("type").map(str::to_string);
    let length = link_node
        .attribute("length")
        .and_then(|s| s.trim().parse::<u64>().ok());
    let sha256 = link_node
        .attribute((NCTS_NS, "sha256Hash"))
        .or_else(|| link_node.attribute("sha256Hash"))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let identifier = child_text(entry_node, Some(NCTS_NS), "contentItemIdentifier");
    let version = child_text(entry_node, Some(NCTS_NS), "contentItemVersion");
    let fhir_version = child_text(entry_node, Some(NCTS_NS), "fhirVersion");

    let category_term = category_term.unwrap_or_default();

    Ok(Some(FeedEntry {
        id,
        title,
        updated,
        published,
        summary,
        rights,
        category_scheme,
        category_term,
        category_label,
        href,
        content_type,
        length,
        sha256,
        identifier,
        version,
        fhir_version,
    }))
}

pub(super) fn is_newer_timestamp(candidate: &str, existing: &str) -> bool {
    match (
        DateTime::parse_from_rfc3339(candidate),
        DateTime::parse_from_rfc3339(existing),
    ) {
        (Ok(c), Ok(e)) => c > e,
        _ => candidate > existing,
    }
}

pub(super) fn parse_package_id_version_from_entry(
    entry: &FeedEntry,
) -> Option<(String, Option<String>)> {
    // 1. Check title for "(<pkg_id>#<version>)" or bare "<pkg_id>#<version>"
    let title = entry.title.trim();
    if let Some(open) = title.rfind('(')
        && title.ends_with(')')
    {
        let inside = &title[open + 1..title.len() - 1];
        if let Some((id, ver)) = inside.split_once('#') {
            let id = id.trim();
            let ver = ver.trim();
            if !id.is_empty() && !id.contains(' ') {
                return Some((id.to_string(), (!ver.is_empty()).then(|| ver.to_string())));
            }
        }
    } else if !title.contains(' ')
        && let Some((id, ver)) = title.split_once('#')
    {
        let id = id.trim();
        let ver = ver.trim();
        if !id.is_empty() {
            return Some((id.to_string(), (!ver.is_empty()).then(|| ver.to_string())));
        }
    }

    // 2. Use entry.version (`<canonical>|<pkg_ver>`) together with href filename `<pkg_id>-<pkg_ver>.tgz`
    let ver_from_meta = entry
        .version
        .as_deref()
        .and_then(|v| v.rsplit_once('|').map(|(_, rhs)| rhs.trim()))
        .filter(|v| !v.is_empty());

    if let Some(fname) = entry.filename() {
        let stem = fname
            .strip_suffix(".tgz")
            .or_else(|| fname.strip_suffix(".tar.gz"))
            .unwrap_or(fname);
        if let Some(ver) = ver_from_meta {
            let suffix = format!("-{ver}");
            if let Some(id) = stem.strip_suffix(&suffix)
                && !id.is_empty()
            {
                return Some((id.to_string(), Some(ver.to_string())));
            }
        }
        // 3. Fallback: split at first '-' followed by an ASCII digit
        let bytes = stem.as_bytes();
        for i in 1..bytes.len().saturating_sub(1) {
            if bytes[i] == b'-' && bytes[i + 1].is_ascii_digit() {
                return Some((stem[..i].to_string(), Some(stem[i + 1..].to_string())));
            }
        }
        if !stem.is_empty() {
            return Some((stem.to_string(), ver_from_meta.map(str::to_string)));
        }
    }

    None
}

fn feed_entry_dedup_key(entry: &FeedEntry) -> String {
    match (&entry.identifier, &entry.version) {
        (Some(id), Some(ver)) if !id.is_empty() && !ver.is_empty() => {
            if entry.is_package() {
                // Distinguish packages sharing a canonical (e.g. hl7.terminology vs hl7.terminology.r5)
                if let Some((pkg_id, _)) = parse_package_id_version_from_entry(entry) {
                    return format!("{}|{}|{}|{}", entry.category_term, pkg_id, id, ver);
                }
            }
            format!("{}|{}|{}", entry.category_term, id, ver)
        }
        _ => {
            let fname = entry.filename().unwrap_or(&entry.href);
            format!("{}|file:{}", entry.category_term, fname)
        }
    }
}

/// Deduplicates feed entries by `(category_term, identifier, version)` (or filename fallback),
/// keeping the entry with the newest `updated` timestamp.
pub fn deduplicate_entries(entries: Vec<FeedEntry>) -> Vec<FeedEntry> {
    let mut order: Vec<String> = Vec::new();
    let mut winners: HashMap<String, FeedEntry> = HashMap::new();

    for entry in entries {
        let key = feed_entry_dedup_key(&entry);
        match winners.get(&key) {
            None => {
                order.push(key.clone());
                winners.insert(key, entry);
            }
            Some(existing) => {
                if is_newer_timestamp(&entry.updated, &existing.updated) {
                    winners.insert(key, entry);
                }
            }
        }
    }

    order
        .into_iter()
        .filter_map(|k| winners.remove(&k))
        .collect()
}
