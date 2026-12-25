//! ICD-11 postcoordinated expressions over the records `postcoordinationAxis` and
//! `postcoordinationRoot`: parse, bind to axes,
//! normal form, display and lookup properties. A port of FHIRsmith's
//! `tx/cs/icd11-expressions.js` and the expression parts of `tx/cs/cs-icd11.js`; the
//! tx-ecosystem `icd-11` suite is the specification. Used by editions whose file says
//! meta `grammar` = `icd11` (docs/icd11-editions.md).
//!
//! ```text
//! 1A00&XN8P1                          a stem, then a value on one of its axes
//! NA00.2&XK8G&XJ9NV/PG50&XE3HC&XE266  a root with its qualifiers, then a cluster member with its own
//! d5409.qp3                           ICF spells a qualifier with a dot
//! 1363559646/other&194483911          a residual's id carries its own slash
//! ```
//!
//! The first code is the root; `&` (and ICF's `.`) qualifies the code before it; each `/`
//! member qualifies the root. A `&` qualifier must be a value on an axis of the code it
//! qualifies; a `/` member is placed on an axis of the root if it fits one. The normal form
//! (the code) is the root, then each group of qualifiers in the axis order of the code they
//! qualify and by entity id within one axis, then the members the same way against the
//! root's axes, duplicates deleted, with the syntax kept.
use super::*;
use serde_json::json;
use std::cmp::Ordering;

/// One code of an expression.
#[derive(Clone)]
struct Concept {
    id: Id,
    /// The canonical code (entity id).
    code: String,
    /// The alias form (short code), if the concept has one.
    short: Option<String>,
    display: Option<String>,
}

struct Token {
    text: String,
    /// None for the first token, otherwise `&`, `/` or `.`.
    sep: Option<char>,
    concept: Concept,
    /// The `seq` of the axis it is bound to, on the code it qualifies (or the root).
    axis: Option<i64>,
}

#[derive(Clone)]
struct Axis {
    seq: i64,
    uri: String,
    code: String,
    required: bool,
    allow_multiple: Option<String>,
    value_set: Option<String>,
}

/// One code of an expression with its axes: the root, or a `/` member.
struct Stem {
    head: usize,
    written: String,
    /// In binding preference: required axes first, then definition order.
    axes: Vec<Axis>,
    /// Permitted root concept IDs per axis `seq`, loaded once per stem.
    axis_roots: HashMap<i64, Vec<Id>>,
    bindings: Vec<(i64, usize)>,
    used: HashMap<i64, usize>,
}

struct Group {
    head: usize,
    tail: Vec<usize>,
}

pub(super) struct Expression {
    tokens: Vec<Token>,
    /// The members as written, for the display.
    members: Vec<Group>,
    stems: Vec<Stem>,
    /// Token indexes in normal-form order.
    normal: Vec<usize>,
    issues: Vec<Value>,
}

pub(super) enum Parsed {
    Expression(Expression),
    /// The text resolves but says something untrue: a message id and text.
    Invalid(&'static str, String),
}

const MAX_PC_LEN: usize = 4096;
const MAX_PC_TOKENS: usize = 128;

/// Split the written form at `&` and `/`. The `/` of a residual's entity id
/// (1363559646/other) is part of the id. None when the text has an empty part or a space.
fn tokenize(text: &str) -> Option<Vec<(String, Option<char>)>> {
    if text.is_empty() || text.len() > MAX_PC_LEN || text.chars().any(char::is_whitespace) {
        return None;
    }
    let b = text.as_bytes();
    let n = b.len();
    let next = |mut i: usize| {
        while i < n && b[i] != b'&' && b[i] != b'/' {
            i += 1;
        }
        i
    };
    let (mut out, mut i, mut sep) = (vec![], 0, None);
    loop {
        if out.len() >= MAX_PC_TOKENS {
            return None;
        }
        let start = i;
        i = next(i);
        if i < n && b[i] == b'/' && i > start && b[start..i].iter().all(u8::is_ascii_digit) {
            let rest = &text[i + 1..];
            if let Some(word) = ["other", "unspecified"].iter().find(|w| {
                rest.strip_prefix(**w)
                    .is_some_and(|r| r.is_empty() || r.starts_with(['&', '/', '.']))
            }) {
                i = next(i + 1 + word.len());
            }
        }
        if i == start {
            return None;
        }
        out.push((text[start..i].to_owned(), sep));
        if i >= n {
            return Some(out);
        }
        sep = Some(b[i] as char);
        i += 1;
    }
}

/// A display for an axis from WHO's name for it: hasGCSEyeScore -> Has GCS eye score.
fn axis_label(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut spaced = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let split = (c.is_ascii_uppercase()
                && (prev.is_ascii_lowercase() || prev.is_ascii_digit()))
                || (c.is_ascii_uppercase() && prev.is_ascii_uppercase() && next_lower)
                || (c.is_ascii_digit() && prev.is_ascii_alphabetic());
            if split {
                spaced.push(' ');
            }
        }
        spaced.push(c);
    }
    let text = spaced
        .split(' ')
        .map(|w| {
            if w.len() > 1 && w == w.to_uppercase() {
                w.to_owned()
            } else {
                w.to_lowercase()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

pub(crate) fn exercise_parser(input: &str) {
    let _ = tokenize(input);
    let _ = axis_label(input);
}

fn sub(code: &str, key: &str, value: Value) -> Value {
    json!({"name":"subproperty","part":[{"name":"code","valueCode":code},{"name":"value",key:value}]})
}

fn metadata(mut v: Value) -> Value {
    v["_metadata"] = true.into();
    v
}

impl Expression {
    fn by_id(&self, a: usize, b: usize) -> Ordering {
        self.tokens[a]
            .concept
            .code
            .cmp(&self.tokens[b].concept.code)
    }
    fn by_axis_then_id(&self, a: usize, b: usize) -> Ordering {
        let seq = |t: usize| self.tokens[t].axis.unwrap_or(i64::MAX);
        seq(a).cmp(&seq(b)).then_with(|| self.by_id(a, b))
    }
    /// A qualifier group in normal order: ICF dot qualifiers as written, then by axis and id.
    fn order_group(&self, tail: &[usize]) -> Vec<usize> {
        let mut amp: Vec<usize> = tail
            .iter()
            .copied()
            .filter(|t| self.tokens[*t].sep != Some('.'))
            .collect();
        amp.sort_by(|a, b| self.by_axis_then_id(*a, *b));
        tail.iter()
            .copied()
            .filter(|t| self.tokens[*t].sep == Some('.'))
            .chain(amp)
            .collect()
    }
    fn spelled(&self, form: impl Fn(&Concept) -> Option<&str>) -> Option<String> {
        let mut out = String::new();
        for &t in &self.normal {
            let token = &self.tokens[t];
            out.extend(token.sep);
            out.push_str(form(&token.concept)?);
        }
        Some(out)
    }
    /// The expression's code: the entity ids in normal order.
    pub(super) fn code(&self) -> String {
        self.spelled(|c| Some(&c.code)).unwrap()
    }
    /// The same with short codes, when every part has one.
    pub(super) fn short_code(&self) -> Option<String> {
        self.spelled(|c| c.short.as_deref())
    }
    /// What was written: members joined by " / ", each value in brackets after its stem.
    pub(super) fn display(&self) -> String {
        let title = |t: usize| {
            let token = &self.tokens[t];
            token
                .concept
                .display
                .clone()
                .unwrap_or_else(|| token.text.clone())
        };
        self.members
            .iter()
            .map(|m| {
                let mut text = title(m.head);
                for &t in &m.tail {
                    text.push_str(&format!(" [{}]", title(t)));
                }
                text
            })
            .collect::<Vec<_>>()
            .join(" / ")
    }
}

impl Edition {
    /// A post-coordination relation's catalog id (0 when the file has none).
    fn pc_relation(&self, code: &str) -> i64 {
        self.catalog().get(code).map_or(0, |p| p.id)
    }
    fn pc_concept(&self, text: &str) -> Result<Option<Concept>> {
        let Some(id) = self.id(text)? else {
            return Ok(None);
        };
        self.db
            .prepare_cached(self.sql(// the concept's alias: an identifier that resolves (by subject, ix_by_subject)
                "SELECT c.code,c.display,(SELECT min(CAST(a.value AS TEXT)) FROM ix_by_subject a JOIN identifier i ON i.property_id=a.property_id AND i.value=a.value AND i.subject_id=a.subject_id WHERE a.subject_id=c.id AND i.resolves=1) FROM concept c WHERE c.id=?"))
            .map_err(err)?
            .query_row([id], |r| {
                Ok(Concept {
                    id,
                    code: r.get(0)?,
                    display: r.get(1)?,
                    short: r.get(2)?,
                })
            })
            .optional()
            .map_err(err)
    }
    /// A token, or the tokens an ICF dot splits it into: the longest prefix that resolves is
    /// the code, the rest are dot qualifiers (1D01.0Y is one code, d5409.qp3 two).
    fn pc_resolve(&self, text: &str, sep: Option<char>) -> Result<Option<Vec<Token>>> {
        let token = |text: &str, sep, concept| Token {
            text: text.to_owned(),
            sep,
            concept,
            axis: None,
        };
        if let Some(c) = self.pc_concept(text)? {
            return Ok(Some(vec![token(text, sep, c)]));
        }
        let parts: Vec<&str> = text.split('.').collect();
        for take in (1..parts.len()).rev() {
            let head = parts[..take].join(".");
            let Some(c) = self.pc_concept(&head)? else {
                continue;
            };
            let mut out = vec![token(&head, sep, c)];
            for rest in &parts[take..] {
                let Some(value) = self.pc_concept(rest)? else {
                    return Ok(None);
                };
                out.push(token(rest, Some('.'), value));
            }
            return Ok(Some(out));
        }
        Ok(None)
    }
    /// The axes a concept declares, in definition order.
    fn pc_axes(&self, id: Id) -> Result<Vec<Axis>> {
        let mut stmt = self
            .db
            .prepare_cached(self.sql(// relation postcoordinationAxis: fields axis, axisCode, required, allowMultiple, valueSet
                "SELECT seq,json_extract(fields,'$[0]'),json_extract(fields,'$[1]'),json_extract(fields,'$[2]'),json_extract(fields,'$[3]'),json_extract(fields,'$[4]') FROM record WHERE relation_id=?2 AND subject_id=?1 AND active=1 ORDER BY seq"))
            .map_err(err)?;
        let rows = stmt
            .query_map(params![id, self.pc_relation("postcoordinationAxis")], |r| {
                Ok(Axis {
                    seq: r.get(0)?,
                    uri: r.get(1)?,
                    code: r.get(2)?,
                    required: r.get(3)?,
                    allow_multiple: r.get(4)?,
                    value_set: r.get(5)?,
                })
            })
            .map_err(err)?;
        rows.collect::<rusqlite::Result<_>>().map_err(err)
    }
    /// All permitted root concept IDs for every axis of `stem`, loaded in one query.
    fn pc_axis_roots(&self, stem: Id) -> Result<HashMap<i64, Vec<Id>>> {
        let mut out: HashMap<i64, Vec<Id>> = HashMap::new();
        let mut stmt = self
            .db
            .prepare_cached(self.sql(// relation postcoordinationRoot: target root, field axisSeq (roots that are
                // concepts of the file)
                "SELECT json_extract(fields,'$[0]'),target_id FROM record WHERE relation_id=?2 AND subject_id=?1 AND active=1 AND target_id IS NOT NULL ORDER BY seq"))
            .map_err(err)?;
        let mut rows = stmt
            .query(params![stem, self.pc_relation("postcoordinationRoot")])
            .map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let axis: i64 = r.get(0).map_err(err)?;
            let root: Id = r.get(1).map_err(err)?;
            out.entry(axis).or_default().push(root);
        }
        Ok(out)
    }
    /// Is `value` a root of the axis, or below one?
    fn pc_permitted(&self, stem: &Stem, axis: i64, value: Id) -> Result<bool> {
        let Some(roots) = stem.axis_roots.get(&axis) else {
            return Ok(false);
        };
        for &root in roots {
            if root == value || self.descendant_contains(root, value)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    fn pc_stem(&self, expr: &Expression, group: &Group) -> Result<Stem> {
        self.check_control()?;
        let token = &expr.tokens[group.head];
        let mut axes = self.pc_axes(token.concept.id)?;
        axes.sort_by_key(|a| (!a.required, a.seq));
        let axis_roots = if axes.is_empty() {
            HashMap::new()
        } else {
            self.pc_axis_roots(token.concept.id)?
        };
        let mut written = token.text.clone();
        for &t in &group.tail {
            written.extend(expr.tokens[t].sep);
            written.push_str(&expr.tokens[t].text);
        }
        Ok(Stem {
            head: group.head,
            written,
            axes,
            axis_roots,
            bindings: vec![],
            used: HashMap::new(),
        })
    }
    /// Put a value on an axis of the stem: an unused axis first, else the first it fits.
    fn pc_bind(&self, expr: &mut Expression, stem: &mut Stem, token: usize) -> Result<bool> {
        let value = expr.tokens[token].concept.id;
        let mut fallback = None;
        for axis in &stem.axes {
            if !self.pc_permitted(stem, axis.seq, value)? {
                continue;
            }
            if !stem.used.contains_key(&axis.seq) {
                fallback = Some(axis.seq);
                break;
            }
            fallback = fallback.or(Some(axis.seq));
        }
        let Some(seq) = fallback else {
            return Ok(false);
        };
        *stem.used.entry(seq).or_default() += 1;
        stem.bindings.push((seq, token));
        expr.tokens[token].axis = Some(seq);
        Ok(true)
    }
    /// A code's `&`/`.` qualifiers, in id order; each must go on one of its axes.
    fn pc_bind_qualifiers(
        &self,
        expr: &mut Expression,
        stem: &mut Stem,
        tail: &[usize],
    ) -> Result<Option<Parsed>> {
        let mut sorted = tail.to_vec();
        sorted.sort_by(|a, b| expr.by_id(*a, *b));
        for t in sorted {
            if !self.pc_bind(expr, stem, t)? {
                let value = &expr.tokens[t].text;
                let head = &expr.tokens[stem.head].text;
                let names = stem
                    .axes
                    .iter()
                    .map(|a| a.code.as_str())
                    .collect::<Vec<_>>();
                return Ok(Some(if names.is_empty() {
                    Parsed::Invalid(
                        "ICD11_PC_NO_AXES",
                        format!(
                            "'{value}' cannot be postcoordinated onto '{head}': that concept declares no postcoordination axes"
                        ),
                    )
                } else {
                    Parsed::Invalid(
                        "ICD11_PC_VALUE_NOT_ON_AXIS",
                        format!(
                            "'{value}' is not a permitted value on any postcoordination axis of '{head}'. That stem declares: {}",
                            names.join(", ")
                        ),
                    )
                }));
            }
        }
        Ok(None)
    }

    /// Parse, bind and normalise. None when the text is not an expression of known codes.
    pub(super) fn postcoordinated(&self, text: &str) -> Result<Option<Parsed>> {
        if !text.contains(['&', '/', '.']) {
            return Ok(None);
        }
        let Some(raw) = tokenize(text) else {
            return Ok(None);
        };
        let mut tokens = vec![];
        for (part, sep) in raw {
            self.check_control()?;
            let Some(resolved) = self.pc_resolve(&part, sep)? else {
                return Ok(None);
            };
            tokens.extend(resolved);
            if tokens.len() > MAX_PC_TOKENS {
                return Ok(None);
            }
        }
        if tokens.len() < 2 {
            return Ok(None);
        }
        let mut members: Vec<Group> = vec![];
        for (i, t) in tokens.iter().enumerate() {
            match members.last_mut() {
                Some(m) if t.sep != Some('/') => m.tail.push(i),
                _ => members.push(Group {
                    head: i,
                    tail: vec![],
                }),
            }
        }
        let mut expr = Expression {
            tokens,
            members,
            stems: vec![],
            normal: vec![],
            issues: vec![],
        };
        // duplicates go before anything is bound: the same code with the same separator in
        // one group, or a member with the same qualifiers
        let key = |e: &Expression, t: usize| (e.tokens[t].sep, e.tokens[t].concept.id);
        let groups: Vec<Group> = expr
            .members
            .iter()
            .map(|m| {
                let mut seen = HashSet::new();
                Group {
                    head: m.head,
                    tail: m
                        .tail
                        .iter()
                        .copied()
                        .filter(|t| seen.insert(key(&expr, *t)))
                        .collect(),
                }
            })
            .collect();
        let mut groups = groups.into_iter();
        let root = groups.next().unwrap();
        let mut seen = HashSet::new();
        let others: Vec<Group> = groups
            .filter(|g| {
                let mut tail: Vec<_> = g.tail.iter().map(|t| key(&expr, *t)).collect();
                tail.sort();
                seen.insert((expr.tokens[g.head].concept.id, tail))
            })
            .collect();

        // the root's qualifiers, then the members, go on the root's axes, all in id order;
        // each member's own qualifiers go on its axes
        let mut root_stem = self.pc_stem(&expr, &root)?;
        if let Some(invalid) = self.pc_bind_qualifiers(&mut expr, &mut root_stem, &root.tail)? {
            return Ok(Some(invalid));
        }
        let mut heads: Vec<usize> = others.iter().map(|g| g.head).collect();
        heads.sort_by(|a, b| expr.by_id(*a, *b));
        for head in heads {
            self.pc_bind(&mut expr, &mut root_stem, head)?;
        }
        let mut stems = vec![root_stem];
        for g in &others {
            let mut stem = self.pc_stem(&expr, g)?;
            if let Some(invalid) = self.pc_bind_qualifiers(&mut expr, &mut stem, &g.tail)? {
                return Ok(Some(invalid));
            }
            stems.push(stem);
        }
        let mut issues = vec![];
        for stem in &stems {
            for axis in &stem.axes {
                if stem.used.get(&axis.seq).copied().unwrap_or(0) > 1
                    && axis.allow_multiple.as_deref() == Some("NotAllowed")
                {
                    let values = stem
                        .bindings
                        .iter()
                        .filter(|(seq, _)| *seq == axis.seq)
                        .map(|(_, t)| expr.tokens[*t].text.as_str())
                        .collect::<Vec<_>>();
                    issues.push(axis_issue(
                        "ICD11_PC_AXIS_NOT_MULTIPLE",
                        format!(
                            "'{}' takes one value on its {} axis, but has several: {}",
                            expr.tokens[stem.head].text,
                            axis.code,
                            values.join(", ")
                        ),
                    ));
                }
            }
            issues.extend(required_axis_issues(&stem.axes, &stem.used, &stem.written));
        }
        let mut seen = HashSet::new();
        issues.retain(|i| seen.insert(i.to_string()));

        // the normal form
        let member_key = |e: &Expression, g: &Group| {
            let mut k = e.tokens[g.head].concept.code.clone();
            for t in e.order_group(&g.tail) {
                k.extend(e.tokens[t].sep);
                k.push_str(&e.tokens[t].concept.code);
            }
            k
        };
        let mut ordered: Vec<&Group> = others.iter().collect();
        ordered.sort_by(|a, b| {
            expr.by_axis_then_id(a.head, b.head)
                .then_with(|| member_key(&expr, a).cmp(&member_key(&expr, b)))
        });
        let mut normal = vec![root.head];
        normal.extend(expr.order_group(&root.tail));
        for g in ordered {
            normal.push(g.head);
            normal.extend(expr.order_group(&g.tail));
        }
        expr.normal = normal;
        expr.stems = stems;
        expr.issues = issues;
        Ok(Some(Parsed::Expression(expr)))
    }

    fn pc_coding(&self, c: &Concept) -> Value {
        let mut coding = json!({"system":self.system,"code":c.code});
        if let Some(d) = &c.display {
            coding["display"] = d.as_str().into();
        }
        coding
    }
    /// The start of a postcoordination entry: the axis, and its rules (marked as the
    /// metadata `post-coordination-metadata` asks for).
    fn pc_axis_entry(axis: &Axis) -> Vec<Value> {
        let system = axis
            .uri
            .strip_suffix(&axis.code)
            .and_then(|s| s.strip_suffix('/'))
            .unwrap_or(&axis.uri);
        let mut parts = vec![
            sub(
                "axis",
                "valueCoding",
                json!({"system":system,"code":axis.code,"display":axis_label(&axis.code)}),
            ),
            metadata(sub("required", "valueBoolean", axis.required.into())),
        ];
        if let Some(allow) = &axis.allow_multiple {
            parts.push(metadata(sub(
                "allowMultipleValues",
                "valueCoding",
                json!({"system":format!("{system}/allowMultipleValues"),"code":allow}),
            )));
        }
        if let Some(vs) = &axis.value_set {
            parts.push(metadata(sub("valueSet", "valueString", vs.as_str().into())));
        }
        parts
    }
    /// The postcoordination entries of one code of an expression, each a list of parts and
    /// whether it carries a value.
    fn pc_entries(&self, expr: &Expression, stem: &Stem, root: bool) -> Vec<(Vec<Value>, bool)> {
        let pos = |t: usize| expr.normal.iter().position(|n| *n == t);
        let mut axes = stem.axes.clone();
        axes.sort_by_key(|a| a.seq);
        let mut out = vec![];
        for axis in &axes {
            let mut values: Vec<usize> = stem
                .bindings
                .iter()
                .filter(|(seq, _)| *seq == axis.seq)
                .map(|(_, t)| *t)
                .collect();
            values.sort_by_key(|t| pos(*t));
            let mut parts = Self::pc_axis_entry(axis);
            for &t in &values {
                parts.push(self.pc_value(expr, t));
            }
            out.push((parts, !values.is_empty()));
        }
        if root {
            // `/` members on no axis of the root still qualify it
            let loose: Vec<Value> = expr
                .normal
                .iter()
                .filter(|t| expr.tokens[**t].sep == Some('/') && expr.tokens[**t].axis.is_none())
                .map(|t| self.pc_value(expr, *t))
                .collect();
            if !loose.is_empty() {
                out.push((loose, true));
            }
        }
        out
    }
    /// One `value` subproperty; a `/` member carries its own entries inside it.
    fn pc_value(&self, expr: &Expression, t: usize) -> Value {
        let mut part = vec![
            json!({"name":"code","valueCode":"value"}),
            json!({"name":"value","valueCoding":self.pc_coding(&expr.tokens[t].concept)}),
        ];
        if expr.tokens[t].sep == Some('/')
            && let Some(member) = expr.stems.iter().find(|s| s.head == t)
        {
            for (parts, valued) in self.pc_entries(expr, member, false) {
                let mut entry = vec![json!({"name":"code","valueCode":"postcoordination"})];
                entry.extend(parts);
                let entry = json!({"name":"subproperty","part":entry});
                part.push(if valued { entry } else { metadata(entry) });
            }
        }
        json!({"name":"subproperty","part":part})
    }

    /// The facts of a postcoordinated expression, or None when the text is not one.
    pub(super) fn postcoordination_fact(&self, input: &str) -> Result<Option<Value>> {
        let expr = match self.postcoordinated(input)? {
            None => return Ok(None),
            Some(Parsed::Invalid(id, text)) => {
                return Ok(Some(
                    json!({"code":input,"_codeError":{"id":id,"text":text}}),
                ));
            }
            Some(Parsed::Expression(expr)) => expr,
        };
        let code = expr.code();
        let display = expr.display();
        let mut properties = vec![json!({"code":"code","valueCode":code})];
        if let Some(short) = expr.short_code() {
            properties.push(json!({"code":"classificationCode","valueCode":short}));
        }
        let root = &expr.stems[0];
        properties.push(
            json!({"code":"stem","valueCoding":self.pc_coding(&expr.tokens[root.head].concept)}),
        );
        for (parts, valued) in self.pc_entries(&expr, root, true) {
            let p = json!({"code":"postcoordination","_parts":parts});
            properties.push(if valued { p } else { metadata(p) });
        }
        let written_as_ids = expr.tokens.iter().all(|t| t.text == t.concept.code);
        Ok(Some(json!({
            "code": code,
            "display": display,
            "inactive": false,
            // (an expression's one designation, preferredForLanguage: its display, in the
            // language its text is in, not the one asked for: the parts' displays are their
            // stored displays, in the display designation's language (5.2.2), so a request for
            // another language is answered in that one, with the warning that there is none)
            "designation": [{"language":self.config.display_language,"use":{
                "system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
                "code":"preferredForLanguage","display":"Preferred For Language"},"value":display}],
            "property": properties,
            "_inputNormal": input == code,
            "_reportAlias": written_as_ids,
            "_issues": expr.issues,
        })))
    }
    /// The canonical code of an expression that parses, binds and normalises.
    pub(super) fn postcoordinated_code(&self, input: &str) -> Result<Option<String>> {
        Ok(match self.postcoordinated(input)? {
            Some(Parsed::Expression(e)) => Some(e.code()),
            _ => None,
        })
    }
    /// The axes of plain concepts as postcoordination properties (all metadata), and a
    /// warning for each required axis, which a code on its own leaves empty.
    pub(super) fn postcoordination_axes(
        &self,
        facts: &mut HashMap<Id, crate::fact::Fact>,
    ) -> Result<()> {
        for (id, fact) in facts.iter_mut() {
            let axes = self.pc_axes(*id)?;
            if axes.is_empty() {
                continue;
            }
            let code = fact.code().unwrap_or("").to_owned();
            let properties = fact.properties_mut();
            for axis in &axes {
                properties.push(crate::fact::Property::from_value(&metadata(
                    json!({"code":"postcoordination","_parts":Self::pc_axis_entry(axis)}),
                )));
            }
            fact.issues = Some(required_axis_issues(&axes, &HashMap::new(), &code));
        }
        Ok(())
    }
}

fn axis_issue(id: &str, text: String) -> Value {
    json!({"severity":"warning","code":"business-rule","type":"code-rule","id":id,"text":text})
}

/// A warning for each required axis with no value: WHO's "required" means strongly
/// encouraged, so the code is valid but not complete.
fn required_axis_issues(axes: &[Axis], used: &HashMap<i64, usize>, written: &str) -> Vec<Value> {
    axes.iter()
        .filter(|a| a.required && !used.contains_key(&a.seq))
        .map(|a| {
            axis_issue(
                "ICD11_PC_REQUIRED_AXIS_EMPTY",
                format!("'{written}' has no value on its required {} axis", a.code),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenize_keeps_residual_ids_and_rejects_spaces() {
        let t = |s: &str| {
            tokenize(s).map(|v| {
                v.into_iter()
                    .map(|(t, s)| format!("{}{t}", s.map(String::from).unwrap_or_default()))
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(t("1A00&XN8P1").unwrap(), ["1A00", "&XN8P1"]);
        assert_eq!(
            t("1363559646/other&194483911").unwrap(),
            ["1363559646/other", "&194483911"]
        );
        assert_eq!(t("1363559646/1G41").unwrap(), ["1363559646", "/1G41"]);
        assert_eq!(
            t("1860600370/unspecified.992904195").unwrap(),
            ["1860600370/unspecified.992904195"]
        );
        assert_eq!(t("2B57.Y/XA1WN1").unwrap(), ["2B57.Y", "/XA1WN1"]);
        assert!(t("1A00 & XN8P1").is_none());
        assert!(t("1A00&").is_none());
        assert!(t("&1A00").is_none());
    }

    #[test]
    fn axis_labels_split_words() {
        assert_eq!(axis_label("specificAnatomy"), "Specific anatomy");
        assert_eq!(axis_label("hasGCSEyeScore"), "Has GCS eye score");
        assert_eq!(axis_label("infectiousAgent"), "Infectious agent");
        assert_eq!(axis_label("laterality"), "Laterality");
    }
}
