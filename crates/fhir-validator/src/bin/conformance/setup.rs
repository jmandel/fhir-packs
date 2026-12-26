//! Prepares the validator for a test, as `ValidationTests` does with each option of the manifest.
//!
//! Own texts: this program runs the test suite, for us.

use super::web::Recorded;
use super::fetch::{CaseAdvisor, CaseFetcher, CaseWeb, Local};
use super::{read_json, release, CASES, PACKAGES};
use fhir_validator::context::Context;
use fhir_validator::online::fetcher::Online;
use fhir_validator::online::files::LocalFiles;
use fhir_validator::online::packages::Packages;
use fhir_validator::online::terminology::replay;
use fhir_validator::convert;
use fhir_validator::definitions::StructureDefinition;
use fhir_validator::json::Node;
use fhir_validator::package::Package;
use fhir_validator::snapshot;
use fhir_validator::terminology::model::Coding;
use fhir_validator::terminology::parameters::Parameters;
use fhir_validator::terminology::{Disused, Replay, Server, Shared, Terminology};
use fhir_validator::tree;
use fhir_validator::validator::advisor::{Advisor, Fetcher, Suppressions};
use fhir_validator::validator::settings::{Advice, Matchetypes, Settings};
use fhir_validator::validator::{Structure, Validator};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

type Result<T> = std::result::Result<T, String>;

/// A copy of https://fhir.github.io/ig-registry/additional-resources.json. Tests that need it are not
/// run if it is absent.
const ADDITIONAL_RESOURCES: &str = "work/jar/additional-resources.json";
const TX_CACHE: &str =
    "reference/java-src/org.hl7.fhir.validation/src/test/resources/txCache/org.hl7.fhir.validation";

/// Packages from the local folder, each read once.
pub struct Library {
    /// Versions that moving labels stood for when the packages were fetched.
    resolved: Node,
    packages: Mutex<HashMap<String, Arc<Package>>>,
    /// Definitions of FHIR versions alone, for tests of another version that look at them.
    cores: Mutex<HashMap<String, Arc<Context>>>,
    /// Whether to ask the web for what is not recorded.
    record: bool,
}

impl Library {
    pub fn open(record: bool) -> Result<Library> {
        let resolved = read_json(&Path::new(PACKAGES).join("resolved.json"))?;
        Ok(Library { resolved, packages: Mutex::default(), cores: Mutex::default(), record })
    }

    /// The versions of a package that are at hand.
    pub fn versions(&self, id: &str) -> Vec<String> {
        let files = std::fs::read_dir(PACKAGES).into_iter().flatten().flatten();
        let names = files.filter_map(|f| f.file_name().into_string().ok());
        let version = |n: String| Some(n.strip_prefix(id)?.strip_prefix('#')?.strip_suffix(".tgz")?.to_string());
        let mut versions: Vec<String> = names.filter_map(version).collect();
        versions.sort();
        versions
    }

    /// The definitions of a FHIR version such as `4.3`.
    pub fn core(&self, version: &str) -> Result<Arc<Context>> {
        let mut cores = self.cores.lock().unwrap();
        if let Some(c) = cores.get(version) {
            return Ok(c.clone());
        }
        let context = Arc::new(Context::new(self.get(release(version).1)?));
        cores.insert(version.to_string(), context.clone());
        Ok(context)
    }

    pub fn get(&self, name: &str) -> Result<Arc<Package>> {
        let labels = [name.to_string(), format!("{name}#current"), format!("{name}#")];
        let resolved = labels.iter().find_map(|l| self.resolved.str_at(l)).unwrap_or(name);
        if let Some(p) = self.packages.lock().unwrap().get(resolved) {
            return Ok(p.clone());
        }
        let file = Path::new(PACKAGES).join(format!("{resolved}.tgz"));
        let package = Arc::new(Package::read(&file).map_err(|e| format!("package {name}: {e}"))?);
        Ok(self.packages.lock().unwrap().entry(resolved.to_string()).or_insert(package).clone())
    }
}

/// What all tests for a version of FHIR share.
pub struct Base {
    pub context: Arc<Context>,
    replay: Arc<Replay>,
    shared: Arc<Shared>,
}

/// Packages that a test leaves behind for the ones after it. The fetcher of this test finds the
/// package of a questionnaire on the web, and loads it into what all tests of the version share.
const LEFT_BEHIND: [(&str, &str); 1] = [("R4.qr-bad-ref3", "hl7.fhir.uv.sdc#4.0.0")];

impl Base {
    /// What there is after a test that leaves something behind, with the name of that test.
    pub fn later(&self, version: &str, library: &Library) -> Result<Option<(&'static str, Base)>> {
        let prefix = format!("{}.", release(version).0);
        let Some((test, package)) = LEFT_BEHIND.iter().find(|(t, _)| t.starts_with(&prefix)) else {
            return Ok(None);
        };
        let mut context = (*self.context).clone();
        context.load_guide(package, &|name| library.get(name))?;
        let base = Base { context: Arc::new(context), replay: self.replay.clone(), shared: self.shared.clone() };
        Ok(Some((test, base)))
    }

    /// `answers` has recorded answers of terminology servers, if not those that come with Java.
    pub fn load(version: &str, manifest: &Node, library: &Library, answers: Option<&Path>) -> Result<Base> {
        let (_, core, suffix) = release(version);
        let mut context = Context::new(library.get(core)?);
        context.load_package(library.get("hl7.fhir.xver-extensions#0.1.0")?, false);
        if !suffix.is_empty() {
            let versions = manifest.get("versions").ok_or("no versions")?;
            let label = |key: &str| versions.str_at(key).unwrap_or_default().to_string();
            let tho = format!("hl7.terminology.{suffix}#{}", label("terminology"));
            let extensions = format!("hl7.fhir.uv.extensions.{suffix}#{}", label("extensions"));
            // The packages these depend on are loaded too, which adds older versions of definitions.
            context.load_guide(&tho, &|name| library.get(name))?;
            context.load_guide(&extensions, &|name| library.get(name))?;
        }
        let replay = Arc::new(replay(&answers.unwrap_or(Path::new(TX_CACHE)).join(&context.version))?);
        Ok(Base { context: Arc::new(context), replay, shared: Arc::default() })
    }
}

/// Everything a test runs with.
pub struct Setup {
    pub validator: Validator,
    pub web: Arc<Recorded>,
    /// Text of messages that are removed before comparing.
    pub suppress: Vec<String>,
}

fn flag(n: &Node, key: &str) -> bool {
    n.get(key).is_some_and(|v| v.primitive_text() == Some("true"))
}

fn texts(n: &Node, key: &str) -> Vec<String> {
    let texts = |list: &[Node]| list.iter().filter_map(|i| i.as_str().map(str::to_string)).collect();
    match n.get(key) {
        Some(v) if v.as_array().is_some() => texts(v.as_array().unwrap_or_default()),
        Some(v) => v.as_str().map(str::to_string).into_iter().collect(),
        None => Vec::new(),
    }
}

pub fn read_case_file(name: &str) -> Result<String> {
    let bytes = std::fs::read(Path::new(CASES).join(name)).map_err(|e| format!("{name}: {e}"))?;
    // The official runner decodes every file as UTF-8.
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Definitions a test needs besides those of its version.
struct Definitions<'a> {
    context: Context,
    library: &'a Library,
    changed: bool,
    config: &'a Node,
}

impl Definitions<'_> {
    fn package(&mut self, name: &str) -> Result<()> {
        let map = self.config.get("package-map");
        let find = |wanted: &str| {
            let local = map.and_then(|m| m.str_at(wanted));
            let local = local.or((wanted == name && name.ends_with(".tgz")).then_some(name));
            match local {
                Some(file) => Package::read(&Path::new(CASES).join(file)).map(Arc::new),
                None => self.library.get(wanted),
            }
        };
        self.changed = true;
        self.context.load_guide(name, &find)
    }

    /// Adds a resource from the test files, and gives its URL with its version.
    fn resource(&mut self, name: &str, version: Option<&str>) -> Result<String> {
        let source = read_case_file(name)?;
        let own = version.is_none_or(|v| v == self.context.version);
        let version = version.unwrap_or(&self.context.version).to_string();
        let node = match own {
            true => self.context.read_definition(name, &source)?,
            // XML is read by the definitions of the version it is written for.
            false => {
                let (_, core, _) = release(version.rsplit_once('.').map_or(&version, |(v, _)| v));
                Context::new(self.library.get(core)?).read_definition(name, &source)?
            }
        };
        let url = node.str_at("url").unwrap_or_default().to_string();
        // Another version may be loaded, and be later.
        let url = node.str_at("version").map_or(url.clone(), |v| format!("{url}|{v}"));
        if node.str_at("resourceType") == Some("ImplementationGuide") {
            self.context.apply_globals_of(convert::to_current(node.clone(), &version)?);
        }
        self.changed = true;
        self.context.add_resource_of(node, &version)?;
        Ok(url)
    }

    /// Adds a profile. The official runner completes the profiles that are contained in it.
    fn profile(&mut self, name: &str) -> Result<String> {
        let needs_snapshot =
            |n: &Node| n.str_at("resourceType") == Some("StructureDefinition") && n.get("snapshot").is_none();
        let node = self.context.read_definition(name, &read_case_file(name)?)?;
        if !node.list("contained").iter().any(needs_snapshot) {
            return self.resource(name, None);
        }
        let mut node = convert::to_current(node, &self.context.version)?;
        for n in tree::list_mut(&mut node, "contained").iter_mut().filter(|n| needs_snapshot(n)) {
            let sd = StructureDefinition::read(n.clone(), None);
            let sd = snapshot::generate(&self.context, &sd, &snapshot::Options::default(), None)?;
            let mut complete = tree::object();
            let elements = sd.elements_or_none().iter().map(|e| e.source.clone()).collect();
            tree::set(&mut complete, "element", tree::array(elements));
            tree::set(n, "snapshot", complete);
        }
        self.changed = true;
        let url = node.str_at("url").unwrap_or_default().to_string();
        self.context.add_resource_of(node, "6.0.0")?;
        Ok(url)
    }
}

/// The part of a test to run.
#[derive(Clone, Copy, PartialEq)]
pub enum Part<'a> {
    Base,
    Profile(&'a Node),
    Logical(&'a Node),
}

/// Prepares one part of a test. Gives the profiles or logical model to validate against.
pub fn prepare(config: &Node, part: Part, base: &Base, library: &Arc<Library>) -> Result<(Setup, Vec<Structure>)> {
    let mut d = Definitions {
        context: (*base.context).clone(),
        library,
        changed: false,
        config,
    };
    d.context.use_cross_version_packages = config.get("new-xver-mode").is_some();
    for p in texts(config, "packages") {
        d.package(&p)?;
    }
    for f in texts(config, "supporting") {
        d.resource(&f, None)?;
    }
    for f in texts(config, "supporting5") {
        d.resource(&f, Some("5.0.0"))?;
    }
    for f in texts(config, "profiles") {
        d.profile(&f)?;
    }
    if config.get("ips").is_some() {
        d.package("hl7.fhir.uv.ips#1.1.0")?;
    }
    let mut profile = None;
    if let Part::Profile(own) | Part::Logical(own) = part {
        for p in texts(own, "packages") {
            d.package(&p)?;
        }
        for f in texts(own, "supporting") {
            d.resource(&f, None)?;
        }
        profile = match (part, own.str_at("source"), own.str_at("format")) {
            (Part::Profile(_), Some(url), _) if url.starts_with("http") => Some(url.to_string()),
            (Part::Profile(_), Some(file), _) => Some(d.profile(file)?),
            (_, _, format) => format.map(str::to_string),
        };
    }
    let settings = settings(config, part, &d)?;
    // A fetcher may add to the context, and other tests are not to see that.
    let fetches = config.get("fetcher").is_some() || flag(config, "fetch-canonicals");
    let changed = d.changed || d.context.use_cross_version_packages || fetches;
    let context = if changed { Arc::new(d.context) } else { base.context.clone() };
    let mut parameters = Parameters::standard("en-US");
    if let Some(alias) = config.str_at("sct") {
        parameters.set_snomed_edition(Some(snomed_module(alias)?));
    }
    let server: Arc<dyn Server> = match flag(config, "no-tx") {
        true => Arc::new(Disused),
        false => base.replay.clone(),
    };
    let terminology = Terminology::new(context.clone(), server, base.shared.clone(), parameters);
    let own: Rc<dyn Advisor> = Rc::new(CaseAdvisor::new(config)?);
    let advisor: Rc<dyn Advisor> = match config.str_at("advisor") {
        None => own,
        Some(file) if file.ends_with(".json") => {
            Rc::new(Suppressions::from_json(&read_json(&Path::new(CASES).join(file))?, own))
        }
        Some(file) => Rc::new(Suppressions::from_text(&read_case_file(file)?, own)),
    };
    let web = Recorded::new(library.record);
    let fetcher: Box<dyn Fetcher> = match config.str_at("fetcher") {
        Some("standalone") => {
            let packages = Arc::new(Packages::new(PACKAGES, Some(web.access()))?);
            Box::new(Online::new(web.access(), packages))
        }
        _ => Box::new(CaseFetcher::new(config, web.access())),
    };
    let mut validator = Validator::new(context, terminology, settings, advisor, Some(fetcher));
    validator.packages = Some(Arc::new(Local(library.clone())));
    validator.web = Box::new(CaseWeb);
    validator.files = Box::new(LocalFiles);
    let profiles = match profile {
        None => Vec::new(),
        Some(url) => vec![validator.find_profile(&url, None).ok_or(format!("no profile {url}"))?],
    };
    Ok((Setup { validator, web, suppress: texts(config, "suppress") }, profiles))
}

fn settings(config: &Node, part: Part, d: &Definitions) -> Result<Settings> {
    let given = |key: &str| config.get(key).is_some();
    let mut s = Settings { best_practice: Advice::Ignore, check_snapshots: true, ..Settings::default() };
    s.additional_resources = read_json(Path::new(ADDITIONAL_RESOURCES)).ok().map(|n| {
        n.list("concept").iter().filter_map(|c| c.str_at("code").map(str::to_string)).collect()
    });
    if !d.context.version.starts_with(['5', '6']) {
        s.terminology.value_set_displays = true;
    }
    s.terminology.version_flexible = flag(config, "default-version");
    s.terminology.display_warnings = config.str_at("wrong-displays") == Some("warning");
    if let Some(l) = config.str_at("language") {
        s.terminology.set_languages(l);
        s.language = s.terminology.languages.as_ref().and_then(|l| Some(l.list.first()?.code.clone()));
    }
    if let Some(name) = config.str_at("certificate") {
        let bytes = std::fs::read(Path::new(CASES).join(name)).map_err(|e| format!("{name}: {e}"))?;
        s.certificates.insert(name.to_string(), bytes);
    }
    s.extension_domains = texts(config, "allowed-extension-domain");
    s.extension_domains.extend(texts(config, "allowed-extension-domains"));
    s.usage_contexts = match config.get("usage") {
        Some(u) if u.as_array().is_some() => config.list("usage").to_vec(),
        u => u.cloned().into_iter().collect(),
    };
    if let Some(j) = config.str_at("jurisdiction") {
        s.jurisdiction = Some(match j.split_once('#') {
            Some((system, code)) => Coding::new(Some(system), None, Some(code)),
            None => Coding::new(Some("urn:iso:std:iso:3166"), None, Some(&j.to_uppercase())),
        });
    }
    for p in config.get("launch-context").and_then(Node::as_object).into_iter().flat_map(|o| &o.props) {
        let value = p.value.as_str().unwrap_or_default();
        let file = Path::new(CASES).join(value);
        let place = if file.exists() { file.display().to_string() } else { value.to_string() };
        s.launch_contexts.insert(p.name.to_string(), place);
    }
    s.for_publication = flag(config, "for-publication");
    s.crumb_trails = flag(config, "crumb-trail");
    if let Some(r) = config.get("bundle-param") {
        let text = |k: &str| r.str_at(k).unwrap_or_default().to_string();
        s.bundle_rules.push((text("rule"), text("profile")));
    }
    if given("ips") {
        let profile = "http://hl7.org/fhir/uv/ips/StructureDefinition/Composition-uv-ips";
        s.bundle_rules.push(("Composition:0".into(), profile.into()));
    }
    s.best_practice = match config.str_at("best-practice") {
        None | Some("Ignore") => Advice::Ignore,
        Some("Hint") => Advice::Hint,
        Some("Warning") => Advice::Warning,
        Some("Error") => Advice::Error,
        Some(other) => return Err(format!("unknown best-practice level {other}")),
    };
    s.allow_comments = flag(config, "allow-comments");
    s.allow_examples = !given("examples") || flag(config, "examples");
    s.security_checks = flag(config, "security-checks");
    s.types_ignore_case = flag(config, "fhirpath-types-case-insensitive");
    s.no_experimental_content = flag(config, "no-experimental-content");
    if given("noHtmlInMarkdown") {
        s.html_in_markdown = Advice::Error;
    }
    if given("enforceAggregationOutsideBundles") {
        s.enforce_aggregation_outside_bundles = Some(flag(config, "enforceAggregationOutsideBundles"));
    }
    if config.get("matchetype").is_some_and(|m| m.as_object().is_none()) {
        s.matchetypes = Matchetypes::Required;
    }
    let cli = config.get("fhir-validator-cli-options");
    if let Some(n) = cli.and_then(|c| c.get("max-validation-messages")?.primitive_text()?.parse().ok()) {
        s.max_messages = Some((n, "validation-tests".into()));
    }
    s.assume_valid_rest_references = match part {
        Part::Base => flag(config, "assumeValidRestReferences"),
        Part::Profile(own) => {
            s.terminology.value_set_displays |= own.get("valueset-displays").is_some();
            flag(own, "assumeValidRestReferences")
        }
        // Java leaves the setting as it is.
        Part::Logical(_) => false,
    };
    Ok(s)
}

/// `SnomedUtilities.getCodeFromAlias`, for the aliases that the tests use.
fn snomed_module(alias: &str) -> Result<&'static str> {
    Ok(match alias {
        "intl" => "900000000000207008",
        "us" => "731000124108",
        "ca" => "20611000087101",
        "au" => "32506021000036107",
        other => return Err(format!("SNOMED CT edition {other}")),
    })
}
