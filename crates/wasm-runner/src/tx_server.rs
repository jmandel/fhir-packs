//! In-process FHIR Parameters adapter. Each invocation gets its own tx View.
use fhir_validator::json::{self, Node};
use fhir_validator::terminology::server::{
    Declaration, Lookup, Operation, Reply, Request, Server, ServerError,
};
use fhirsmith_next::{Catalog, TxError, engine, release::Release};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

pub struct TxServer {
    pub(crate) compact: Arc<crate::compact::Compact>,
    pub catalog: Arc<Catalog>,
    pub release: Release,
    pub origins: HashMap<(String, Option<String>), u32>,
    pub kept: HashSet<String>,
    pub defaults: HashMap<String, String>,
    pub known_systems: HashSet<String>,
    pub missing: HashSet<(String, String)>,
    pub static_gaps: Vec<Value>,
    pub gaps: Mutex<Vec<Value>>,
    pub providers: Vec<Value>,
    pub lookups: std::sync::atomic::AtomicUsize,
}
fn split(s: &str) -> (&str, Option<&str>) {
    s.split_once('|').map_or((s, None), |(u, v)| (u, Some(v)))
}
fn node(v: &Value) -> Result<Node, ServerError> {
    json::parse(&v.to_string()).map_err(failed)
}
fn failed(message: String) -> ServerError {
    ServerError::Failed {
        message,
        status: Some(422),
        outcome: None,
    }
}
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v["parameter"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == key)?
        .as_object()?
        .iter()
        .find(|(k, _)| k.starts_with("value"))
        .map(|(_, v)| v)
}
fn operation(op: Operation) -> (&'static str, &'static str) {
    use Operation::*;
    match op {
        ValidateCodeInCodeSystem => ("CodeSystem", "validate-code"),
        ValidateCodeInValueSet => ("ValueSet", "validate-code"),
        BatchValidateInCodeSystem => ("CodeSystem", "batch-validate-code"),
        BatchValidateInValueSet => ("ValueSet", "batch-validate-code"),
        Expand => ("ValueSet", "expand"),
        Subsumes => ("CodeSystem", "subsumes"),
        Lookup => ("CodeSystem", "lookup"),
    }
}
impl TxServer {
    pub fn gap(&self, reason: &str, witness: &str) {
        let g = json!({"reason":reason,"witness":witness});
        let mut gaps = self.gaps.lock().unwrap();
        if !gaps.contains(&g) {
            gaps.push(g)
        }
    }
    pub fn reset(&self) {
        self.compact.reset();
        self.gaps.lock().unwrap().clear()
    }
    pub fn coverage(&self) -> Value {
        let mut gaps = self.gaps.lock().unwrap().clone();
        let mut notes = vec![];
        for item in self.compact.notes.lock().unwrap().iter() {
            if item["severity"] == "warning" {
                notes.push(item.clone())
            } else if !gaps
                .iter()
                .any(|g| g["reason"] == item["reason"] && g["witness"] == item["witness"])
            {
                gaps.push(item.clone())
            }
        }
        json!({"complete":gaps.is_empty(),"staticGaps":self.static_gaps,"runtimeGaps":gaps,"gaps":gaps,"coverageNotes":notes,"providers":self.providers})
    }
    fn absent(&self, sys: &str, v: Option<&str>) -> bool {
        let pin = v.or_else(|| self.defaults.get(sys).map(String::as_str));
        self.missing
            .iter()
            .any(|(s, ver)| s == sys && pin.is_none_or(|p| p == ver))
    }
    fn check_parameters(
        &self,
        kind: &str,
        params: &mut Value,
        inherited: Option<&str>,
    ) -> Result<String, TxError> {
        let lang = field(&params, "displayLanguage")
            .and_then(Value::as_str)
            .or(inherited)
            .map(str::to_owned);
        let sys = field(
            &params,
            if kind == "CodeSystem" {
                "url"
            } else {
                "system"
            },
        )
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
        let code = field(&params, "code").and_then(Value::as_str).unwrap_or("");
        let display = field(&params, "display").and_then(Value::as_str);
        if field(&params, "url")
            .and_then(Value::as_str)
            .is_some_and(|v| v.contains("fhir_vs=ecl"))
            && self.compact.provider(pack_trust::compact::SCT).is_some()
        {
            return Err(TxError::new(
                422,
                "not-supported",
                "compact-ecl-unsupported",
            ));
        }
        if self
            .compact
            .check_display(&sys, code, display, lang.as_deref())?
        {
            if let Some(ps) = params["parameter"].as_array_mut() {
                ps.retain(|p| p["name"] != "display" && p["name"] != "displayLanguage")
            }
        }
        if let Some(ps) = params.get_mut("parameter").and_then(Value::as_array_mut) {
            for item in ps.iter_mut().filter(|p| p["name"] == "validation") {
                if let Some(child) = item.get_mut("resource") {
                    self.check_parameters(kind, child, lang.as_deref())?;
                }
            }
        }
        self.compact.inspect(params, lang.as_deref())?;
        Ok(sys)
    }
    fn run(&self, kind: &str, op: &str, mut params: Value) -> Result<Value, TxError> {
        self.lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !self.compact.editions.is_empty() {
            let sys = self.check_parameters(kind, &mut params, None)?;
            if !matches!(op, "validate-code" | "batch-validate-code")
                && self.compact.provider(&sys).is_some()
            {
                return Err(TxError::new(
                    422,
                    "not-supported",
                    "compact-operation-unsupported",
                ));
            }
        }
        engine::read_as_fhirsmith(&mut params)?;
        let scope = if kind == "ValueSet" {
            field(&params, "url")
                .and_then(Value::as_str)
                .and_then(|u| {
                    let (u, v) = split(u);
                    let ver = field(&params, "valueSetVersion")
                        .and_then(Value::as_str)
                        .or(v);
                    self.origins
                        .get(&(u.to_owned(), ver.map(str::to_owned)))
                        .copied()
                })
                .unwrap_or(0)
        } else {
            0
        };
        let view = self
            .catalog
            .view(vec![], &params)
            .with_pack_scope(scope)
            .with_control(
                fhirsmith_next::clock::Instant::now() + std::time::Duration::from_secs(10),
                Arc::new(false.into()),
            );
        engine::execute_release(self.release, &view, kind, op, &params)
    }
    pub fn direct_validate_code(
        &self,
        vs: Option<&str>,
        system: &str,
        code: &str,
        display: Option<&str>,
    ) -> Value {
        self.direct_with_language(vs, system, code, display, None)
    }
    pub fn direct_with_language(
        &self,
        vs: Option<&str>,
        system: &str,
        code: &str,
        display: Option<&str>,
        language: Option<&str>,
    ) -> Value {
        self.reset();
        let (sys, pin) = split(system);
        // Only a listed set supplies its own historical evidence. Ordinary
        // compose, implicit and bare-system requests still need lock defaults.
        let view = self.catalog.view(vec![], &Value::Null);
        let listed = vs.is_some_and(|url| {
            let (u, v) = split(url);
            view.listed_value_set(u, v).is_some()
        });
        let pin = pin.or_else(|| {
            self.defaults
                .get(sys)
                .filter(|_| !listed)
                .map(String::as_str)
        });
        let mut p = vec![json!({"name":"code","valueCode":code})];
        if let Some(url) = vs {
            let (u, v) = split(url);
            p.push(json!({"name":"url","valueUri":u}));
            if let Some(v) = v {
                p.push(json!({"name":"valueSetVersion","valueString":v}))
            }
        }
        p.push(json!({"name":if vs.is_some(){"system"}else{"url"},"valueUri":sys}));
        if let Some(v) = pin {
            p.push(json!({"name":if vs.is_some(){"systemVersion"}else{"version"},"valueString":v}))
        }
        if let Some(d) = display {
            p.push(json!({"name":"display","valueString":d}))
        }
        if let Some(l) = language {
            p.push(json!({"name":"displayLanguage","valueCode":l}))
        }
        let unknown = |reason: &str| {
            self.gap(reason, system);
            json!({"result":null,"coverage":"Uncovered","reason":reason,"witness":system,"system":sys,"code":code,"valueSet":vs})
        };
        if self
            .compact
            .provider(sys)
            .is_some_and(|p| pin.is_some_and(|v| p.desc.version != v))
        {
            return unknown("compact-version-unsupported");
        }
        if !listed && self.absent(sys, pin) {
            return unknown("missing edition");
        }
        if !listed
            && !view.can_decide_code_absence(sys, pin)
            && view.lookup(sys, pin, code).ok().flatten().is_none()
        {
            return unknown("no complete provider");
        }
        let body = match self.run(
            if vs.is_some() {
                "ValueSet"
            } else {
                "CodeSystem"
            },
            "validate-code",
            json!({"resourceType":"Parameters","parameter":p}),
        ) {
            Ok(v) => v,
            Err(e) => return unknown(&e.message),
        };
        let gap = self
            .compact
            .notes
            .lock()
            .unwrap()
            .iter()
            .find(|n| n["severity"] != "warning")
            .cloned();
        if let Some(g) = gap {
            return unknown(g["reason"].as_str().unwrap());
        }
        let Some(ok) = field(&body, "result").and_then(Value::as_bool) else {
            return unknown("missing tx result");
        };
        if incomplete(&body) {
            return unknown("incomplete terminology evidence");
        }
        let membership = field(&body, "listedMembership").and_then(Value::as_bool);
        if listed && membership.is_none() {
            return unknown("missing listed evidence");
        }
        let absent = membership == Some(false)
            || membership.is_none()
                && !ok
                && display.is_none()
                && view.can_decide_code_absence(sys, pin)
                && view.lookup(sys, pin, code).is_ok_and(|f| f.is_none());
        json!({"result":ok,"membership":membership,"domain":if vs.is_some(){"ValueSet"}else{"CodeSystem"},"coverage":if absent{"ProvenAbsent"}else{"Known"},"system":sys,"code":code,"version":field(&body,"version"),"display":field(&body,"display"),"inactive":field(&body,"inactive"),"message":field(&body,"message"),"parameters":body})
    }
}
fn incomplete(v: &Value) -> bool {
    match v {
        Value::Array(a) => a.iter().any(incomplete),
        Value::Object(o) => {
            matches!(
                o.get("code").and_then(Value::as_str),
                Some(
                    "not-supported"
                        | "vs-invalid"
                        | "not-found"
                        | "unknown-system"
                        | "vs-not-found"
                        | "incomplete"
                        | "exception"
                        | "timeout"
                )
            ) || o.values().any(incomplete)
        }
        _ => false,
    }
}
impl Server for TxServer {
    fn address(&self) -> &str {
        "urn:fhirsmith:offline"
    }
    fn has_kept(&self, _: &str, c: &str) -> bool {
        self.kept.contains(c)
    }
    fn declaration(&self, system: &str) -> Option<Declaration> {
        let (s, v) = split(system);
        if self.absent(s, v) {
            return None;
        }
        let view = self.catalog.view(vec![], &Value::Null);
        let versions = view.presented_versions(s);
        let complete = view.can_decide_code_absence(s, v);
        // A listed version may be a metadata-only declaration. Match the
        // TerminologyCapabilities rule for non-executable package resources.
        if !complete
            && !view
                .resolve("CodeSystem", s, v)
                .is_some_and(|cs| cs["content"] == "fragment")
        {
            return None;
        }
        Some(Declaration {
            versions,
            content: Some(if complete { "complete" } else { "fragment" }.into()),
        })
    }
    fn find(&self, kind: &str, c: &str) -> Result<Lookup, ServerError> {
        let (u, v) = split(c);
        if self.absent(u, v) {
            self.gap("missing edition", c);
            return Ok(None);
        }
        let view = self.catalog.view(vec![], &Value::Null);
        let stub = if kind == "ValueSet" {
            view.listed_value_set(u, v).and_then(|r| r.listed_header())
        } else {
            None
        };
        stub.or_else(|| view.resolve(kind, u, v))
            .map(|r| Ok((self.address().into(), Some(Arc::new(node(&r)?)))))
            .transpose()
    }
    fn ask(&self, r: &Request) -> Result<Reply, ServerError> {
        self.answer(r, false)?
            .ok_or_else(|| failed("incomplete terminology evidence".into()))
    }
    fn ask_validation(&self, r: &Request) -> Result<Option<Reply>, ServerError> {
        self.answer(r, true)
    }
}

impl TxServer {
    fn known(&self, system: &str) -> bool {
        let (url, version) = split(system);
        self.known_systems.contains(url)
            || include_str!("support-systems.txt")
                .lines()
                .any(|s| s == url)
            || self.absent(url, version)
            || self.defaults.contains_key(url)
    }
    fn answer(&self, r: &Request, validation: bool) -> Result<Option<Reply>, ServerError> {
        let (kind, op) = operation(r.operation);
        let params: Value =
            serde_json::from_str(&r.parameters.to_string()).map_err(|e| failed(e.to_string()))?;
        let witness = r.value_set.clone().unwrap_or_else(|| r.systems.join(","));
        let mut result = self.run(kind, op, params.clone());
        // A CodeableConcept needs just one member. Only retry an unsupported
        // union, never reinterpret a proven negative or a transport failure.
        if validation && result.as_ref().is_err_and(|e| e.code == "not-supported") {
            if let Some(codings) = field(&params, "codeableConcept")
                .and_then(|c| c["coding"].as_array())
                .filter(|a| a.len() > 1)
            {
                for coding in codings {
                    let mut single = params.clone();
                    let Some(p) = single["parameter"]
                        .as_array_mut()
                        .and_then(|a| a.iter_mut().find(|p| p["name"] == "codeableConcept"))
                    else {
                        break;
                    };
                    p["valueCodeableConcept"]["coding"] = json!([coding]);
                    if let Ok(answer) = self.run(kind, op, single) {
                        if field(&answer, "result") == Some(&Value::Bool(true)) {
                            result = Ok(answer);
                            break;
                        }
                    }
                }
            }
        }
        let answer = match result {
            Ok(answer) => answer,
            Err(e) => {
                self.gap(&e.message, &witness);
                if validation
                    && (e.code == "not-supported"
                        || e.code == "not-found" && r.systems.iter().any(|s| self.known(s)))
                {
                    return Ok(None);
                }
                return Err(ServerError::Failed {
                    status: Some(e.status),
                    outcome: node(&e.outcome()).ok(),
                    message: e.message,
                });
            }
        };
        if validation
            && field(&answer, "listedMembership").is_none()
            && self.unavailable_codings(&params)
        {
            self.gap("no complete provider", &witness);
            return Ok(None);
        }
        if incomplete(&answer) {
            self.gap("incomplete terminology evidence", &witness);
            if validation && (op == "batch-validate-code" || self.missing_provider(&answer)) {
                return Ok(None);
            }
        }
        Ok(Some(Reply {
            address: self.address().into(),
            body: node(&answer)?,
        }))
    }
    fn unavailable_codings(&self, p: &Value) -> bool {
        let codings = field(p, "codeableConcept").and_then(|c| c["coding"].as_array());
        let mut inputs = field(p, "coding")
            .into_iter()
            .chain(codings.into_iter().flatten())
            .peekable();
        if inputs.peek().is_none() {
            return false;
        }
        let view = self.catalog.view(vec![], &Value::Null);
        inputs.all(|c| {
            let (Some(s), Some(code)) = (c["system"].as_str(), c["code"].as_str()) else {
                return false;
            };
            let version = c["version"].as_str();
            self.known(s)
                && !view.can_decide_code_absence(s, version)
                && view.lookup(s, version, code).is_ok_and(|f| f.is_none())
        })
    }
    fn missing_provider(&self, answer: &Value) -> bool {
        if field(answer, "result") == Some(&Value::Bool(true)) {
            return false;
        }
        answer["parameter"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| {
                matches!(
                    p["name"].as_str(),
                    Some("x-unknown-system" | "x-caused-by-unknown-system")
                ) && p["valueCanonical"].as_str().is_some_and(|s| self.known(s))
            })
    }
}

#[cfg(test)]
mod tests {
    mod matrix {
        include!("matrix.rs");
    }
    #[test]
    fn compact_parity() {
        use crate::compact::Compact;
        use pack_trust::compact::*;
        let Ok(path) = std::env::var("COMPACT_TEST_DIR") else {
            return;
        };
        let mut tx = server(vec![]);
        let mut compact = Compact::default();
        let mut resources = vec![];
        for d in std::fs::read_dir(path).unwrap() {
            let dir = d.unwrap().path();
            let desc: Descriptor =
                serde_json::from_slice(&std::fs::read(dir.join("descriptor.json")).unwrap())
                    .unwrap();
            let mut b = std::fs::read(dir.join(&desc.compact.codes_sha)).unwrap();
            let p = Projection::open(desc.clone(), &b, None).unwrap();
            b[0] ^= 1;
            assert!(Projection::open(desc.clone(), &b, None).is_err());
            resources.push(Compact::stub(&p));
            tx.defaults
                .insert(desc.system.clone(), desc.version.clone());
            compact.editions.insert(desc.system, Arc::new(p));
        }
        tx.compact = Arc::new(compact);
        let mut batch = json!({"parameter":[{"name":"validation","resource":{"parameter":[
            {"name":"url","valueUri":LOINC},{"name":"code","valueCode":"718-7"},{"name":"display","valueString":"X"}
        ]}}]});
        assert!(tx.check_parameters("CodeSystem", &mut batch, None).is_ok());
        assert_eq!(tx.coverage()["complete"], false);
        assert_eq!(
            tx.coverage()["runtimeGaps"][0]["reason"],
            "compact-display-unchecked"
        );
        tx.reset();
        for (prop, url) in [("CLASSTYPE", "urn:class"), ("unsupported", "urn:bad")] {
            resources.push(json!({"resourceType":"ValueSet","url":url,"status":"active","compose":{"include":[{"system":LOINC,"filter":[{"property":prop,"op":"=","value":"2"}]}]}}));
        }
        tx.catalog = Arc::new(
            Catalog::load(vec![], resources)
                .unwrap()
                .with_point_provider(tx.compact.clone()),
        );
        for (s, c, url, result) in [
            (LOINC, "718-7", "urn:class", json!(false)),
            (LOINC, "85354-9", "urn:class", json!(true)),
            (LOINC, "718-7", "urn:bad", Value::Null),
            (
                SCT,
                "22298006",
                "http://snomed.info/sct?fhir_vs=isa/404684003",
                json!(true),
            ),
            (
                SCT,
                "22298006",
                "http://snomed.info/sct?fhir_vs=isa/12345",
                Value::Null,
            ),
            (
                SCT,
                "22298006",
                "http://snomed.info/sct?fhir_vs=ecl/abc",
                Value::Null,
            ),
        ] {
            let a = tx.direct_validate_code(Some(url), s, c, None);
            assert_eq!(a["result"], result);
        }
        assert_eq!(
            tx.direct_validate_code(None, LOINC, "718-7", Some("X"))["reason"],
            "compact-display-unchecked"
        );
        assert_eq!(
            tx.direct_validate_code(None, RX, "44", None)["result"],
            true
        );
    }
    use super::*;
    fn server(paths: Vec<std::path::PathBuf>) -> TxServer {
        TxServer {
            compact: Default::default(),
            catalog: Arc::new(Catalog::load(paths, vec![]).unwrap()),
            release: Release::R4,
            origins: Default::default(),
            kept: Default::default(),
            defaults: Default::default(),
            known_systems: Default::default(),
            missing: Default::default(),
            static_gaps: vec![],
            gaps: Default::default(),
            providers: vec![],
            lookups: Default::default(),
        }
    }
    #[test]
    fn package_metadata_does_not_shadow_factories_or_advertise_fragments() {
        let mut tx = server(vec![]);
        for (system, content, expected) in [
            ("https://www.usps.com/", "not-present", Some("complete")),
            ("urn:iso:std:iso:3166", "not-present", Some("complete")),
            ("urn:unavailable", "not-present", None),
            ("urn:fragment", "fragment", Some("fragment")),
        ] {
            let base = Catalog::load(vec![], vec![]).unwrap();
            let cs = base.index(&json!({"resourceType":"CodeSystem","url":system,"version":"1.0.0","content":content,"status":"active"}));
            let key = |v| (0, "CodeSystem".into(), system.to_string(), v);
            tx.catalog = Arc::new(base.bind_resources(vec![cs.clone()]).with_pack_routes(
                HashMap::from([
                    (key(None), Some(cs.clone())),
                    (key(Some("1.0.0".into())), Some(cs)),
                ]),
            ));
            assert_eq!(
                tx.declaration(system).and_then(|d| d.content).as_deref(),
                expected
            );
            assert_eq!(
                tx.catalog
                    .view(vec![], &Value::Null)
                    .resolve("CodeSystem", system, Some("1.0.0"))
                    .unwrap()["content"],
                content
            );
        }
    }

    #[test]
    fn instance_lookup_and_subsumes_respect_explicit_routes() {
        use fhirsmith_next::{Indexed, PackFallback};
        const SYS: &str = "http://example.org/choices";
        struct Fallback(Arc<Indexed>);
        impl PackFallback for Fallback {
            fn get(&self, kind: &str, url: &str, v: Option<&str>) -> Option<&Arc<Indexed>> {
                (kind == "CodeSystem" && url == SYS && v.is_none()).then_some(&self.0)
            }
        }
        let mut tx = server(vec![]);
        let base = Catalog::load(vec![], vec![]).unwrap();
        let index = |display: &str| {
            base.index(&json!({
                "resourceType":"CodeSystem","url":SYS,"status":"active","content":"complete",
                "hierarchyMeaning":"is-a","caseSensitive":true,
                "concept":[{"code":"A","display":display,"concept":[{"code":"B"}]}]
            }))
        };
        let fallback = Arc::new(Fallback(index("Fallback")));
        let selected = index("Selected");
        let key = |scope| (scope, "CodeSystem".into(), SYS.into(), None);
        tx.catalog = Arc::new(
            base.with_pack_routes(HashMap::from([(key(1), Some(selected)), (key(2), None)]))
                .with_pack_fallback(fallback),
        );
        let scoped = |scope| {
            tx.catalog
                .view(vec![], &Value::Null)
                .with_pack_scope(scope)
                .resolve("CodeSystem", SYS, None)
        };
        assert_eq!(scoped(1).unwrap()["concept"][0]["display"], "Selected");
        assert!(scoped(2).is_none());
        let params = |a, b| {
            json!({"resourceType":"Parameters","parameter":[
                {"name":"system","valueUri":SYS},a,b
            ]})
        };
        let lookup = tx
            .run(
                "CodeSystem",
                "lookup",
                params(
                    json!({"name":"code","valueCode":"A"}),
                    json!({"name":"property","valueCode":"display"}),
                ),
            )
            .unwrap();
        assert_eq!(field(&lookup, "display"), Some(&json!("Fallback")));
        let sub = tx
            .run(
                "CodeSystem",
                "subsumes",
                params(
                    json!({"name":"codeA","valueCode":"A"}),
                    json!({"name":"codeB","valueCode":"B"}),
                ),
            )
            .unwrap();
        assert_eq!(field(&sub, "outcome"), Some(&json!("subsumes")));
    }

    #[test]
    fn missing_system_never_means_false() {
        let server = server(vec![]);
        let answer = server.direct_validate_code(None, "http://snomed.info/sct", "22298006", None);
        assert_eq!(answer["coverage"], "Uncovered");
        assert!(answer["result"].is_null());
        assert_eq!(server.coverage()["complete"], false);
    }
    fn find_edition(name: &str) -> Option<std::path::PathBuf> {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for rel in ["../editions", "../../../fhir-wasm-spike/editions"] {
            let p = base.join(rel).join(name);
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }
    #[test]
    fn real_edition() {
        let Some(path) = find_edition("sct-test-20250909.db") else {
            return;
        };
        let server = server(vec![path]);
        let a = server.direct_validate_code(None, "http://snomed.info/sct", "138875005", None);
        assert_eq!(a["result"], true, "{a}");
    }
    #[test]
    fn native_loinc_controls() {
        let system = "http://loinc.org";
        let vs = "urn:test:class-2";
        let value_set = json!({"resourceType":"ValueSet","url":vs,"version":"1","status":"active",
            "compose":{"include":[{"system":system,"version":"2.83","filter":[{"property":"CLASSTYPE","op":"=","value":"2"}]}]}});
        let Some(path) = find_edition("loinc-2.83.db") else {
            return;
        };
        let mut tx = server(vec![]);
        tx.catalog = Arc::new(Catalog::load(vec![path], vec![value_set]).unwrap());
        tx.defaults.insert(system.into(), "2.83".into());
        tx.static_gaps.push(json!({"reason":"static"}));
        for (url, sys, code, result, coverage) in [
            (None, system, "718-7", json!(true), "Known"),
            (None, system, "85354-9", json!(true), "Known"),
            (None, system, "999999999-9", json!(false), "ProvenAbsent"),
            (
                None,
                "http://loinc.org|2.82",
                "718-7",
                Value::Null,
                "Uncovered",
            ),
            (Some(vs), system, "718-7", json!(false), "Known"),
            (Some(vs), system, "85354-9", json!(true), "Known"),
        ] {
            let a = tx.direct_validate_code(url, sys, code, None);
            assert_eq!(a["result"], result, "{a}");
            assert_eq!(a["coverage"], coverage, "{a}");
            assert_eq!(tx.coverage()["complete"], coverage != "Uncovered");
            assert_eq!(tx.coverage()["staticGaps"][0]["reason"], "static");
        }
    }
    #[test]
    fn procedural() {
        let server = server(vec![]);
        for (s, c) in [
            ("http://unitsofmeasure.org", "mg"),
            ("urn:ietf:bcp:47", "en-US"),
            ("urn:ietf:bcp:13", "text/plain"),
        ] {
            let a = server.direct_validate_code(None, s, c, None);
            assert_eq!(a["result"], true, "{a}");
        }
    }
}
