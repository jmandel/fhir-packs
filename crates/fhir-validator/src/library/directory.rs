//! Which packages the servers have, and which guide owns an address: a server's own list of all packages.
//!
//! With the list at hand, nobody has to be asked about an address that stands in somebody's content.
//!
//! Own texts: Java has no library of packages.

use super::is_basic;
use crate::json::{self, escape, Node};
use crate::version;
use std::collections::HashMap;

/// So many packages are tried for one address. Several can have the same canonical URL.
const MOST_OWNERS: usize = 3;

/// A package of a server, in its latest version.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub id: String,
    /// Perhaps a ballot.
    pub version: String,
    /// The version of FHIR, such as `4.0`.
    pub fhir: String,
    pub canonical: Option<String>,
    pub about: Option<String>,
}

#[derive(Debug, Default)]
pub struct Directory {
    /// In the order of their ids.
    packages: Vec<Listed>,
    /// By canonical URL, which has no `/` at its end. The first one is asked first.
    owners: HashMap<String, Vec<usize>>,
    /// The length of the longest of these URLs.
    longest: usize,
}

impl Directory {
    pub fn new(mut packages: Vec<Listed>) -> Directory {
        packages.sort_by(|a, b| a.id.cmp(&b.id));
        // Of two servers, the first one counts.
        packages.dedup_by(|b, a| a.id == b.id);
        let mut owners: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, p) in packages.iter().enumerate().filter(|(_, p)| !is_basic(&p.id)) {
            // What FHIR itself defines is always there, whoever else uses its address.
            if let Some(url) = p.canonical.as_deref().map(|c| c.trim_end_matches('/')).filter(|c| *c != "http://hl7.org/fhir") {
                owners.entry(url.into()).or_default().push(i);
            }
        }
        for all in owners.values_mut() {
            all.sort_by_key(|&i| (packages[i].id.len(), i));
        }
        let longest = owners.keys().map(String::len).max().unwrap_or(0);
        Directory { packages, owners, longest }
    }

    /// The answer of a server to `catalog?pkgcanonical=`.
    pub fn read(text: &str) -> Result<Directory, String> {
        let list = json::parse(text)?;
        let list = list.as_array().ok_or("a list of packages is expected")?;
        let read = |n: &Node| {
            let text = |name: &str| n.str_at(name).map(str::to_string);
            Some(Listed {
                id: text("name")?,
                version: text("version")?,
                fhir: text("fhirVersion").and_then(|v| version::maj_min(&v)).unwrap_or_default(),
                canonical: text("canonical"),
                about: text("description"),
            })
        };
        let packages: Vec<Listed> = list.iter().filter_map(read).collect();
        if packages.is_empty() { Err("a list of packages is expected".into()) } else { Ok(Directory::new(packages)) }
    }

    /// The same as text, in the form of a server.
    pub fn text(&self) -> String {
        let one = |p: &Listed| {
            let more = [("fhirVersion", Some(&p.fhir)), ("canonical", p.canonical.as_ref()), ("description", p.about.as_ref())];
            let more: String = more.iter().filter_map(|(n, v)| Some(format!(",\"{n}\":\"{}\"", escape(v.as_ref()?)))).collect();
            format!("{{\"name\":\"{}\",\"version\":\"{}\"{more}}}", escape(&p.id), escape(&p.version))
        };
        format!("[{}]\n", self.packages.iter().map(one).collect::<Vec<_>>().join(",\n"))
    }

    pub fn packages(&self) -> &[Listed] {
        &self.packages
    }

    pub fn get(&self, id: &str) -> Option<&Listed> {
        let at = self.packages.binary_search_by(|p| p.id.as_str().cmp(id)).ok()?;
        Some(&self.packages[at])
    }

    /// The packages whose guide has this canonical URL, for a version of FHIR such as `4.0`, or for any.
    pub fn with_canonical(&self, url: &str, fhir: Option<&str>) -> Vec<&Listed> {
        let all = self.owners.get(url.trim_end_matches('/')).into_iter().flatten().map(|&i| &self.packages[i]);
        all.filter(|p| fhir.is_none_or(|f| p.fhir == f)).take(MOST_OWNERS).collect()
    }

    /// The packages that can define what is at an address: those of the longest canonical URL that it begins with.
    pub fn owners(&self, url: &str, fhir: Option<&str>) -> Vec<&Listed> {
        // An address can have any length, and before a second `/` there is nothing new.
        let ends = url.match_indices('/').map(|(at, _)| at).take_while(|at| *at <= self.longest);
        let ends = ends.filter(|at| !url[..*at].ends_with('/')).collect::<Vec<_>>();
        ends.into_iter().rev().map(|end| self.with_canonical(&url[..end], fhir)).find(|all| !all.is_empty()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_guide_that_owns_an_address() {
        let one = |id: &str, version: &str, fhir: &str, url: &str| format!(r#"{{"name":"{id}","version":"{version}","fhirVersion":"{fhir}","canonical":"{url}","kind":"fhir.ig"}}"#);
        let list = [
            one("hl7.fhir.r4.core", "4.0.1", "4.0.1", "http://hl7.org/fhir"),
            one("hl7.fhir.r4.examples", "4.0.1", "4.0.1", "http://hl7.org/fhir"),
            one("us.core.r4", "8.0.0", "4.0.1", "http://hl7.org/fhir/us/core"),
            one("us.core.r4b", "8.0.0", "4.3.0", "http://hl7.org/fhir/us/core"),
            one("us.core", "9.0.0-ballot", "4.0.1", "http://hl7.org/fhir/us/core/"),
            one("us", "1.0.0", "4.0.1", "http://hl7.org/fhir/us"),
            r#"{"name":"nameless","version":"1.0.0"}"#.to_string(),
        ];
        let d = Directory::read(&format!("[{}]", list.join(","))).unwrap();
        let ids = |url: &str, fhir| d.owners(url, fhir).iter().map(|p| p.id.as_str()).collect::<Vec<_>>();
        let patient = "http://hl7.org/fhir/us/core/StructureDefinition/patient";
        assert_eq!(ids(patient, Some("4.0")), ["us.core", "us.core.r4"]);
        assert_eq!(ids(patient, Some("4.3")), ["us.core.r4b"]);
        assert_eq!(ids(patient, None), ["us.core", "us.core.r4", "us.core.r4b"]);
        assert!(ids(patient, Some("5.0")).is_empty());
        assert_eq!(ids("http://hl7.org/fhir/us/corelike/StructureDefinition/x", Some("4.0")), ["us"]);
        assert!(ids("http://hl7.org/fhir/StructureDefinition/Patient", Some("4.0")).is_empty() && ids("http://x.org/y", None).is_empty() && ids("urn:x", None).is_empty());
        assert_eq!(d.get("us").unwrap().version, "1.0.0");
        assert_eq!(Directory::read(&d.text()).unwrap().packages(), d.packages());
        assert!(Directory::read("{}").is_err() && Directory::read("[]").is_err());
    }
}
