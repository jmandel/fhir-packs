//! What a package defines, by canonical URL, so that packages can be chosen without opening them.
//!
//! The index of a package follows from its content and from the code that reads it, so it can be kept in the store, by the
//! same digest, for programs of the same source. Such a file is never needed: without it, the package is read once more.

use crate::package::{Package, SOURCE};
use std::fmt::Write;

/// The folder of the store.
pub const FOLDER: &str = "index";

/// What other code has read may lack something, so it is not used.
fn head() -> String {
    format!("fhir-validator-index/{SOURCE:032x}\n")
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Index {
    /// The versions of FHIR that the package is for, such as `4.0`.
    pub fhir: Vec<String>,
    pub canonical: Option<String>,
    /// `id#version`, as the package names them.
    pub dependencies: Vec<String>,
    /// `url`, a tab and `version` in each line, in the order of the URLs.
    text: String,
}

fn split(line: &str) -> (&str, Option<&str>) {
    let (url, version) = line.split_once('\t').unwrap_or((line, ""));
    (url, Some(version).filter(|v| !v.is_empty()))
}

impl Index {
    pub fn of(package: &Package) -> Index {
        let is_plain = |s: &str| !s.contains(|c: char| c.is_control());
        let mut lines: Vec<String> = Vec::new();
        for (url, version) in package.canonicals().filter(|(u, v)| is_plain(u) && v.is_none_or(is_plain)) {
            lines.push(format!("{url}\t{}", version.unwrap_or("")));
        }
        lines.sort();
        lines.dedup();
        let info = &package.info;
        let mut fhir: Vec<String> = info.fhir_versions.iter().filter_map(|v| crate::version::maj_min(v)).collect();
        fhir.dedup();
        Index {
            fhir,
            canonical: info.canonical.clone().filter(|c| is_plain(c)),
            dependencies: info.dependencies.iter().filter(|d| is_plain(d)).cloned().collect(),
            text: lines.join("\n"),
        }
    }

    /// The text for a file.
    pub fn write(&self) -> String {
        let mut out = format!("{}{}\n", head(), self.fhir.join(" "));
        let _ = writeln!(out, "{}", self.canonical.as_deref().unwrap_or(""));
        let _ = writeln!(out, "{}", self.dependencies.join("\t"));
        // The end shows that the file is complete.
        out + &self.text + "\n."
    }

    pub fn read(text: &str) -> Option<Index> {
        let rest = text.strip_prefix(&head())?.strip_suffix("\n.")?;
        let mut parts = rest.splitn(4, '\n');
        let (fhir, canonical, dependencies) = (parts.next()?, parts.next()?, parts.next()?);
        let list = |s: &str, by: char| s.split(by).filter(|p| !p.is_empty()).map(str::to_string).collect();
        Some(Index {
            fhir: list(fhir, ' '),
            canonical: Some(canonical.to_string()).filter(|c| !c.is_empty()),
            dependencies: list(dependencies, '\t'),
            text: parts.next()?.to_string(),
        })
    }

    /// The canonical URLs with their versions, and where each begins.
    pub fn entries(&self) -> impl Iterator<Item = (usize, &str, Option<&str>)> {
        let mut at = 0;
        self.text.split('\n').filter_map(move |line| {
            let start = at;
            at += line.len() + 1;
            let (url, version) = split(line);
            (!url.is_empty()).then_some((start, url, version))
        })
    }

    /// The entry that begins here.
    pub fn entry(&self, at: usize) -> (&str, Option<&str>) {
        split(self.text[at..].split('\n').next().unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_read_as_it_was_written() {
        let index = Index {
            fhir: vec!["4.0".into(), "4.3".into()],
            canonical: Some("http://a.org".into()),
            dependencies: vec!["b.c#1.x".into()],
            text: "http://a.org/x\t1.0.0\nhttp://a.org/y\t".into(),
        };
        let again = Index::read(&index.write()).unwrap();
        assert_eq!(again, index);
        let all: Vec<_> = again.entries().collect();
        assert_eq!(all[1], (21, "http://a.org/y", None));
        assert_eq!(again.entry(all[0].0), ("http://a.org/x", Some("1.0.0")));
        assert_eq!(Index::read(&Index::default().write()).unwrap().entries().count(), 0);
        let text = index.write();
        // One of other code.
        assert!(Index::read(&text.replacen("index/", "index/0", 1)).is_none() && text.starts_with(&head()));
        assert!((0..text.len()).all(|n| Index::read(&text[..n]).is_none()));
    }
}
