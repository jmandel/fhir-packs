//! ConceptMap translation uses only the resources and clinical editions visible in this View.
use super::*;
use crate::release::Release;

/// The parameter that carries the ConceptMap of an instance-level request.
pub const INSTANCE: &str = "__instance";

const ELEMENT_COMMENT: &str =
    "http://hl7.org/fhir/6.0/StructureDefinition/extension-ConceptMap.group.element.comment";
const OLD_EQUIVALENCE: &str =
    "http://hl7.org/fhir/1.0/StructureDefinition/extension-ConceptMap.element.target.equivalence";
const UNMAPPED_RELATIONSHIP: &str =
    "http://hl7.org/fhir/5.0/StructureDefinition/extension-ConceptMap.group.unmapped.relationship";

fn equivalence_modifier(t: &Value) -> Option<&str> {
    list(t, "modifierExtension")
        .iter()
        .find(|e| field(e, "url") == Some(OLD_EQUIVALENCE))
        .and_then(|e| field(e, "valueCode").or_else(|| field(e, "valueString")))
}

fn unmapped_relationship_ext(u: &Value) -> Option<&str> {
    list(u, "extension")
        .iter()
        .find(|e| field(e, "url") == Some(UNMAPPED_RELATIONSHIP))
        .and_then(|e| field(e, "valueCode").or_else(|| field(e, "valueString")))
}

fn canonical(map: &Value) -> Option<String> {
    field(map, "url").map(|url| match field(map, "version") {
        Some(ver) => format!("{url}|{ver}"),
        None => url.to_owned(),
    })
}
fn group_system<'a>(group: &'a Value, side: &str) -> (Option<&'a str>, Option<&'a str>) {
    let Some(system) = field(group, side) else {
        return (None, None);
    };
    let (url, version) = system
        .split_once('|')
        .map_or((system, None), |(u, v)| (u, Some(v)));
    (
        Some(url),
        version.or_else(|| {
            field(
                group,
                if side == "source" {
                    "sourceVersion"
                } else {
                    "targetVersion"
                },
            )
        }),
    )
}
fn coding(system: &str, version: Option<&str>, code: &str, display: Option<&str>) -> Value {
    let mut c = json!({"system":system,"code":code});
    if let Some(v) = version {
        c["version"] = v.into();
    }
    if let Some(d) = display.filter(|s| !s.is_empty()) {
        c["display"] = d.into();
    }
    c
}

/// The map group.unmapped defers to: R5 `otherMap`, R3/R4 `url` (or `otherMap` if pre-converted).
fn other_map(unmapped: &Value, release: Release) -> Option<&str> {
    if release.is_legacy() {
        field(unmapped, "otherMap").or_else(|| field(unmapped, "url"))
    } else {
        field(unmapped, "otherMap")
    }
}

fn validate_coding(c: &Value) -> Tx<()> {
    if ["system", "code"]
        .iter()
        .any(|k| field(c, k).is_none_or(str::is_empty))
    {
        Err(invalid("A translation coding requires system and code"))
    } else {
        Ok(())
    }
}
fn split_canonical<'a>(url: &'a str, version: Option<&'a str>) -> Tx<(&'a str, Option<&'a str>)> {
    if let Some((u, v)) = url.split_once('|') {
        if version.is_some_and(|x| x != v) {
            return Err(invalid("Conflicting ConceptMap versions"));
        }
        Ok((u, Some(v)))
    } else {
        Ok((url, version))
    }
}

#[derive(Clone)]
struct Request<'a> {
    inputs: Vec<Value>,
    reverse: bool,
    input_scope: Option<&'a str>,
    output_scope: Option<&'a str>,
    output_system: Option<&'a str>,
}

impl<'a> Request<'a> {
    /// FHIRsmith reads the R4 and R5 names on either release (tx/workers/translate.js
    /// handleTypeLevelTranslate); the first selector present wins.
    fn read(release: Release, p: &'a Value) -> Tx<Self> {
        let first = |names: &[&str]| names.iter().find_map(|n| arg(p, n));
        let text = |names: &[&str]| names.iter().find_map(|n| string(p, n));
        // every coding of a CodeableConcept is translated (tx/workers/translate.js codingsOf):
        // its codings that are objects, at least one
        let codings = |cc: &Value, name: &str| {
            let all: Vec<Value> = list(cc, "coding")
                .iter()
                .filter(|c| c.is_object())
                .cloned()
                .collect();
            if all.is_empty() {
                Err(invalid(format!("{name} must contain at least one coding")))
            } else {
                Ok(all)
            }
        };
        let (mut inputs, named_target) = if let Some(c) = first(&["sourceCoding", "coding"]) {
            (vec![c.clone()], false)
        } else if let Some(cc) = arg(p, "sourceCodeableConcept") {
            (codings(cc, "sourceCodeableConcept")?, false)
        } else if let Some(cc) = arg(p, "codeableConcept") {
            (codings(cc, "codeableConcept")?, false)
        } else if let Some(code) = first(&["sourceCode", "code"]) {
            let system = text(&["sourceSystem", "system"]).ok_or_else(|| {
                invalid("system parameter is required when using code/sourceCode")
            })?;
            let code = code.as_str().ok_or_else(|| invalid("Expected a code"))?;
            let version = text(&["sourceVersion", "version"]);
            (vec![coding(system, version, code, None)], false)
        } else if let Some(c) = arg(p, "targetCoding") {
            (vec![c.clone()], true)
        } else if let Some(cc) = arg(p, "targetCodeableConcept") {
            (codings(cc, "targetCodeableConcept")?, true)
        } else if let Some(code) = first(&["targetCode", "targetcode"]) {
            let system = text(&["targetSystem", "targetsystem"]).ok_or_else(|| {
                invalid("targetSystem parameter is required when using targetCode")
            })?;
            let code = code.as_str().ok_or_else(|| invalid("Expected a code"))?;
            (
                vec![coding(system, string(p, "targetVersion"), code, None)],
                true,
            )
        } else if arg(p, INSTANCE).is_some() {
            return Err(invalid(
                "Must provide sourceCode (with system), sourceCoding, or sourceCodeableConcept",
            ));
        } else {
            return Err(invalid(
                "Must provide sourceCode+(source)system, sourceCoding, or sourceCodeableConcept, or targetCode+targetSystem), targetCoding, or targetCodeableConcept",
            ));
        };
        for c in &mut inputs {
            validate_coding(c)?;
            if !named_target
                && c.get("version").is_none()
                && let Some(v) = text(&["sourceVersion", "version"])
            {
                c["version"] = v.into();
            }
        }
        let mut scopes = (
            text(&["sourceScope", "source"]),
            text(&["targetScope", "target"]),
        );
        let mut output_system = text(&["targetSystem", "targetsystem"]);
        let mut reverse = named_target;
        if release.is_legacy() && flag(p, "reverse") {
            if named_target {
                return Err(invalid(
                    "The 'reverse' parameter cannot be combined with targetCode, targetCoding or targetCodeableConcept",
                ));
            }
            reverse = true;
        }
        // the system the answers come from; with none given FHIRsmith keeps the targetSystem
        // the target concept was named with (handleTypeLevelTranslate)
        if named_target && let Some(system) = text(&["sourceSystem", "system"]) {
            output_system = Some(system);
        }
        if reverse {
            std::mem::swap(&mut scopes.0, &mut scopes.1);
        }
        Ok(Self {
            inputs,
            reverse,
            input_scope: scopes.0,
            output_scope: scopes.1,
            output_system,
        })
    }
}

/// A match's relationship in the release's vocabulary and whether the map stated it as an
/// R4 `equivalence` (which decides where an R4 answer carries it; PR `#492` `21ff4f10` strips
/// legacy R4 `equivalence` parts on R5 responses).
#[derive(Clone)]
struct Rel {
    code: String,
    equivalence: bool,
    /// True when the source ConceptMap target carried R4 `equivalence` (or the R1/R4
    /// `modifierExtension`) set to `unmatched` or `disjoint` — even when R5 strips
    /// `equivalence` from the wire match, `isPositiveMatch` still treats it as non-positive
    /// (`tx/workers/translate.js:1562`).
    negative_equivalence: bool,
}

struct Worker<'a> {
    view: &'a View,
    req: Request<'a>,
    /// Request-supplied inline `tx-resource` ConceptMaps `(url, version)` (PR `#492` `21ff4f10`:
    /// inline R4-shaped ConceptMaps missing `target.relationship` on R5 fail 400
    /// `CONCEPTMAP_TARGET_NO_RELATIONSHIP`, while installed R4 maps remain convertible).
    inline_maps: Vec<(Option<String>, Option<String>)>,
    scopes: HashMap<(usize, String), Rc<Node>>,
    output: Vec<Value>,
    trusted: HashSet<usize>,
    /// Indices in `output` whose match carries a negative R1/R4 `equivalence` modifier
    /// (`disjoint`/`unmatched`) tracked out-of-band so no internal marker ever touches wire JSON.
    negative_matches: HashSet<usize>,
    added: bool,
    /// The normal form of each source code looked up, when it differs from the code.
    normal_forms: HashMap<(String, String), Option<String>>,
    /// a code system answering for a map it implies (translateUsingCodeSystem), which lists
    /// the translated concept first in either direction
    by_code_system: bool,
    /// the request's HTTP languages (Accept-Language), for the messages of `issues`
    langs: Option<&'a str>,
}
fn map_scope(map: &Value, source: bool) -> Option<&str> {
    // Match tx/library/conceptmap.js `sourceScope` / `targetScope`: only URI/canonical
    // scope elements are read (STU3 `sourceReference`/`targetReference` are not treated as
    // scope constraints).
    let names = if source {
        [
            "sourceScopeCanonical",
            "sourceScopeUri",
            "sourceCanonical",
            "sourceUri",
        ]
    } else {
        [
            "targetScopeCanonical",
            "targetScopeUri",
            "targetCanonical",
            "targetUri",
        ]
    };
    names.iter().find_map(|k| field(map, k))
}
fn scope_params(owner: &Value, url: &str) -> Tx<Value> {
    if let Some(id) = url.strip_prefix('#') {
        let vs = list(owner, "contained")
            .iter()
            .find(|v| v["resourceType"] == "ValueSet" && field(v, "id") == Some(id))
            .ok_or_else(|| missing(format!("Unknown contained ValueSet {url}")))?;
        Ok(parameters(vec![json!({"name":"valueSet","resource":vs})]))
    } else {
        Ok(parameters(vec![part("url", "valueUri", url)]))
    }
}
enum ScopeError {
    ValueSetNotFound,
    Other(TxError),
}

impl From<TxError> for ScopeError {
    fn from(e: TxError) -> Self {
        Self::Other(e)
    }
}

impl<'a> Worker<'a> {
    fn scope_not_found_error(url: &str, why: &str) -> TxError {
        TxError::new(
            404,
            "not-found",
            format!(
                "The value set '{url}', which is the {why}, could not be found, so the scope of the translation cannot be determined"
            ),
        )
    }

    /// Whether a coding is in a value set the request or a map names (codeInScope). A value
    /// set that cannot be found stops the operation, naming what named it (`why`;
    /// resolveScopeValueSet).
    fn in_scope(&mut self, owner: &Value, scope: Option<&str>, c: &Value, why: &str) -> Tx<bool> {
        let Some(url) = scope else {
            return Ok(true);
        };
        match self.in_value_set(owner, url, c) {
            Ok(hit) => Ok(hit),
            Err(ScopeError::ValueSetNotFound) => Err(Self::scope_not_found_error(url, why)),
            Err(ScopeError::Other(e)) => Err(e),
        }
    }
    /// FHIRsmith holds every map, nominated or discovered, to the scope it declares on the side
    /// of the given concept, and refuses to answer when that scope is not a known value set
    /// (official case translate-6b; tx/workers/translate.js filterMapsByScope).
    fn in_declared_input_scope(&mut self, map: &Value, c: &Value) -> Tx<bool> {
        let Some(url) = map_scope(map, !self.req.reverse) else {
            return Ok(true);
        };
        let why = format!(
            "{} scope of the ConceptMap '{}'",
            if self.req.reverse { "target" } else { "source" },
            field(map, "url").unwrap_or("(inline)")
        );
        match self.in_value_set(map, url, c) {
            Ok(hit) => Ok(hit),
            Err(ScopeError::ValueSetNotFound) => Err(Self::scope_not_found_error(url, &why)),
            // A scope whose code system version is not loaded holds no code, as it does for
            // $validate-code (FHIRsmith answers result=false for hl7.org/fhir/ConceptMap/102).
            Err(ScopeError::Other(e)) if e.status == 404 => Ok(false),
            Err(ScopeError::Other(e)) => Err(e),
        }
    }
    fn in_value_set(&mut self, owner: &Value, url: &str, c: &Value) -> Result<bool, ScopeError> {
        let key = (
            if url.starts_with('#') {
                owner as *const Value as usize
            } else {
                0
            },
            url.to_owned(),
        );
        if !self.scopes.contains_key(&key) {
            let p = scope_params(owner, url)?;
            // Match `tx/workers/translate.js` `codeInScope`: scope membership is evaluated
            // through `ValueSetChecker` (validation semantics), so a versionless include
            // such as `http://snomed.info/sct?fhir_vs` binds to the coding's explicit version
            // rather than rejecting non-default editions against the server's default.
            let scope_view = self.view.for_validation();
            let vs = match super::compose::resolve_root(&scope_view, &p, true) {
                Ok(vs) => vs,
                Err(e) if e.has_message_id("Unable_to_resolve_value_Set_") => {
                    return Err(ScopeError::ValueSetNotFound);
                }
                Err(e) => return Err(ScopeError::Other(e)),
            };
            let node = super::compose::compile_root(&scope_view, &vs, &p, true)?;
            if node.no_membership_definition {
                return Err(ScopeError::Other(unsupported(format!(
                    "No membership definition for ValueSet {url}"
                ))));
            }
            self.scopes.insert(key.clone(), node);
        }
        Ok(self.scopes[&key].accepts(&Key {
            system: field(c, "system").unwrap_or("").into(),
            version: field(c, "version").unwrap_or("").into(),
            code: field(c, "code").unwrap_or("").into(),
        })?)
    }
    /// The codes of a value set a map names, in the map's system, by system and code
    /// (valueSetOutcomes).
    fn members(&self, map: &Value, scope: &str, system: &str) -> Tx<Vec<Value>> {
        let mut p = scope_params(map, scope)?;
        p["parameter"].as_array_mut().unwrap().extend([
            part("count", "valueInteger", 10000),
            part("excludeNested", "valueBoolean", true),
            part("__closed-only", "valueBoolean", true),
        ]);
        let vs = expand::expand(self.view, &p, None)?;
        let rows = list(&vs["expansion"], "contains");
        if vs["expansion"]["total"].as_u64() != Some(rows.len() as u64) {
            return Err(unsupported(format!(
                "Translation requires a complete finite expansion of {scope} within 10000 concepts"
            )));
        }
        Ok(rows
            .iter()
            .filter(|c| field(c, "system").is_none_or(|s| s == system))
            .filter_map(|c| Some(coding(system, None, field(c, "code")?, None)))
            .collect())
    }
    fn matches_element(&mut self, map: &Value, element: &Value, c: &Value) -> Tx<bool> {
        if let Some(code) = field(element, "code") {
            if field(c, "code").is_some_and(|v| {
                v == code
                    || (field(c, "system")
                        .is_some_and(|s| !self.view.case_sensitive(s, field(c, "version")))
                        && v.eq_ignore_ascii_case(code))
            }) {
                return Ok(true);
            }
            // A code given in another form also matches an element written in its normal
            // form; the map's own codes are not normalised.
            return Ok(self.normal_form(c)?.is_some_and(|n| n == code));
        }
        if let Some(vs) = field(element, "valueSet") {
            let why = format!(
                "source value set of an element in ConceptMap {}",
                canonical(map).unwrap_or_default()
            );
            return self.in_scope(map, Some(vs), c, &why);
        }
        Ok(false)
    }
    fn normal_form(&mut self, c: &Value) -> Tx<Option<String>> {
        let (Some(system), Some(code)) = (field(c, "system"), field(c, "code")) else {
            return Ok(None);
        };
        let key = (
            format!("{system}|{}", field(c, "version").unwrap_or("")),
            code.to_owned(),
        );
        if let Some(normal) = self.normal_forms.get(&key) {
            return Ok(normal.clone());
        }
        let normal = match self.view.version(system, field(c, "version")) {
            Ok(v) => match self.view.fact(system, ver(&v), code) {
                Ok(Some(f)) => f.code().filter(|n| *n != code).map(str::to_owned),
                Ok(None) => None,
                Err(e) if e.status < 500 => None,
                Err(e) => return Err(e),
            },
            Err(e) if e.status >= 500 => return Err(e),
            Err(_) => None,
        };
        self.normal_forms.insert(key, normal.clone());
        Ok(normal)
    }
    /// The concepts a map element (or target, or group.unmapped) names, as FHIRsmith reports
    /// them (targetOutcomes, valueSetOutcomes): the system and code, and the display only for
    /// group.unmapped's fixed code.
    fn concepts(&self, map: &Value, e: &Value, system: &str, display: bool) -> Tx<Vec<Value>> {
        if let Some(code) = field(e, "code") {
            let display = field(e, "display").filter(|_| display);
            return Ok(vec![coding(system, None, code, display)]);
        }
        if let Some(vs) = field(e, "valueSet") {
            return self.members(map, vs, system);
        }
        Ok(Vec::new())
    }
    /// FHIRsmith's hasMatch / hasNoMap: a match whose concept has this system and code is
    /// reported once (in reverse the source concept is what is compared with the concepts
    /// already reported), and a noMap statement once per source concept.
    fn has_match(&self, concept: Option<&Value>, source: &Value) -> bool {
        let same = |a: &Value, b: &Value| a["system"] == b["system"] && a["code"] == b["code"];
        let outcome = if self.req.reverse {
            Some(source)
        } else {
            concept
        };
        self.output.iter().any(|m| {
            let parts = list(m, "part");
            let get = |name| parts.iter().find(|x| field(x, "name") == Some(name));
            match (concept, outcome) {
                (None, _) => {
                    get("noMap").is_some()
                        && get("sourceConcept").is_some_and(|x| same(&x["valueCoding"], source))
                }
                (_, Some(c)) => get("concept").is_some_and(|x| same(&x["valueCoding"], c)),
                _ => false,
            }
        })
    }
    /// One match as FHIRsmith reports it: `concept` is always the target side and
    /// `sourceConcept` the source side, in either direction, so the relationship reads as the
    /// map has it. No concept is a noMap statement. The parts come in FHIRsmith's order
    /// (translateUsingGroupsForwards/Reverse, then xv-parameters.js matchPartsFor4 for R4):
    /// an R4 `equivalence` stays where the map's relationship is, one derived from an R5
    /// `relationship` comes last; R4 also repeats `originMap` as `source`.
    fn emit(
        &mut self,
        map: &Value,
        origin: Option<&str>,
        concept: Option<Value>,
        source: Value,
        rel: Option<Rel>,
        extra: Vec<Value>,
    ) -> Tx<()> {
        self.added = true;
        if self.has_match(concept.as_ref(), &source) {
            return Ok(());
        }
        let legacy = self.view.release.is_legacy();
        let mut parts = vec![];
        let mut appended = None;
        let negative_equivalence = rel.as_ref().is_some_and(|r| r.negative_equivalence);
        match concept {
            Some(c) => {
                let concept = part("concept", "valueCoding", c);
                let source = part("sourceConcept", "valueCoding", source);
                if self.req.reverse && !self.by_code_system {
                    parts.extend([source, concept]);
                } else {
                    parts.extend([concept, source]);
                }
                if let Some(rel) = rel {
                    let relationship = part(
                        if legacy {
                            "equivalence"
                        } else {
                            "relationship"
                        },
                        "valueCode",
                        rel.code.as_str(),
                    );
                    if legacy && !rel.equivalence {
                        appended = Some(relationship);
                    } else {
                        parts.push(relationship);
                    }
                }
                parts.extend(extra);
            }
            None => {
                parts.push(part("noMap", "valueBoolean", true));
                parts.extend(extra);
                parts.push(part("sourceConcept", "valueCoding", source));
            }
        }
        if let Some(url) = origin.map(str::to_owned).or_else(|| canonical(map)) {
            let url_type = if self.view.release == Release::R3 {
                "valueUri"
            } else {
                "valueCanonical"
            };
            parts.push(part("originMap", url_type, url.clone()));
            if legacy {
                parts.push(part("source", url_type, url));
            }
        }
        parts.extend(appended);
        let idx = self.output.len();
        self.output.push(json!({"name":"match","part":parts}));
        if negative_equivalence {
            self.negative_matches.insert(idx);
        }
        Ok(())
    }
    fn comments(e: &Value, t: Option<&Value>) -> Vec<Value> {
        let mut out = vec![];
        let element = field(e, "comment").or_else(|| {
            list(e, "extension")
                .iter()
                .find(|x| field(x, "url") == Some(ELEMENT_COMMENT))
                .and_then(|x| field(x, "valueString"))
        });
        if let Some(c) = element {
            out.push(part("sourceComment", "valueString", c));
        }
        if let Some(c) = t.and_then(|t| field(t, "comment")) {
            out.push(part("targetComment", "valueString", c));
        }
        out
    }
    /// Whether a group of a map is one for this coding (listGroupsInScope /
    /// listTranslationsReverse, canonicalMatches): the group's system on the side of the
    /// coding is the coding's, and a version written into it (`system|version`, not R4's
    /// sourceVersion, which FHIRsmith does not read) is the coding's version; a target system
    /// asked for is the group's other system. Unless the target scope asked for is the map's
    /// own, which puts every group in scope.
    fn group_in_scope(&self, map: &Value, g: &Value, input: &Value) -> bool {
        let (from, to) = if self.req.reverse {
            ("target", "source")
        } else {
            ("source", "target")
        };
        let (input_sys, _) = group_system(g, from);
        let (out_sys, _) = group_system(g, to);
        let pinned = |side: &str| {
            field(g, side)
                .and_then(|s| s.split_once('|'))
                .map(|(_, v)| v)
        };
        let all = self
            .req
            .output_scope
            .zip(map_scope(map, false))
            .is_some_and(|(a, d)| {
                split_canonical(a, None).map_or(a, |x| x.0)
                    == split_canonical(d, None).map_or(d, |x| x.0)
            });
        all || !(input_sys.is_none_or(|s| Some(s) != field(input, "system"))
            || pinned(from).is_some_and(|v| field(input, "version") != Some(v))
            || self.req.output_system.is_some_and(|asked| {
                let (url, version) = split_canonical(asked, None).unwrap_or((asked, None));
                out_sys != Some(url) || pinned(to).is_some_and(|v| version != Some(v))
            }))
    }
    fn map(
        &mut self,
        map: &'a Value,
        input: &Value,
        origin: Option<&str>,
        via: Option<&str>,
        stack: &mut Vec<String>,
    ) -> Tx<()> {
        self.view.check()?;
        let reverse = self.req.reverse;
        // the whole map, every group whether it is in scope or not (translate.js
        // checkNoModifiersAnywhere, with the modifier extensions it understands)
        // (implicit rules first: translate.js checkNoImplicitRules, FHIRsmith d7681bf9)
        if let Some(refusal) = crate::modifiers::implicit_rules_refusal(map) {
            return Err(refusal);
        }
        if let Some(finding) = crate::modifiers::find(map, crate::modifiers::CONCEPTMAP_KNOWN) {
            return Err(crate::modifiers::refusal(
                "ConceptMap",
                &crate::modifiers::vurl(map),
                &finding,
            ));
        }
        let id = canonical(map).unwrap_or_else(|| "#inline".into());
        if stack.contains(&id) {
            let ref_note = match via {
                Some(raw) if raw != id => format!(" (referenced as {raw})"),
                _ => String::new(),
            };
            return Err(TxError::new(
                422,
                "business-rule",
                format!(
                    "ConceptMap {} has a circular group.unmapped.otherMap reference to {id}{ref_note}",
                    stack.last().unwrap()
                ),
            ));
        }
        if stack.len() >= 64 {
            return Err(unsupported("ConceptMap delegation exceeds 64 levels"));
        }
        stack.push(id);
        for g in list(map, "group") {
            if !self.group_in_scope(map, g, input) {
                continue;
            }
            let (from, to) = if reverse {
                ("target", "source")
            } else {
                ("source", "target")
            };
            let (input_sys, _) = group_system(g, from);
            let (out_sys, _) = group_system(g, to);
            // Forward matches preserve `group.source` as written (including `|version`, matching
            // tx/workers/translate.js `sourceConcept: { system: g.source, code: srcCode }`).
            let in_sys = if reverse {
                input_sys
            } else {
                field(g, from).or(input_sys)
            }
            .or(field(input, "system"))
            .unwrap_or("");
            // a target found forwards names the group's target as written, `system|version` too
            // (translateUsingGroupsForwards; `check_targets` splits `system|version` per
            // tx/provider.js `getCodeSystemProvider`)
            let system = if reverse {
                out_sys
            } else {
                field(g, to).or(out_sys)
            }
            .or(self.req.output_system);
            let input_code = field(input, "code").unwrap_or("");
            let mut found = false;
            for elem in list(g, "element") {
                self.view.check()?;
                if !reverse && !self.matches_element(map, elem, input)? {
                    continue;
                }
                let src_code = field(elem, "code").unwrap_or(input_code);
                if !reverse && elem["noMap"] == true {
                    found = true;
                    let src = coding(in_sys, None, src_code, None);
                    self.emit(map, origin, None, src, None, Self::comments(elem, None))?;
                    continue;
                }
                for t in list(elem, "target") {
                    if reverse && !self.matches_element(map, t, input)? {
                        continue;
                    }
                    let err_code = if reverse {
                        field(elem, "code").unwrap_or("")
                    } else {
                        src_code
                    };
                    let rel = self.relationship(map, err_code, t)?;
                    found = true;
                    let mut extra = Self::comments(elem, Some(t));
                    extra.extend(self.products(map, t)?);
                    if reverse {
                        let target = coding(in_sys, None, input_code, None);
                        let sys = system
                            .ok_or_else(|| unsupported("Translation source has no code system"))?;
                        for c in self.concepts(map, elem, sys, false)? {
                            self.emit(
                                map,
                                origin,
                                Some(target.clone()),
                                c,
                                Some(rel.clone()),
                                extra.clone(),
                            )?;
                        }
                        continue;
                    }
                    let src = coding(in_sys, None, src_code, None);
                    if field(t, "code").is_none() && field(t, "valueSet").is_none() {
                        // Per FHIR R4->R5 ConceptMap40_50 and tx/xversion/xv-conceptmap.js:141-149,
                        // ONLY R4 `equivalence = 'unmatched'` with no code lifts to `noMap: true`
                        // (with target.comment as sourceComment). An R4 `disjoint` target with no
                        // code stays a regular match carrying `{ system }` + `disjoint` + targetComment.
                        let is_unmatched_no_map = field(t, "equivalence") == Some("unmatched")
                            || (field(t, "equivalence").is_none()
                                && matches!(rel.code.as_str(), "unmatched" | "not-related-to"));
                        if is_unmatched_no_map {
                            let mut comments = Self::comments(elem, None);
                            if comments.is_empty()
                                && let Some(c) = field(t, "comment")
                            {
                                comments.push(part("sourceComment", "valueString", c));
                            }
                            self.emit(map, origin, None, src, None, comments)?;
                        } else if let Some(sys) = system {
                            self.emit(
                                map,
                                origin,
                                Some(json!({"system": sys})),
                                src,
                                Some(rel.clone()),
                                extra,
                            )?;
                        }
                        continue;
                    }
                    let sys = system
                        .ok_or_else(|| unsupported("Translation target has no code system"))?;
                    for c in self.concepts(map, t, sys, false)? {
                        self.emit(
                            map,
                            origin,
                            Some(c),
                            src.clone(),
                            Some(rel.clone()),
                            extra.clone(),
                        )?;
                    }
                }
            }
            if !found
                && !reverse
                && let Some(u) = g.get("unmapped")
            {
                self.fallback(map, g, u, input, origin, stack)?;
            }
        }
        stack.pop();
        Ok(())
    }
    /// group.unmapped, as FHIRsmith applies it (translateUsingUnmapped): forwards only, apart
    /// from `provided`, whose inverse is the code itself.
    fn fallback(
        &mut self,
        map: &'a Value,
        g: &'a Value,
        u: &Value,
        input: &Value,
        origin: Option<&str>,
        stack: &mut Vec<String>,
    ) -> Tx<()> {
        let reverse = self.req.reverse;
        let (system, _) = group_system(g, if reverse { "source" } else { "target" });
        let Some(mode) = field(u, "mode") else {
            return Ok(());
        };
        // only a relationship the group states is reported (_addUnmappedMatch): read R5
        // `relationship`, or (on R3/R4) the R5->R4 cross-version extension
        // `extension-ConceptMap.group.unmapped.relationship` (tx/xversion/xv-conceptmap.js
        // `unmappedToR5`); R3/R4 ConceptMap.group.unmapped has no `equivalence` element.
        let code = field(input, "code").unwrap_or("");
        let rel = if u.get("relationship").is_some() {
            Some(self.relationship(map, code, u)?)
        } else if self.view.release.is_legacy()
            && let Some(ext_rel) = unmapped_relationship_ext(u)
        {
            Some(self.relationship(map, code, &json!({ "relationship": ext_rel }))?)
        } else {
            None
        };
        let in_sys = field(input, "system").unwrap_or("");
        match mode {
            "use-source-code" | "provided"
                if mode == "use-source-code" || self.view.release.is_legacy() =>
            {
                let sys = system
                    .or(self.req.output_system)
                    .ok_or_else(|| unsupported("Unmapped translation target has no code system"))?;
                let other = coding(sys, None, code, None);
                if reverse {
                    for elem in list(g, "element") {
                        if self.matches_element(map, elem, &other)? {
                            return Ok(());
                        }
                    }
                    let target = coding(in_sys, None, code, None);
                    self.emit(map, origin, Some(target), other, rel, vec![])
                } else {
                    self.emit(
                        map,
                        origin,
                        Some(other),
                        coding(in_sys, None, code, None),
                        rel,
                        vec![],
                    )
                }
            }
            _ if reverse => Ok(()),
            "fixed" => {
                let sys = system
                    .or(self.req.output_system)
                    .ok_or_else(|| unsupported("Unmapped translation target has no code system"))?;
                for c in self.concepts(map, u, sys, true)? {
                    self.emit(
                        map,
                        origin,
                        Some(c),
                        coding(in_sys, None, code, None),
                        rel.clone(),
                        vec![],
                    )?;
                }
                Ok(())
            }
            "other-map" | "othermap" => {
                let Some(url) = other_map(u, self.view.release) else {
                    return Ok(());
                };
                let (u_url, ver) = split_canonical(url, None)?;
                let view = self.view;
                let child = view.concept_map(u_url, ver)?.ok_or_else(|| {
                    TxError::new(
                        422,
                        "not-found",
                        format!(
                            "The ConceptMap {url} named in group.unmapped.otherMap was not found"
                        ),
                    )
                })?;
                let start = origin.map(str::to_owned).or_else(|| canonical(map));
                if let Some(used) = canonical(child)
                    && !self.output.iter().any(|p| {
                        field(p, "name") == Some("used-conceptmap")
                            && field(p, "valueUri") == Some(&used)
                    })
                {
                    self.output.push(part("used-conceptmap", "valueUri", used));
                }
                self.map(child, input, start.as_deref(), Some(url), stack)
            }
            _ => Err(unsupported(format!(
                "ConceptMap {} uses an unknown group.unmapped.mode '{mode}'",
                canonical(map).unwrap_or_default()
            ))),
        }
    }
    fn is_inline_map(&self, map: &Value) -> bool {
        let u = field(map, "url");
        let v = field(map, "version");
        self.inline_maps
            .iter()
            .any(|(iu, iv)| iu.as_deref() == u && iv.as_deref() == v)
    }

    /// The relationship in this release's vocabulary, from either R4 `equivalence`, R5
    /// `relationship`, or the R4 equivalence modifier extension on an R5 target (FHIRsmith
    /// `conceptmap.js` `equivalenceOf`, `translate.js`, `xv-parameters.js` `matchPartsFor4`,
    /// updated for PR `#492` `21ff4f10`).
    fn relationship(&self, map: &Value, src_code: &str, t: &Value) -> Tx<Rel> {
        let r5 = !self.view.release.is_legacy();
        let mod_eq = equivalence_modifier(t);
        if r5 && field(t, "relationship").is_none() && self.is_inline_map(map) {
            let vurl = canonical(map)
                .or_else(|| field(map, "url").map(str::to_owned))
                .unwrap_or_else(|| "(inline)".to_owned());
            return Err(TxError::new(
                400,
                "invalid",
                format!(
                    "ConceptMap '{vurl}' target for code '{src_code}' has no relationship (R5 requires ConceptMap.group.element.target.relationship)"
                ),
            )
            .with_terminology("invalid-data", "CONCEPTMAP_TARGET_NO_RELATIONSHIP"));
        }
        let (key, other) = if r5 {
            ("relationship", "equivalence")
        } else {
            ("equivalence", "relationship")
        };
        let (rel, native) = match (
            field(t, key).or_else(|| (!r5).then_some(mod_eq).flatten()),
            field(t, other).or_else(|| r5.then_some(mod_eq).flatten()),
        ) {
            (Some(r), _) => (r, true),
            (None, Some(r)) => (r, false),
            _ => return Err(invalid(format!("ConceptMap target is missing {key}"))),
        };
        let r4_eq = |r: &str| {
            [
                "equal",
                "equivalent",
                "relatedto",
                "inexact",
                "specializes",
                "subsumes",
                "unmatched",
                "disjoint",
                "wider",
                "narrower",
            ]
            .into_iter()
            .find(|x| *x == r)
        };
        let out = match (r5, native, rel) {
            (false, true, r) => r4_eq(r),
            (true, true, r) => [
                "equivalent",
                "related-to",
                "source-is-broader-than-target",
                "source-is-narrower-than-target",
                "not-related-to",
            ]
            .into_iter()
            .find(|x| *x == r),
            (false, false, r) => match r {
                "related-to" => Some("relatedto"),
                "equivalent" => Some("equivalent"),
                "source-is-narrower-than-target" => Some("wider"),
                "source-is-broader-than-target" => Some("narrower"),
                "not-related-to" => Some("unmatched"),
                _ => None,
            },
            (true, false, r) => match r {
                "relatedto" | "inexact" => Some("related-to"),
                "equivalent" | "equal" => Some("equivalent"),
                "wider" | "subsumes" => Some("source-is-narrower-than-target"),
                "narrower" | "specializes" => Some("source-is-broader-than-target"),
                "unmatched" | "disjoint" => Some("not-related-to"),
                _ => None,
            },
        };
        let code = out.ok_or_else(|| invalid(format!("Unknown ConceptMap {key} '{rel}'")))?;
        let raw_eq = field(t, "equivalence").or(mod_eq);
        Ok(Rel {
            code: code.to_owned(),
            equivalence: raw_eq.is_some(),
            negative_equivalence: matches!(raw_eq, Some("unmatched" | "disjoint")),
        })
    }
    /// A target's products, as FHIRsmith reports them (`translate.js` `productParameter` for R5,
    /// converted by `xv-parameters.js` `productFor4` for R4): R5 emits `attribute` (`valueUri`)
    /// and `value` (`value[x]`), while R4 emits `element` (`valueUri`) and `concept`
    /// (`valueCoding`). dependsOn and R5 mapping properties are not reported.
    fn products(&self, map: &Value, t: &Value) -> Tx<Vec<Value>> {
        let legacy = self.view.release.is_legacy();
        let mut out = vec![];
        for x in list(t, "product") {
            let mut r5_parts = vec![];
            let attribute = if let Some(attr) = field(x, "attribute") {
                Some(
                    list(map, "additionalAttribute")
                        .iter()
                        .find(|a| field(a, "code") == Some(attr))
                        .and_then(|a| field(a, "uri"))
                        .unwrap_or(attr),
                )
            } else {
                field(x, "property")
            };
            if let Some(attr) = attribute.filter(|a| !a.is_empty()) {
                r5_parts.push(part("attribute", "valueUri", attr));
            }
            let typed_val = x.as_object().and_then(|obj| {
                obj.iter().find(|(k, _)| {
                    k.starts_with("value")
                        && k.chars().nth(5).is_some_and(|c| c.is_ascii_uppercase())
                        && k.as_str() != "valueSet"
                })
            });
            if let Some((kind, val)) = typed_val {
                r5_parts.push(part("value", kind, val.clone()));
            } else if let Some(val) = x
                .get("value")
                .or_else(|| x.get("code"))
                .filter(|v| !v.is_null())
            {
                if let Some(sys) = field(x, "system").filter(|s| !s.is_empty()) {
                    let mut coding = json!({"system": sys, "code": val});
                    if let Some(disp) = field(x, "display").filter(|d| !d.is_empty()) {
                        coding["display"] = disp.into();
                    }
                    r5_parts.push(part("value", "valueCoding", coding));
                } else {
                    r5_parts.push(part("value", "valueString", val.clone()));
                }
            }
            let nested = if legacy {
                let mut r4_parts = vec![];
                for pp in r5_parts {
                    match field(&pp, "name") {
                        Some("attribute") => {
                            let uri = pp
                                .get("valueUri")
                                .or_else(|| pp.get("valueCanonical"))
                                .or_else(|| pp.get("valueString"))
                                .cloned()
                                .unwrap_or(Value::Null);
                            r4_parts.push(part("element", "valueUri", uri));
                        }
                        Some("value") => {
                            if let Some(vc) = pp.get("valueCoding").filter(|v| !v.is_null()) {
                                r4_parts.push(part("concept", "valueCoding", vc.clone()));
                            } else if let Some(v) = pp
                                .get("valueCode")
                                .or_else(|| pp.get("valueString"))
                                .or_else(|| pp.get("valueBoolean"))
                                .or_else(|| pp.get("valueInteger"))
                                .filter(|v| !v.is_null())
                            {
                                let code = match v {
                                    Value::String(s) => s.clone(),
                                    other => other.to_string(),
                                };
                                r4_parts.push(part(
                                    "concept",
                                    "valueCoding",
                                    json!({"code": code}),
                                ));
                            }
                        }
                        _ => r4_parts.push(pp),
                    }
                }
                r4_parts
            } else {
                r5_parts
            };
            out.push(json!({"name":"product","part":nested}));
        }
        Ok(out)
    }
}
/// FHIRsmith's order for the candidate maps (sortConceptMaps): newest first, and a map
/// that defers to another through group.unmapped.otherMap before the map it defers to.
fn sort_maps(maps: Vec<&Value>, release: Release) -> Vec<&Value> {
    if maps.len() < 2 {
        return maps;
    }
    fn date(m: &Value) -> Option<&str> {
        field(m, "date").filter(|d| !d.is_empty())
    }
    let by_date = |a: &&Value, b: &&Value| match (date(a), date(b)) {
        (Some(x), Some(y)) => y.cmp(x),
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        _ => std::cmp::Ordering::Equal,
    };
    let find = |r: &str| {
        maps.iter().position(|m| {
            canonical(m).as_deref() == Some(r)
                || field(m, "url") == Some(r.split('|').next().unwrap())
        })
    };
    let mut depends: Vec<Vec<usize>> = vec![vec![]; maps.len()];
    let mut waiting = vec![0usize; maps.len()];
    for (i, m) in maps.iter().enumerate() {
        for g in list(m, "group") {
            if field(&g["unmapped"], "mode") == Some("other-map")
                && let Some(j) = other_map(&g["unmapped"], release).and_then(find)
                && j != i
                && !depends[i].contains(&j)
            {
                depends[i].push(j);
                waiting[j] += 1;
            }
        }
    }
    let mut ready: Vec<usize> = (0..maps.len()).filter(|i| waiting[*i] == 0).collect();
    ready.sort_by(|a, b| by_date(&maps[*a], &maps[*b]));
    let mut order = vec![];
    while !ready.is_empty() {
        let i = ready.remove(0);
        order.push(i);
        for &j in &depends[i] {
            waiting[j] -= 1;
            if waiting[j] == 0 {
                ready.push(j);
                ready.sort_by(|a, b| by_date(&maps[*a], &maps[*b]));
            }
        }
    }
    let mut rest: Vec<usize> = (0..maps.len()).filter(|i| !order.contains(i)).collect();
    rest.sort_by(|a, b| by_date(&maps[*a], &maps[*b]));
    order.extend(rest);
    order.into_iter().map(|i| maps[i]).collect()
}

/// The source system for a no-map message: FHIRsmith names the version it takes the source
/// to be (describeSourceSystem), none when its version rules conflict (findCodeSystem's
/// refusal is caught there).
fn describe_source(view: &View, c: &Value) -> String {
    let system = field(c, "system").unwrap_or("");
    if let Some(v) = field(c, "version") {
        return format!("'{system}|{v}'");
    }
    match view
        .version_rule_conflict(system, None)
        .and_then(|()| view.version(system, None))
    {
        Ok(v) if !v.is_empty() => format!("'{system}' (no version given, so '{system}|{v}')"),
        _ => format!("'{system}' (no version given)"),
    }
}

impl Worker<'_> {
    /// checkTargetConcepts: a target in an unknown code system gets a note; one its code
    /// system does not have is still reported, with an `error` parameter.
    /// The targets' check (checkTargetConcepts): errors for codes their code systems do not
    /// have, notes and normal forms on the matches; and FHIRsmith's failure on a target system
    /// written `system|version` (a group's R5 canonical target): its code system lookup
    /// (provider.js getCodeSystemProvider) refuses the version as inconsistent with none, and
    /// the translation ends there with result false and that message (doTranslate).
    fn check_targets(&mut self) -> Tx<(Vec<Value>, Option<String>)> {
        let mut errors = vec![];
        let mut notes = vec![];
        let mut normalized = vec![];
        let mut failed = None;
        for (i, m) in self.output.iter().enumerate() {
            if field(m, "name") != Some("match") || self.trusted.contains(&i) {
                continue;
            }
            let Some(c) = list(m, "part")
                .iter()
                .find(|x| field(x, "name") == Some("concept"))
                .map(|x| &x["valueCoding"])
            else {
                continue;
            };
            let (Some(system), Some(code)) = (field(c, "system"), field(c, "code")) else {
                continue;
            };
            let version = field(c, "version");
            // Match tx/provider.js `getCodeSystemProvider`: a canonical `system|version`
            // (standard R5 `ConceptMap.group.target`) resolves cleanly when `c.version` is
            // absent or agrees with the pinned version, and fails with "Version inconsistent"
            // only when an explicit conflicting `c.version` is also present.
            let (lookup_system, lookup_version) = match system.split_once('|') {
                Some((bare, pinned)) => {
                    if let Some(v) = version
                        && v != pinned
                    {
                        failed = Some(format!("Version inconsistent in {system}: {pinned} vs {v}"));
                        break;
                    }
                    (bare, Some(pinned))
                }
                None => (system, version),
            };
            let name =
                lookup_version.map_or(lookup_system.to_owned(), |v| format!("{lookup_system}|{v}"));
            match self.view.version(lookup_system, lookup_version) {
                Err(e) if e.status >= 500 => return Err(e),
                Err(_) => notes.push((i, part(
                    "note",
                    "valueString",
                    format!("The code system {name} is not known, and the code '{code}' has not been validated"),
                ))),
                Ok(v) => {
                    let decidable = self.view.can_decide_code_absence(lookup_system, Some(&v));
                    let found = match decidable
                        .then(|| self.view.fact(lookup_system, Some(&v), code))
                    {
                        Some(Err(e)) if e.status == 400 => None,
                        found => found.transpose()?.flatten(),
                    };
                    if let Some(f) = &found
                        && let Some(normal) = f.code().filter(|n| *n != code)
                    {
                        // A valid target not in its code system's normal form: the same
                        // concept as the code system has it.
                        let mut coding = json!({"system":lookup_system});
                        if let Some(version) = lookup_version {
                            coding["version"] = version.into();
                        }
                        coding["code"] = normal.into();
                        if let Some(display) = f.display() {
                            coding["display"] = display.into();
                        }
                        normalized.push((i, part("normalized-concept", "valueCoding", coding)));
                    }
                    if decidable && found.is_none() {
                        errors.push(part(
                            "error",
                            "valueString",
                            format!("The target code '{code}' is not valid in the code system {name}"),
                        ));
                    }
                }
            }
        }
        notes.extend(normalized);
        for (i, note) in notes {
            let parts = self.output[i]["part"].as_array_mut().unwrap();
            let at = parts.iter().position(|x| x["name"] == "concept").unwrap();
            parts.insert(at + 1, note);
        }
        Ok((errors, failed))
    }
}

impl Worker<'_> {
    fn push_once(&mut self, name: &str, uri: String) {
        if !self
            .output
            .iter()
            .any(|p| field(p, "name") == Some(name) && field(p, "valueUri") == Some(&uri))
        {
            self.output.push(part(name, "valueUri", uri));
        }
    }
    /// translateUsingCodeSystem: a map the code system implies is answered by the code
    /// system, which is reported as `used-system`. Its targets are its own, so they are not
    /// checked against their code systems.
    fn code_system(
        &mut self,
        map: &crate::catalog::EditionMap,
        c: &Value,
        rows: Vec<crate::edition::Translation>,
    ) -> Tx<()> {
        self.push_once("used-system", map.used_system());
        // A row with no code says why there is no translation (translateUsingCodeSystem
        // `explanations`): reported as the message when nothing else is.
        let (explanations, rows): (Vec<_>, Vec<_>) =
            rows.into_iter().partition(|t| t.code.is_empty());
        if rows.is_empty() {
            for message in explanations.into_iter().filter_map(|t| t.message) {
                self.output.push(part("message", "valueString", message));
            }
            return Ok(());
        }
        let used = map.used_url();
        self.push_once("used-conceptmap", used.clone());
        let owner = json!({"url": map.url});
        let source = coding(
            field(c, "system").unwrap_or(""),
            field(c, "version"),
            field(c, "code").unwrap_or(""),
            None,
        );
        for t in rows {
            let rel = self.relationship(
                &owner,
                field(c, "code").unwrap_or(""),
                &json!({"relationship": t.relationship}),
            )?;
            let concept = coding(
                &t.system,
                t.version.as_deref(),
                &t.code,
                t.display.as_deref(),
            );
            let before = self.output.len();
            let extra = t
                .message
                .iter()
                .map(|m| part("message", "valueString", m.as_str()))
                .collect();
            self.by_code_system = true;
            let emitted = self.emit(
                &owner,
                Some(used.as_str()),
                Some(concept),
                source.clone(),
                Some(rel),
                extra,
            );
            self.by_code_system = false;
            emitted?;
            if self.output.len() > before {
                self.trusted.insert(self.output.len() - 1);
            }
        }
        Ok(())
    }
}

/// FHIRsmith's errors from $translate are thrown Issues (handleTypeLevelTranslate).
pub(super) fn run(view: &View, p: &Value) -> Tx<Value> {
    translate(view, p).map_err(TxError::into_issue)
}

const TX_ISSUE_TYPE: &str = "http://hl7.org/fhir/tools/CodeSystem/tx-issue-type";
const MESSAGE_ID: &str = "http://hl7.org/fhir/StructureDefinition/operationoutcome-message-id";

/// `system#code`, as FHIRsmith names a coding in its translate messages.
fn code_key(c: &Value) -> String {
    format!(
        "{}#{}",
        field(c, "system").unwrap_or(""),
        field(c, "code").unwrap_or("")
    )
}

/// An issue saying why a ConceptMap - the one the client named, or a candidate - gave no
/// translation (tx/workers/translate.js mapIssue): an error with the message `id` in the
/// request's languages, its tx-issue-type and the message id.
fn map_issue(langs: Option<&str>, id: &str, code: &str, tx: &str, args: &[&str]) -> Value {
    let text = super::messages::translate(langs, id, args).unwrap_or_else(|| id.to_owned());
    json!({
        "severity": "error",
        "code": code,
        "details": {"text": text, "coding": [{"system": TX_ISSUE_TYPE, "code": tx}]},
        "extension": [{"url": MESSAGE_ID, "valueString": id}]
    })
}

/// The `issues` parameter, when there are any (translate.js addMapIssues).
fn push_issues(out: &mut Vec<Value>, issues: Vec<Value>) {
    if !issues.is_empty() {
        out.push(json!({
            "name": "issues",
            "resource": {"resourceType": "OperationOutcome", "issue": issues}
        }));
    }
}

/// No map covers the code (translate.js noMapsResponse): the message, result false, and the
/// issues saying why each map that could have translated it did not.
fn no_maps(message: String, issues: Vec<Value>) -> Value {
    let mut out = vec![
        part("message", "valueString", message),
        part("result", "valueBoolean", false),
    ];
    push_issues(&mut out, issues);
    parameters(out)
}

/// One answer from the answers for each coding of a CodeableConcept (translate.js
/// combineAnswers): the other parameters (matches, used-codesystem, error...) of all of them
/// in the order of the codings, each kept once; with a translation the messages of the codings
/// that were translated, without one every coding's message and every coding's issues (each
/// issue once, by its text); the messages joined with `; `; result true if any coding was
/// translated.
fn combine_answers(mut answers: Vec<Value>) -> Value {
    if answers.len() == 1 {
        return answers.pop().unwrap();
    }
    let result_of = |a: &Value| arg(a, "result") == Some(&Value::Bool(true));
    let translated = answers.iter().any(result_of);
    let mut parameter: Vec<Value> = vec![];
    let mut seen = HashSet::new();
    let mut messages: Vec<String> = vec![];
    let mut issues: Vec<Value> = vec![];
    for a in &answers {
        let counts = !translated || result_of(a);
        for p in list(a, "parameter") {
            match field(p, "name") {
                Some("result") => {}
                Some("message") => {
                    if let Some(m) = field(p, "valueString").filter(|m| !m.is_empty())
                        && counts
                        && !messages.iter().any(|x| x == m)
                    {
                        messages.push(m.to_owned());
                    }
                }
                Some("issues") => {
                    if translated {
                        continue;
                    }
                    for i in list(&p["resource"], "issue") {
                        let text = &i["details"]["text"];
                        if !issues.iter().any(|x| &x["details"]["text"] == text) {
                            issues.push(i.clone());
                        }
                    }
                }
                _ => {
                    if seen.insert(p.to_string()) {
                        parameter.push(p.clone());
                    }
                }
            }
        }
    }
    if !messages.is_empty() {
        parameter.push(part("message", "valueString", messages.join("; ")));
    }
    push_issues(&mut parameter, issues);
    parameter.push(part("result", "valueBoolean", translated));
    parameters(parameter)
}

fn translate(view: &View, p: &Value) -> Tx<Value> {
    let req = Request::read(view.release, p)?;
    let url = string(p, "url");
    let version = string(p, "conceptMapVersion");
    // the map an instance-level request is about (http bind_instance); FHIRsmith reads no
    // `conceptMap` parameter
    let inline = arg(p, INSTANCE);
    // a url|version beside conceptMapVersion: the url's own version, nothing else (see
    // View::concept_map_pinned)
    let pinned = version.filter(|_| url.is_some_and(|u| u.contains('|')));
    let explicit = url
        .map(|u| split_canonical(u, version.filter(|_| pinned.is_none())))
        .transpose()?;
    let map = if inline.is_some() {
        inline
    } else if let (Some(asked), Some((u, Some(v)))) = (pinned, explicit) {
        view.concept_map_pinned(u, v, asked)?
    } else if let Some((u, v)) = explicit {
        match view.concept_map(u, v)? {
            None if v.is_some() => view.concept_map_any_version(u),
            found => found,
        }
    } else {
        None
    };
    let mut inline_maps: Vec<(Option<String>, Option<String>)> = list(p, "parameter")
        .iter()
        .filter(|entry| field(entry, "name") == Some("tx-resource"))
        .filter_map(|entry| entry.get("resource"))
        .map(|r| view.supplied_resource(r))
        .filter(|r| r["resourceType"] == "ConceptMap")
        .map(|r| {
            (
                field(r, "url").map(str::to_owned),
                field(r, "version").map(str::to_owned),
            )
        })
        .collect();
    // Request-level `tx-resource` ConceptMaps are moved into `view`'s extra layers before
    // `translate()` runs (http/params.rs `remove_transport_params`), so collect them here too.
    for r in view.extra_concept_maps() {
        inline_maps.push((
            field(&r.resource, "url").map(str::to_owned),
            field(&r.resource, "version").map(str::to_owned),
        ));
    }
    if let Some(m) = inline {
        inline_maps.push((
            field(m, "url").map(str::to_owned),
            field(m, "version").map(str::to_owned),
        ));
    }
    if req.inputs.is_empty() {
        return Ok(parameters(vec![]));
    }
    let langs = string(p, "__Accept-Language");
    view.check()?;
    // A map the client named that is not known (installed, a code system's implicit map by
    // url, or an edition's): there is no translation, and the issue says why - an answer, not
    // a 404, given before anything else about the request is looked at (tx/workers/translate.js
    // handleTypeLevelTranslate, TRANSLATE_CONCEPTMAP_UNKNOWN; tx-ecosystem translate-map-unknown).
    // An implicit map is known whatever coding is asked about: it is looked up in reverse with
    // none, so no rows are read.
    if map.is_none()
        && let Some((u, v)) = explicit
        && view
            .implicit_translate(u, v, true, &Value::Null, None)?
            .is_none()
        && view.edition_map_by_url(u, v).is_none()
    {
        let raw_url = url.unwrap_or(u);
        let name = match version {
            Some(ver) => format!("{raw_url}|{ver}"),
            None => raw_url.to_owned(),
        };
        let codes = req
            .inputs
            .iter()
            .map(code_key)
            .collect::<Vec<_>>()
            .join(", ");
        let issue = map_issue(
            langs,
            "TRANSLATE_CONCEPTMAP_UNKNOWN",
            "not-found",
            "not-found",
            &[&name, &codes],
        );
        let text = field(&issue["details"], "text")
            .unwrap_or_default()
            .to_owned();
        return Ok(no_maps(text, vec![issue]));
    }
    // every coding of a CodeableConcept is translated, and the answers combined
    // (translate.js translateOne, combineAnswers)
    let mut answers = vec![];
    for c in &req.inputs {
        let w = Worker {
            view,
            req: Request {
                inputs: vec![c.clone()],
                ..req.clone()
            },
            inline_maps: inline_maps.clone(),
            scopes: HashMap::new(),
            output: vec![],
            trusted: HashSet::new(),
            negative_matches: HashSet::new(),
            added: false,
            normal_forms: HashMap::new(),
            by_code_system: false,
            langs,
        };
        answers.push(translate_one(w, p, map, explicit, c)?);
    }
    Ok(combine_answers(answers))
}

/// The answer for one coding (translate.js translateOne): the sourceScope parameter, then the
/// maps - the one named, or the candidates - and the translation.
fn translate_one<'a>(
    mut w: Worker<'a>,
    p: &Value,
    map: Option<&'a Value>,
    explicit: Option<(&str, Option<&str>)>,
    c: &Value,
) -> Tx<Value> {
    let view = w.view;
    let r5 = !view.release.is_legacy();
    // the sourceScope parameter: a precondition on the whole operation (codeInScope)
    if let Some(scope) = w.req.input_scope
        && !w.in_scope(
            map.unwrap_or(&Value::Null),
            Some(scope),
            c,
            if w.req.reverse {
                "targetScope parameter"
            } else {
                "sourceScope parameter"
            },
        )?
    {
        return Ok(no_maps(
            format!(
                "'{}' is not in the value set '{scope}', so no ConceptMap can translate it",
                code_key(c)
            ),
            vec![],
        ));
    }
    let check_r5_reverse = || -> Tx<()> {
        if r5 && arg(p, "reverse").is_some() {
            return Err(TxError::new(
                400,
                "not-supported",
                "The 'reverse' parameter is not defined in R5: name the target concept with targetCode, targetCoding or targetCodeableConcept instead",
            )
            .with_terminology("not-supported", ""));
        }
        Ok(())
    };
    if map.is_none()
        && let Some((u, v)) = explicit
    {
        // `implicit_translate` short-circuits with an empty edition version when the coding
        // or target system differs from the edition's system, before checking whether the
        // `?fhir_cm=<id>` refset actually exists as an association map. Verify the map exists
        // in that case (in reverse mode so no rows are queried) so unknown `?fhir_cm=` URLs
        // such as `http://snomed.info/sct?fhir_cm=447562003` fall through to edition maps.
        let implicit_result =
            match view.implicit_translate(u, v, w.req.reverse, c, w.req.output_system)? {
                Some((answered, rows)) if answered.is_empty() => {
                    if view
                        .implicit_translate(u, v, true, &Value::Null, None)?
                        .is_some()
                    {
                        Some((answered, rows))
                    } else {
                        None
                    }
                }
                other => other,
            };
        let Some((answered, rows)) = implicit_result else {
            // (a map that is not known was answered in `translate`)
            let m = view.edition_map_by_url(u, v).ok_or_else(|| {
                missing(format!("ConceptMap not found: {u}")).with_terminology("not-found", "")
            })?;
            check_r5_reverse()?;
            let rows = view.edition_map_translations(
                &m,
                field(c, "system").unwrap_or(""),
                field(c, "code").unwrap_or(""),
                w.req.reverse,
            )?;
            w.code_system(&m, c, rows)?;
            return w.finish(c, &[], vec![]);
        };
        check_r5_reverse()?;
        // a code the edition does not have is outside the implicit map's source scope
        // (`<system>?fhir_vs`, the association map's sourceScopeUri: implicit-resources.js
        // buildAssociationMap), which the issue says (filterMapsByScope,
        // TRANSLATE_CONCEPTMAP_SOURCE_SCOPE), naming the map as `<system>?fhir_cm=<relation>`
        // in the version of the edition (its vurl)
        if rows.is_empty()
            && !w.req.reverse
            && view
                .fact(
                    field(c, "system").unwrap_or(""),
                    field(c, "version"),
                    field(c, "code").unwrap_or(""),
                )
                .is_ok_and(|found| found.is_none())
        {
            let mut issues = vec![];
            if !answered.is_empty()
                && let (Some(system), Some((_, relation))) =
                    (field(c, "system"), u.split_once("?fhir_cm="))
            {
                issues.push(map_issue(
                    w.langs,
                    "TRANSLATE_CONCEPTMAP_SOURCE_SCOPE",
                    "business-rule",
                    "not-in-vs",
                    &[
                        &format!("{system}?fhir_cm={relation}|{answered}"),
                        &code_key(c),
                        &format!("{system}?fhir_vs"),
                    ],
                ));
            }
            return Ok(no_maps(
                format!(
                    "No ConceptMap that translates from {} to '{}' has '{}' in scope",
                    describe_source(view, c),
                    w.req
                        .output_system
                        .or(w.req.output_scope)
                        .unwrap_or("(unspecified)"),
                    code_key(c)
                ),
                issues,
            ));
        }
        let mut implicit = json!({"url":u});
        if let Some(v) = v {
            implicit["version"] = v.into();
        }
        // translateUsingCodeSystem: the edition answers, reported as `used-system`
        if !answered.is_empty() {
            w.push_once("used-system", format!("{}|{answered}", crate::edition::SCT));
        }
        if let Some(origin) = rows.first().and_then(|row| field(row, "originMap")) {
            w.push_once("used-conceptmap", origin.to_owned());
        }
        for row in rows {
            if let Some(origin) = field(&row, "originMap") {
                implicit["url"] = origin.into();
                implicit.as_object_mut().unwrap().remove("version");
            }
            let code = field(&row, if r5 { "relationship" } else { "equivalence" })
                .ok_or_else(|| invalid("Missing native map relationship"))?;
            // Association maps emit `equivalence` directly on R3/R4 before `originMap`/`source`
            // (tx/workers/translate.js `translateUsingCodeSystem` after PR #489 `f072bd4b`).
            let rel = Rel {
                code: code.to_owned(),
                equivalence: !r5,
                negative_equivalence: false,
            };
            let found = row.get("concept").cloned().unwrap_or(Value::Null);
            let asked = coding(
                field(c, "system").unwrap_or(""),
                field(c, "version"),
                field(c, "code").unwrap_or(""),
                None,
            );
            let (concept, source) = if w.req.reverse {
                (asked, found)
            } else {
                (found, asked)
            };
            w.emit(&implicit, None, Some(concept), source, Some(rel), vec![])?;
            w.trusted.insert(w.output.len().saturating_sub(1));
        }
        return w.finish(c, &[], vec![]);
    }
    check_r5_reverse()?;
    let candidates = if let Some(map) = map {
        vec![map]
    } else {
        candidates(view, &w.req, c)?
    };
    // Every map, named or found, applies only if the code is in the scope it declares on the
    // side of the code (filterMapsByScope), judged in the order the maps were found; the
    // maps it leaves out are said to be why there is no translation, forwards
    // (TRANSLATE_CONCEPTMAP_SOURCE_SCOPE). The maps that apply are then sorted (doTranslate).
    let mut scoped = false;
    let mut applicable = vec![];
    let mut scope_issues = vec![];
    for m in candidates {
        let declared = map_scope(m, !w.req.reverse);
        scoped |= declared.is_some();
        if w.in_declared_input_scope(m, c)? {
            applicable.push(m);
        } else if !w.req.reverse {
            scope_issues.push(map_issue(
                w.langs,
                "TRANSLATE_CONCEPTMAP_SOURCE_SCOPE",
                "business-rule",
                "not-in-vs",
                &[
                    &canonical(m).unwrap_or_else(|| "(inline)".to_owned()),
                    &code_key(c),
                    declared.unwrap_or_default(),
                ],
            ));
        }
    }
    let applicable = sort_maps(applicable, view.release);
    // The code system's own maps, found by the target system, are offered only when
    // they have a mapping for the code (findImplicitConceptMaps).
    let mut implicit = vec![];
    // A target scope with no target system stands for the code systems it draws on, as
    // `system|version` where it names a version and as the bare system (translate.js
    // findConceptMaps after systemsOfScope).
    let mut targets = vec![];
    if map.is_none() {
        if let Some(to) = w.req.output_system {
            targets.push(to.to_owned());
        } else if !w.req.reverse
            && let Some(scope) = w.req.output_scope
        {
            for system in systems_of_scope(view, scope)? {
                if let Some((bare, _)) = system.split_once('|') {
                    let bare = bare.to_owned();
                    targets.push(system);
                    targets.push(bare);
                } else {
                    targets.push(system);
                }
            }
        }
    }
    let mut seen_maps = HashSet::new();
    for to in &targets {
        for m in view.edition_maps(field(c, "system").unwrap_or(""), field(c, "version"), to) {
            if !seen_maps.insert(m.url.clone()) {
                continue;
            }
            let rows = view.edition_map_translations(
                &m,
                field(c, "system").unwrap_or(""),
                field(c, "code").unwrap_or(""),
                w.req.reverse,
            )?;
            // an edition translation is offered whatever it says, and only forwards
            if !rows.is_empty()
                || m.is_edition_translation() && !w.req.reverse
                || m.offered_always()
            {
                implicit.push((m, rows));
            }
        }
    }
    if applicable.is_empty() && implicit.is_empty() {
        let code = code_key(c);
        let (from, to) = if w.req.reverse {
            (
                format!(
                    "'{}'",
                    w.req
                        .output_system
                        .or(w.req.input_scope)
                        .unwrap_or("(unspecified)")
                ),
                field(c, "system"),
            )
        } else {
            (
                describe_source(view, c),
                w.req.output_system.or(w.req.output_scope),
            )
        };
        let to = to.unwrap_or("(unspecified)");
        return Ok(no_maps(
            if scoped {
                format!("No ConceptMap that translates from {from} to '{to}' has '{code}' in scope")
            } else {
                format!("No ConceptMap is available to translate from {from} to '{to}'")
            },
            scope_issues,
        ));
    }
    for &m in &applicable {
        w.map(m, c, None, None, &mut vec![])?;
    }
    for (m, rows) in implicit {
        w.code_system(&m, c, rows)?;
    }
    w.finish(c, &applicable, scope_issues)
}

/// The maps FHIRsmith finds for a coding (ConceptMap.providesTranslation, from the
/// request's resources and the server's): one whose declared scopes are the request's
/// two scopes, or one with a group from the coding's system to the target system. In
/// reverse the target system is the system the answers come from. A target scope with
/// no target system stands for the code systems it draws on (systemsOfScope).
fn candidates<'v>(view: &'v View, req: &Request<'_>, c: &Value) -> Tx<Vec<&'v Value>> {
    let system = field(c, "system");
    let (from, to, source_scope, target_scope) = if req.reverse {
        (req.output_system, system, req.output_scope, req.input_scope)
    } else {
        (system, req.output_system, req.input_scope, req.output_scope)
    };
    let mut found = vec![];
    if let (Some(source_scope), Some(target_scope)) = (source_scope, target_scope) {
        let same = |declared: Option<&str>, asked: &str| {
            declared.is_some_and(|d| {
                split_canonical(d, None).map_or(d, |x| x.0)
                    == split_canonical(asked, None).map_or(asked, |x| x.0)
            })
        };
        found.extend(
            view.applicable_concept_maps(None, None)?
                .into_iter()
                .filter(|m| {
                    same(map_scope(m, true), source_scope)
                        && same(map_scope(m, false), target_scope)
                }),
        );
    }
    if let (Some(from), Some(to)) = (from, to) {
        found.extend(view.applicable_concept_maps(Some(from), Some(to))?);
    }
    if !req.reverse
        && to.is_none()
        && let (Some(from), Some(scope)) = (from, target_scope)
    {
        for target in systems_of_scope(view, scope)? {
            found.extend(view.applicable_concept_maps(Some(from), Some(&target))?);
        }
    }
    let mut seen = HashSet::new();
    found.retain(|m| seen.insert(canonical(m).unwrap_or_else(|| format!("{:p}", *m))));
    Ok(found)
}

/// The code systems a value set's includes name (systemsOfScope), imports followed.
fn systems_of_scope(view: &View, scope: &str) -> Tx<Vec<String>> {
    let mut systems = vec![];
    let mut pending = vec![scope.to_owned()];
    let mut seen = HashSet::new();
    while let Some(url) = pending.pop() {
        if !seen.insert(url.clone()) {
            continue;
        }
        let (u, v) = split_canonical(&url, None)?;
        // as the value set is found for the membership check: an installed one, or an
        // implicit one (SNOMED CT `?fhir_vs`, LOINC), as FHIRsmith's findValueSet
        let Ok(vs) = super::compose::definition(view, u, v, &Value::Null) else {
            // an import that cannot be found does not stop the others
            if url == scope {
                return Err(TxError::new(
                    404,
                    "not-found",
                    format!(
                        "The value set '{scope}', which is the targetScope parameter, could not be found, so the scope of the translation cannot be determined"
                    ),
                ));
            }
            continue;
        };
        for include in list(&vs["compose"], "include") {
            if let Some(system) = field(include, "system") {
                let system = match field(include, "version") {
                    Some(v) => format!("{system}|{v}"),
                    None => system.to_owned(),
                };
                if !systems.contains(&system) {
                    systems.push(system);
                }
            }
            pending.extend(
                list(include, "valueSet")
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    Ok(systems)
}

/// A note holdToTargetScope adds to a match: after originMap and the notes it already added
/// there, ahead of what the R4 form adds after originMap (xv-parameters matchPartsFor4).
fn scope_note(m: &mut Value, text: String) {
    if let Some(parts) = m["part"].as_array_mut() {
        let mut at = parts
            .iter()
            .rposition(|p| field(p, "name") == Some("originMap"))
            .map_or(parts.len(), |i| i + 1);
        while at < parts.len() && field(&parts[at], "name") == Some("note") {
            at += 1;
        }
        parts.insert(at, part("note", "valueString", text));
    }
}

impl Worker<'_> {
    /// The answer, as doTranslate assembles it: the matches, an `error` for each target its
    /// code system does not have (checkTargetConcepts), the targets outside the target
    /// scope left out with a message (holdToTargetScope, forwards only), then the result:
    /// true when some match says there is a translation (isPositiveMatch).
    ///
    /// When nothing is translated (forwards), an `issues` parameter ahead of the result says
    /// why for each map: `scope_issues`, the maps whose source scope the code is not in, then
    /// each of `maps` (whyNoTranslation).
    fn finish(mut self, c: &Value, maps: &[&Value], scope_issues: Vec<Value>) -> Tx<Value> {
        let (errors, failed) = self.check_targets()?;
        if let Some(message) = failed {
            let mut result = self.output;
            result.push(part("result", "valueBoolean", false));
            result.push(part("message", "valueString", message));
            return Ok(parameters(result));
        }
        self.output.extend(errors);
        // the maps that gave a translation, before the target scope is applied (doTranslate)
        let translated_by: HashSet<String> = self
            .output
            .iter()
            .enumerate()
            .filter(|(idx, m)| is_positive(m, self.negative_matches.contains(idx)))
            .filter_map(|(_, m)| origin_map(m))
            .collect();
        // what the target scope left out, with the map it came from (holdToTargetScope)
        let mut left: Vec<(Option<String>, String)> = vec![];
        if let Some(scope) = self.req.output_scope.filter(|_| !self.req.reverse) {
            let mut dropped: Vec<String> = vec![];
            let mut kept: Vec<(Value, bool)> = vec![];
            for (idx, m) in std::mem::take(&mut self.output)
                .into_iter()
                .enumerate()
                .rev()
            {
                let is_neg = self.negative_matches.contains(&idx);
                let concept = (field(&m, "name") == Some("match"))
                    .then(|| {
                        list(&m, "part")
                            .iter()
                            .find(|x| field(x, "name") == Some("concept"))
                    })
                    .flatten()
                    .map(|x| x["valueCoding"].clone());
                let Some(c) =
                    concept.filter(|c| field(c, "system").is_some() && field(c, "code").is_some())
                else {
                    kept.push((m, is_neg));
                    continue;
                };
                let key = format!(
                    "{}#{}",
                    field(&c, "system").unwrap_or(""),
                    field(&c, "code").unwrap_or("")
                );
                let mut m = m;
                let mut c = c;
                // holdToTargetScope: a target naming a version the server does not have is
                // checked as a code of the edition (the version without its `/version/` date)
                // when the server has that, with a note; otherwise it is kept, unchecked
                if let Some(v) = field(&c, "version")
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                {
                    let system = field(&c, "system").unwrap_or("").to_owned();
                    if self.view.version(&system, Some(&v)).is_err() {
                        let edition = v
                            .find("/version/")
                            .map(|i| v[..i].to_owned())
                            .filter(|e| !e.is_empty());
                        // the edition is checked as the release of it the server has, as the
                        // value set checker resolves a coding's version
                        let held = edition
                            .as_ref()
                            .and_then(|e| self.view.version(&system, Some(e)).ok());
                        match (edition, held) {
                            (Some(edition), Some(held)) => {
                                scope_note(
                                    &mut m,
                                    format!(
                                        "Checked against the target scope '{scope}' as a code of '{edition}': '{v}' is not available on this server"
                                    ),
                                );
                                c = json!({"system": system, "version": held, "code": field(&c, "code").unwrap_or("")});
                            }
                            _ => {
                                scope_note(
                                    &mut m,
                                    format!(
                                        "'{key}' could not be checked against the target scope '{scope}': '{v}' is not available on this server"
                                    ),
                                );
                                kept.push((m, is_neg));
                                continue;
                            }
                        }
                    }
                }
                match self.in_scope(&Value::Null, Some(scope), &c, "targetScope parameter") {
                    Ok(true) => kept.push((m, is_neg)),
                    Ok(false) => {
                        left.insert(0, (origin_map(&m), key.clone()));
                        if !dropped.contains(&key) {
                            dropped.insert(0, key);
                        }
                    }
                    // holdToTargetScope: a target that cannot be checked against the scope
                    // (the scope is not a value set the server has, say) is kept, with a note
                    // ahead of what the R4 form adds after originMap (xv-parameters matchPartsFor4)
                    Err(e) => {
                        scope_note(
                            &mut m,
                            format!(
                                "'{key}' could not be checked against the target scope '{scope}' ({})",
                                e.message
                            ),
                        );
                        kept.push((m, is_neg));
                    }
                }
            }
            kept.reverse();
            self.negative_matches.clear();
            self.output = kept
                .into_iter()
                .enumerate()
                .map(|(new_idx, (m, is_neg))| {
                    if is_neg {
                        self.negative_matches.insert(new_idx);
                    }
                    m
                })
                .collect();
            if !dropped.is_empty() {
                let n = dropped.len();
                self.output.push(part(
                    "message",
                    "valueString",
                    format!(
                        "{} left out because {} not in the target scope '{scope}': {}",
                        if n == 1 {
                            "A translation was".to_owned()
                        } else {
                            format!("{n} translations were")
                        },
                        if n == 1 { "it is" } else { "they are" },
                        dropped.join(", ")
                    ),
                ));
            }
        }
        let positive = self
            .output
            .iter()
            .enumerate()
            .any(|(idx, m)| is_positive(m, self.negative_matches.contains(&idx)));
        let translated = self.added && positive;
        let issues = if translated || self.req.reverse {
            vec![]
        } else {
            let mut issues = scope_issues;
            issues.extend(self.why_no_translation(maps, c, &translated_by, &left));
            issues
        };
        let mut result = self.output;
        push_issues(&mut result, issues);
        result.push(part("result", "valueBoolean", translated));
        if !self.added && !result.iter().any(|p| field(p, "name") == Some("message")) {
            result.push(part("message", "valueString", "No translations found"));
        }
        Ok(parameters(result))
    }
}

/// Whether a match says there is a translation (isPositiveMatch): not a noMap, and not a
/// relationship of not-related-to (R4 `unmatched`/`disjoint`, `negative` where the map stated
/// that as an R4 equivalence the R5 match does not carry).
fn is_positive(m: &Value, negative: bool) -> bool {
    let parts = list(m, "part");
    let get = |name| {
        parts
            .iter()
            .find(|x| field(x, "name") == Some(name))
            .and_then(|x| x.get("valueCode").or_else(|| x.get("valueBoolean")))
    };
    field(m, "name") == Some("match")
        && !negative
        && get("noMap") != Some(&Value::Bool(true))
        && !get("equivalence").is_some_and(|e| e == "unmatched" || e == "disjoint")
        && get("relationship").is_none_or(|r| r != "not-related-to")
}

/// A match's originMap (`valueCanonical`; `valueUri` on R3).
fn origin_map(m: &Value) -> Option<String> {
    list(m, "part")
        .iter()
        .find(|x| field(x, "name") == Some("originMap"))
        .and_then(|x| field(x, "valueCanonical").or_else(|| field(x, "valueUri")))
        .map(str::to_owned)
}

impl Worker<'_> {
    /// Why each map gave no translation (tx/workers/translate.js whyNoTranslation): it has no
    /// group from the code's system to the target (TRANSLATE_CONCEPTMAP_NO_GROUP); what it
    /// translated the code to is outside the target scope (TRANSLATE_CONCEPTMAP_TARGET_SCOPE);
    /// or its groups have no mapping for the code (TRANSLATE_CONCEPTMAP_NO_MAPPING). Each map
    /// is named by url|version. The maps code systems imply are not ConceptMaps, and are not
    /// among `maps`.
    fn why_no_translation(
        &self,
        maps: &[&Value],
        c: &Value,
        translated_by: &HashSet<String>,
        left: &[(Option<String>, String)],
    ) -> Vec<Value> {
        let code = code_key(c);
        let mut issues = vec![];
        for &m in maps {
            let name = canonical(m).unwrap_or_else(|| "(inline)".to_owned());
            if !list(m, "group")
                .iter()
                .any(|g| self.group_in_scope(m, g, c))
            {
                let to = self
                    .req
                    .output_system
                    .or(self.req.output_scope)
                    .unwrap_or("(any)");
                issues.push(map_issue(
                    self.langs,
                    "TRANSLATE_CONCEPTMAP_NO_GROUP",
                    "business-rule",
                    "code-rule",
                    &[&name, field(c, "system").unwrap_or(""), to],
                ));
            } else if translated_by.contains(&name) {
                let mut concepts: Vec<&str> = vec![];
                for (_, concept) in left.iter().filter(|(o, _)| o.as_deref() == Some(&name)) {
                    if !concepts.contains(&concept.as_str()) {
                        concepts.push(concept);
                    }
                }
                issues.push(map_issue(
                    self.langs,
                    "TRANSLATE_CONCEPTMAP_TARGET_SCOPE",
                    "business-rule",
                    "not-in-vs",
                    &[
                        &name,
                        &code,
                        &concepts.join(", "),
                        self.req.output_scope.unwrap_or_default(),
                    ],
                ));
            } else {
                issues.push(map_issue(
                    self.langs,
                    "TRANSLATE_CONCEPTMAP_NO_MAPPING",
                    "business-rule",
                    "code-rule",
                    &[&name, &code],
                ));
            }
        }
        issues
    }
}

/// What one map says about a coding, read forwards to `target` (a system, optionally
/// `|version`): for check-codings in $validate-code (tx/workers/check-codings.js
/// whatMapSays). Maps that cannot be evaluated say nothing.
pub(super) struct Statement {
    pub(super) map: String,
    pub(super) no_map: bool,
    pub(super) targets: Vec<(String, bool)>,
}

/// One slot per destination group, scoped to a single check of a CodeableConcept.
/// Keep empty discoveries too. Only the maps are shared, never a code's translation.
pub(super) struct CodingTarget<'a> {
    canonical: String,
    last_source: Option<(&'a str, Option<&'a str>)>,
    maps: Vec<crate::catalog::EditionMap<'a>>,
}

impl<'a> CodingTarget<'a> {
    pub(super) fn new(canonical: String) -> Self {
        Self {
            canonical,
            last_source: None,
            maps: Vec::new(),
        }
    }
}

pub(super) fn statements<'a>(
    view: &'a View,
    source: &'a Value,
    target: &mut CodingTarget<'a>,
) -> Tx<Vec<Statement>> {
    let canonical_target = target.canonical.as_str();
    let target_url = split_canonical(canonical_target, None).map_or(canonical_target, |x| x.0);
    let maps = view.applicable_concept_maps(field(source, "system"), Some(target_url))?;
    let mut out: Vec<Statement> = vec![];
    for m in maps {
        let mut w = Worker {
            view,
            req: Request {
                inputs: vec![],
                reverse: false,
                input_scope: None,
                output_scope: None,
                output_system: Some(target_url),
            },
            inline_maps: vec![],
            scopes: HashMap::new(),
            output: vec![],
            trusted: HashSet::new(),
            negative_matches: HashSet::new(),
            added: false,
            normal_forms: HashMap::new(),
            by_code_system: false,
            langs: None,
        };
        if let Err(e) = w.map(m, source, None, None, &mut vec![]) {
            if e.code == "timeout" {
                return Err(e);
            }
            continue;
        }
        for (idx, o) in w.output.iter().enumerate() {
            if field(o, "name") != Some("match") {
                continue;
            }
            let parts = list(o, "part");
            let get = |n| parts.iter().find(|x| field(x, "name") == Some(n));
            let url = get("originMap")
                .and_then(|x| field(x, "valueCanonical"))
                .map(str::to_owned)
                .or_else(|| canonical(m))
                .unwrap_or_default();
            let at = match out.iter().position(|s| s.map == url) {
                Some(i) => i,
                None => {
                    out.push(Statement {
                        map: url,
                        no_map: false,
                        targets: vec![],
                    });
                    out.len() - 1
                }
            };
            if get("noMap").is_some() {
                out[at].no_map = true;
                continue;
            }
            if let Some(code) = get("concept").and_then(|x| field(&x["valueCoding"], "code")) {
                let rel = get("relationship")
                    .or_else(|| get("equivalence"))
                    .and_then(|x| field(x, "valueCode"));
                out[at].targets.push((
                    code.to_owned(),
                    w.negative_matches.contains(&idx)
                        || matches!(rel, Some("not-related-to" | "unmatched" | "disjoint")),
                ));
            }
        }
    }
    // The code system's own maps (whatMapSays on a map with an internal source).
    let system = field(source, "system").unwrap_or("");
    let version = field(source, "version");
    if target.last_source != Some((system, version)) || !view.can_reuse_edition_maps() {
        target.maps = view.edition_maps(system, version, canonical_target);
        target.last_source = Some((system, version));
    }
    for m in &target.maps {
        let rows =
            view.edition_map_translations(m, system, field(source, "code").unwrap_or(""), false)?;
        let targets: Vec<_> = rows
            .into_iter()
            .filter(|t| !t.code.is_empty())
            .map(|t| (t.code, false))
            .collect();
        if !targets.is_empty() {
            out.push(Statement {
                map: m.url.clone(),
                no_map: false,
                targets,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
