//! What the guides of a library are called, and their profiles for resources, for somebody who chooses among them.
//!
//! As the [`super::index`], the names follow from the content of a package and from the code that reads it, and are kept beside it.

use super::{is_basic, is_release, Library};
use crate::online::packages::split;
use crate::package::scan::root_properties;
use crate::package::{Package, SOURCE};
use crate::version::compare_resource_versions;
use std::collections::{BTreeMap, HashSet};

/// The folder of the store.
const FOLDER: &str = "names";

fn head() -> String {
    format!("fhir-validator-names/{SOURCE:032x}\n")
}

/// A profile for a type of resource.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// The type that it is for.
    pub of: String,
    pub title: String,
    pub url: String,
}

/// A guide with all its versions in the library. The title and the profiles are those of the newest.
#[derive(Debug, Clone, PartialEq)]
pub struct Guide {
    pub id: String,
    pub title: String,
    /// The best one first: the newest release, and drafts after all releases.
    pub versions: Vec<String>,
    pub profiles: Vec<Profile>,
}

/// One line, whatever a guide has written.
fn line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

fn profile(package: &Package, file: &str) -> Option<Profile> {
    let data = package.data(file)?;
    let names = ["url", "title", "name", "display", "type", "constrainedType", "kind", "derivation"];
    let found = root_properties(&data, &names, &[]);
    let get = |name: &str| found.iter().find(|(n, _)| *n == name).map(|(_, v)| line(v)).filter(|v| !v.is_empty());
    // DSTU2 says it with one property.
    let of = get("constrainedType").or_else(|| get("type").filter(|_| get("derivation").as_deref() == Some("constraint")))?;
    let url = get("url")?;
    let title = get("title").or_else(|| get("display")).or_else(|| get("name")).unwrap_or_else(|| url.clone());
    (get("kind")? == "resource").then_some(Profile { of, title, url })
}

/// The title of a package, and its profiles in the order of their titles.
#[derive(Debug, PartialEq)]
struct Names {
    title: String,
    profiles: Vec<Profile>,
}

impl Names {
    fn of(package: &Package) -> Names {
        let files = package.entries.iter().filter(|e| e.resource_type == "StructureDefinition");
        let mut profiles: Vec<Profile> = files.filter_map(|e| profile(package, &e.file)).collect();
        profiles.sort_by(|a, b| (&a.title, &a.url).cmp(&(&b.title, &b.url)));
        profiles.dedup_by(|a, b| a.url == b.url);
        Names { title: line(package.info.title.as_deref().unwrap_or("")), profiles }
    }

    fn write(&self) -> String {
        let lines: String = self.profiles.iter().map(|p| format!("{}\t{}\t{}\n", p.of, p.title, p.url)).collect();
        // A line with only this shows that the file is complete.
        format!("{}{}\n{lines}.", head(), self.title)
    }

    fn read(text: &str) -> Option<Names> {
        let whole = text.strip_prefix(&head())?.strip_suffix('.').filter(|t| t.ends_with('\n'))?;
        let (title, lines) = whole.split_once('\n')?;
        let profile = |l: &str| {
            let mut parts = l.split('\t').map(str::to_string);
            Some(Profile { of: parts.next()?, title: parts.next()?, url: parts.next()? })
        };
        Some(Names { title: title.into(), profiles: lines.lines().map(profile).collect::<Option<_>>()? })
    }
}

impl Library {
    /// The guides by their ids, without what every validator has. The first time for a package it is read, which takes long for
    /// many of them; after that its names are in the store, if that can be written to.
    pub fn guides(&self) -> Result<&[Guide], String> {
        let read = || crate::budget::apart(|| self.read_guides());
        self.guides.get_or_init(read).as_deref().map_err(Clone::clone)
    }

    fn read_guides(&self) -> Result<Vec<Guide>, String> {
        let mut versions: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (vid, _) in self.lock.packages().filter(|(vid, _)| !is_basic(vid)) {
            if let (id, Some(version)) = split(vid) {
                versions.entry(id.to_string()).or_default().push(version.to_string());
            }
        }
        let mut newest = HashSet::new();
        for (id, all) in &mut versions {
            let is_draft = |v: &str| !is_release(&format!("{id}#{v}"));
            all.sort_by(|a, b| is_draft(a).cmp(&is_draft(b)).then_with(|| compare_resource_versions(Some(b), Some(a))));
            newest.insert(format!("{id}#{}", all[0]));
        }
        let work = |vid: &str, digest: &str| Ok(newest.contains(vid).then(|| (split(vid).0.to_string(), self.names(vid, digest))));
        let mut by_id: BTreeMap<String, Names> = self.for_all(work)?.into_iter().flatten().collect();
        let guide = |(id, versions): (String, Vec<String>)| {
            let n = by_id.remove(&id)?;
            Some(Guide { title: if n.title.is_empty() { id.clone() } else { n.title }, id, versions, profiles: n.profiles })
        };
        Ok(versions.into_iter().filter_map(guide).collect())
    }

    /// One that cannot be read has no names. If somebody asks for it, they learn why.
    fn names(&self, vid: &str, digest: &str) -> Names {
        if let Some(names) = self.store.derived(FOLDER, digest).and_then(|t| Names::read(&t)) {
            return names;
        }
        match self.source.read_locked(vid) {
            Ok(package) => {
                let names = Names::of(&package);
                self.store.keep_derived(FOLDER, digest, &names.write());
                names
            }
            Err(_) => Names { title: String::new(), profiles: Vec::new() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn are_read_as_they_were_written() {
        let profile = |n: &str| Profile { of: "Basic".into(), title: line(&format!(" Title\tof\n{n} ")), url: format!("http://a.org/{n}") };
        let names = Names { title: "A guide".into(), profiles: vec![profile("x"), profile("y")] };
        assert_eq!(names.profiles[0].title, "Title of x");
        let text = names.write();
        assert_eq!(Names::read(&text), Some(names));
        assert!((0..text.len()).all(|n| Names::read(&text[..n]).is_none()));
    }
}
