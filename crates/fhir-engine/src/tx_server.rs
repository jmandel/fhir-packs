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

pub struct TxPolicy {
    pub catalog: Arc<Catalog>,
    pub release: Release,
    pub origins: HashMap<(String, Option<String>), u32>,
    pub kept: HashSet<String>,
    pub defaults: HashMap<String, String>,
    pub known_systems: HashSet<String>,
    pub missing: HashSet<(String, String)>,
    pub static_gaps: Vec<Value>,

    pub providers: Vec<Value>,
}
impl std::ops::Deref for TxServer {
    type Target = TxPolicy;
    fn deref(&self) -> &TxPolicy {
        &self.policy
    }
}
#[cfg(test)]
impl std::ops::DerefMut for TxServer {
    fn deref_mut(&mut self) -> &mut TxPolicy {
        Arc::get_mut(&mut self.policy).unwrap()
    }
}
pub struct TxServer {
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) control: Mutex<Option<(std::time::Instant, Arc<std::sync::atomic::AtomicBool>)>>,
    pub policy: Arc<TxPolicy>,
    pub gaps: Mutex<Vec<Value>>,
    pub(crate) gap_epoch: std::sync::atomic::AtomicUsize,
    pub lookups: std::sync::atomic::AtomicUsize,
}
fn split(s: &str) -> (&str, Option<&str>) {
    s.split_once('|').map_or((s, None), |(u, v)| (u, Some(v)))
}
fn node(v: &Value) -> Result<Node, ServerError> {
    use json::Kind;
    Ok(Node::from(match v {
        Value::Null => Kind::Null,
        Value::Bool(b) => Kind::Boolean(*b),
        Value::String(s) => Kind::String(s.clone()),
        Value::Number(n) => Kind::Number(n.to_string()),
        Value::Array(a) => Kind::Array(json::Array {
            items: a.iter().map(node).collect::<Result<_, _>>()?,
            unquoted: vec![false; a.len()],
            extra_comma: false,
        }),
        Value::Object(o) => Kind::Object(json::Object {
            props: o
                .iter()
                .map(|(k, v)| Ok(json::Property::new(k, node(v)?)))
                .collect::<Result<_, ServerError>>()?,
            extra_comma: false,
        }),
    }))
}
fn node_to_value(node: &Node) -> Result<Value, ServerError> {
    use json::Kind;
    Ok(match &node.kind {
        Kind::Null => Value::Null,
        Kind::Boolean(b) => Value::Bool(*b),
        Kind::String(s) => Value::String(s.clone()),
        Kind::Number(n) => Value::Number(
            n.parse::<serde_json::Number>()
                .map_err(|e| failed(e.to_string()))?,
        ),
        Kind::Array(a) => Value::Array(
            a.items
                .iter()
                .map(node_to_value)
                .collect::<Result<_, _>>()?,
        ),
        Kind::Object(o) => Value::Object(
            o.props
                .iter()
                .map(|p| Ok((p.name.clone(), node_to_value(&p.value)?)))
                .collect::<Result<_, ServerError>>()?,
        ),
    })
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
    /// Evidence belongs to this validation worker. Only the immutable policy is shared.
    pub fn new(policy: Arc<TxPolicy>) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            control: Default::default(),
            policy,
            gaps: Default::default(),
            gap_epoch: Default::default(),
            lookups: Default::default(),
        }
    }
    pub fn gap(&self, reason: &str, witness: &str) {
        self.gap_epoch
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let g = json!({"reason":reason,"witness":witness});
        let mut gaps = self.gaps.lock().unwrap();
        if !gaps.contains(&g) {
            gaps.push(g)
        }
    }
    pub fn reset(&self) {
        self.gap_epoch
            .store(0, std::sync::atomic::Ordering::Relaxed);
        self.gaps.lock().unwrap().clear()
    }
    pub fn coverage(&self) -> Value {
        let gaps = self.gaps.lock().unwrap().clone();
        json!({"complete":gaps.is_empty(),"staticGaps":self.static_gaps,"runtimeGaps":gaps,"gaps":gaps,"coverageNotes":[],"providers":self.providers})
    }
    fn absent(&self, sys: &str, v: Option<&str>) -> bool {
        let pin = v.or_else(|| self.defaults.get(sys).map(String::as_str));
        self.missing
            .iter()
            .any(|(s, ver)| s == sys && pin.is_none_or(|p| p == ver))
    }
    fn run(&self, kind: &str, op: &str, params: Value) -> Result<Value, TxError> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((deadline, cancel)) = self.control.lock().unwrap().clone() {
            return self.controlled(kind, op, params, cancel, deadline);
        }
        self.controlled(
            kind,
            op,
            params,
            Arc::new(false.into()),
            fhirsmith_next::clock::Instant::now() + std::time::Duration::from_secs(10),
        )
    }
    #[inline(always)]
    fn controlled(
        &self,
        kind: &str,
        op: &str,
        mut params: Value,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        deadline: fhirsmith_next::clock::Instant,
    ) -> Result<Value, TxError> {
        self.lookups
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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
            .with_control(deadline, cancel);
        engine::execute_release(self.release, &view, kind, op, &params)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn execute_tx(
        &self,
        kind: &str,
        op: &str,
        params: Value,
        cancel: Arc<std::sync::atomic::AtomicBool>,
        timeout: std::time::Duration,
    ) -> Result<Value, TxError> {
        self.reset();
        let op = op.strip_prefix('$').unwrap_or(op);
        if !crate::native::TX_OPERATIONS.contains(&(kind, op)) {
            return Err(TxError::new(
                400,
                "not-supported",
                "unsupported pack operation",
            ));
        }
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| TxError::new(400, "invalid", "invalid timeout"))?;
        let check = || {
            if cancel.load(std::sync::atomic::Ordering::Relaxed)
                || std::time::Instant::now() >= deadline
            {
                Err(TxError::new(
                    503,
                    "timeout",
                    "operation cancelled or expired",
                ))
            } else {
                Ok(())
            }
        };
        check()?;
        let answer = self.controlled(kind, op, params.clone(), cancel.clone(), deadline);
        check()?;
        match &answer {
            Err(e) => self.gap(&e.message, kind),
            Ok(v)
                if incomplete(v)
                    || self.missing_provider(v)
                    || (op == "validate-code"
                        && field(v, "listedMembership").is_none()
                        && self.unavailable_codings(&params)) =>
            {
                self.gap("incomplete terminology evidence", kind)
            }
            _ => {}
        }
        answer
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
    fn gap_epoch(&self) -> usize {
        self.gap_epoch.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn address(&self) -> &str {
        "urn:fhirsmith:offline"
    }
    fn has_kept(&self, _: &str, vs: &Node) -> bool {
        let Some(url) = vs.str_at("url") else {
            return false;
        };
        let key = match vs.str_at("version") {
            Some(v) if !v.is_empty() => format!("{url}|{v}"),
            _ => url.to_string(),
        };
        self.kept.contains(&key)
    }
    fn declaration(&self, system: &str) -> Option<Declaration> {
        let (s, v) = split(system);
        if self.absent(s, v) {
            return None;
        }
        let view = self.catalog.view(vec![], &Value::Null);
        let content = view.terminology_content(s);
        (content != "not-present").then(|| Declaration {
            versions: view.presented_versions(s),
            content: Some(content.into()),
        })
    }
    fn find(&self, kind: &str, c: &str) -> Result<Lookup, ServerError> {
        let (u, v) = split(c);
        if self.absent(u, v) {
            self.gap("missing edition", c);
            return Ok(None);
        }
        let view = self.catalog.view(vec![], &Value::Null);
        let found = match kind {
            "CodeSystem" => view.code_system_for_validation(u, v),
            "ValueSet" => view
                .listed_value_set(u, v)
                .and_then(|r| r.listed_header())
                .or_else(|| view.resolve(kind, u, v)),
            _ => view.resolve(kind, u, v),
        };
        found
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
            || self.absent(url, version)
            || self.defaults.contains_key(url)
    }
    fn answer(&self, r: &Request, validation: bool) -> Result<Option<Reply>, ServerError> {
        let (kind, op) = operation(r.operation);
        let params = node_to_value(r.parameters)?;
        let witness = r.value_set.clone().unwrap_or_else(|| r.systems.join(","));
        let answer = match self.run(kind, op, params.clone()) {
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
    use super::*;
    fn server(paths: Vec<std::path::PathBuf>) -> TxServer {
        TxServer::new(Arc::new(crate::tx_server::TxPolicy {
            catalog: Arc::new(Catalog::load(paths, vec![]).unwrap()),
            release: Release::R4,
            origins: Default::default(),
            kept: Default::default(),
            defaults: Default::default(),
            known_systems: Default::default(),
            missing: Default::default(),
            static_gaps: vec![],
            providers: vec![],
        }))
    }
    #[test]
    fn bridge_roundtrip_preserves_parameters() {
        let original = json!({"p":[null,true,false,1,-3,0.125,"001",{"text":"Ü\n\""}]});
        assert_eq!(node_to_value(&node(&original).unwrap()).unwrap(), original);
    }

    #[test]
    fn concurrent_workers_share_only_policy() {
        let tx = server(vec![]);
        let other = TxServer::new(tx.policy.clone());
        std::thread::scope(|s| {
            s.spawn(|| tx.gap("missing", "urn:one"));
            s.spawn(|| other.gap("missing", "urn:two"));
        });
        assert_eq!(tx.coverage()["runtimeGaps"][0]["witness"], "urn:one");
        tx.reset();
        assert_eq!(other.coverage()["runtimeGaps"][0]["witness"], "urn:two");
    }

    #[test]
    fn duplicate_gaps_advance_epoch_but_report_once() {
        let tx = server(vec![]);
        for epoch in 1..=2 {
            tx.gap("missing", "urn:test");
            assert_eq!(tx.gap_epoch(), epoch);
        }
        assert_eq!(tx.gaps.lock().unwrap().len(), 1);
        tx.reset();
        assert!(tx.gaps.lock().unwrap().is_empty());
        assert_eq!(tx.gap_epoch(), 0);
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
        let path = base.join("../editions").join(name);
        path.is_file().then_some(path)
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
