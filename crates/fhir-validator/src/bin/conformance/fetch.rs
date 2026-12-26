//! What `ValidationTests` answers when the validator asks for things that are not at hand.
//!
//! Own texts: this program runs the test suite, for us.

use super::setup::Library;
use super::{read_json, CASES, PACKAGES};
use fhir_validator::context::{Context, Resource};
use fhir_validator::element::Tree;
use fhir_validator::formats::web::{self, NoWeb, Response, Web};
use fhir_validator::json::Node;
use fhir_validator::online::access::Access;
use fhir_validator::online::fetcher::{fetch_definition, StoredIssuers};
use fhir_validator::package::PackageInfo;
use fhir_validator::parse_json;
use fhir_validator::parse_xml;
use fhir_validator::validator::advisor::{Advisor, ContainedPolicy, Destination, Fetcher, Packages, ReferencePolicy};
use fhir_validator::validator::{Failure, Result};
use std::path::Path;
use std::sync::Arc;

pub struct CaseAdvisor {
    references: ReferencePolicy,
    contained: ContainedPolicy,
}

impl CaseAdvisor {
    pub fn new(config: &Node) -> std::result::Result<CaseAdvisor, String> {
        let references = match config.str_at("validateReference") {
            None => ReferencePolicy::Ignore,
            Some(name) => ReferencePolicy::from_name(name).ok_or(format!("unknown policy {name}"))?,
        };
        let contained = match config.str_at("validateContains") {
            None | Some("CHECK_VALID") => ContainedPolicy::CheckValid,
            Some("IGNORE") => ContainedPolicy::Ignore,
            Some(name) => return Err(format!("unknown policy {name}")),
        };
        Ok(CaseAdvisor { references, contained })
    }
}

impl Advisor for CaseAdvisor {
    fn reference_policy(&self, _: &str, _: &str, _: Destination) -> ReferencePolicy {
        self.references
    }

    fn contained_policy(&self, _: &str) -> ContainedPolicy {
        self.contained
    }

    fn relative_date_placeholder(&self) -> Option<&str> {
        Some("XXX")
    }
}

/// Finds referenced resources among the test files.
pub struct CaseFetcher {
    fetches_canonicals: bool,
    access: Access,
}

impl CaseFetcher {
    pub fn new(config: &Node, access: Access) -> CaseFetcher {
        let fetches = config.get("fetch-canonicals").and_then(Node::as_bool) == Some(true);
        CaseFetcher { fetches_canonicals: fetches, access }
    }
}

fn load(context: &Context, name: &str) -> Result<Option<Arc<Tree>>> {
    let file = |ending: &str| Path::new(CASES).join(format!("{}.{ending}", name.replace('/', "-").to_lowercase()));
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| Failure::Missing(e.to_string()));
    let (tree, _) = if file("json").exists() {
        parse_json::parse(context, &read(&file("json"))?, parse_json::Options::default())?
    } else if file("xml").exists() {
        parse_xml::parse(context, read(&file("xml"))?.as_bytes(), parse_xml::Options::default())?
    } else {
        return Ok(None);
    };
    Ok(tree.map(Arc::new))
}

impl Fetcher for CaseFetcher {
    fn fetch(&self, context: &Context, url: &str) -> Result<Option<Arc<Tree>>> {
        if url == "Patient/test" {
            let patient = r#"{"resourceType":"Patient"}"#;
            let (tree, _) = parse_json::parse(context, patient, parse_json::Options::default())?;
            return Ok(tree.map(Arc::new));
        }
        match load(context, url)? {
            Some(tree) => Ok(Some(tree)),
            None => url.split_once('/').map_or(Ok(None), |(_, tail)| load(context, tail)),
        }
    }

    fn resolves(&self, _: &Context, url: &str, _: &str) -> Result<bool> {
        Ok(!url.contains("example.org") && !url.starts_with("http://hl7.org/fhir/invalid"))
    }

    fn fetches_canonicals(&self, _url: &str) -> bool {
        self.fetches_canonicals
    }

    fn fetch_canonical(&self, context: &Context, url: &str) -> Result<Option<Resource>> {
        if !self.fetches_canonicals {
            return Ok(None);
        }
        let node = fetch_definition(&self.access, context, url)?;
        Ok(Some(Resource { node: Arc::new(node), package: None }))
    }

    fn fetch_raw(&self, url: &str) -> Result<Vec<u8>> {
        if url.starts_with("https://example.com/") {
            return Err(Failure::Exception("EXAMPLE_COM_PLACEHOLDER_ERROR".into()));
        }
        Err(Failure::Missing("reading attachments from the web".into()))
    }
}

/// The local packages, which stand for the registry.
pub struct Local(pub Arc<Library>);

impl Packages for Local {
    fn id_of(&self, url: &str, _: Option<&str>) -> Result<Option<String>> {
        let id = url.rsplit('/').next().unwrap_or(url);
        let base = url.split("/ImplementationGuide/").next().unwrap_or(url);
        Ok(self.url_of(id)?.filter(|c| c == base).map(|_| id.to_string()))
    }

    fn url_of(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.versions(id).first().and_then(|v| self.0.get(&format!("{id}#{v}")).ok()?.info.canonical.clone()))
    }

    fn package(&self, id: &str, version: &str) -> Result<Option<PackageInfo>> {
        Ok(self.0.get(&format!("{id}#{version}")).ok().map(|p| p.info.clone()))
    }

    fn core(&self, version: &str) -> fhir_validator::validator::Result<Arc<Context>> {
        self.0.core(version).map_err(Failure::Missing)
    }
}

/// The web as `ValidationTests` presents it, with a stored copy of the list of trusted issuers, which
/// that reads from the web.
pub struct CaseWeb;

impl Web for CaseWeb {
    fn get(&self, url: &str, accept: &str) -> web::Result<Response> {
        StoredIssuers(Path::new(PACKAGES).join("vci-issuers.json"), NoWeb).get(url, accept)
    }

    fn post(&self, url: &str, body: &[u8], content_type: &str, accept: &str) -> web::Result<Response> {
        NoWeb.post(url, body, content_type, accept)
    }

    fn keys(&self, url: &str) -> web::Result<Node> {
        if url == "https://test.fhir.org/icao/.well-known/jwks.json" {
            let file = Path::new(CASES).join("test.fhir.org-jwks.json");
            return read_json(&file).map_err(web::Failure::Failed);
        }
        if url.starts_with("http://local.fhir.org:960/") {
            return Err(web::Failure::Failed("Connection refused".into()));
        }
        web::get_json(self, url)
    }
}
