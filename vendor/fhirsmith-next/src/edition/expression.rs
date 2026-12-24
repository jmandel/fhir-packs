//! Structural subsumption over the edition's imported long normal forms.
mod grammar_error;
mod mrcm;
mod to_edition;
use super::*;
pub(crate) use grammar_error::fhirsmith_grammar_error;
use std::collections::BTreeSet;
pub(crate) use to_edition::{EditionTarget, snomed_edition_name, snomed_release_key};

type Group = Vec<(String, Expr)>;
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Expr {
    focus: Vec<String>,
    groups: Vec<Group>,
    explicit_groups: Vec<bool>,
}

impl Expr {
    fn concept(code: String) -> Self {
        Self {
            focus: vec![code],
            groups: vec![],
            explicit_groups: vec![],
        }
    }
    fn simple(&self) -> bool {
        self.focus.len() == 1 && self.groups.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConceptMention {
    code: String,
    term: Option<String>,
    /// UTF-16 0-based cursor position where `SnomedExpressionParser.concept()` or
    /// `attributeName()` began (before its leading `ws()`).
    start: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedAttr {
    name: ConceptMention,
    value: ParsedExpr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedExpr {
    focus: Vec<ConceptMention>,
    /// `(explicit_group, attributes)` in source order.
    groups: Vec<(bool, Vec<ParsedAttr>)>,
}

impl ParsedExpr {
    fn to_expr(&self) -> Expr {
        let mut groups = Vec::with_capacity(self.groups.len());
        let mut explicit_groups = Vec::with_capacity(self.groups.len());
        for (explicit, attrs) in &self.groups {
            explicit_groups.push(*explicit);
            groups.push(
                attrs
                    .iter()
                    .map(|a| (a.name.code.clone(), a.value.to_expr()))
                    .collect(),
            );
        }
        Expr {
            focus: self.focus.iter().map(|c| c.code.clone()).collect(),
            groups,
            explicit_groups,
        }
    }
    fn collect_terms<'a>(&'a self, out: &mut HashMap<&'a str, &'a str>) {
        for c in &self.focus {
            if let Some(term) = c.term.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                out.insert(&c.code, term);
            }
        }
        for (_, attrs) in &self.groups {
            for a in attrs {
                if let Some(term) = a
                    .name
                    .term
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                {
                    out.insert(&a.name.code, term);
                }
                a.value.collect_terms(out);
            }
        }
    }
}

/// Whether a SNOMED CT code is written as an expression: it has a character only an
/// expression has (refinement, focus list, term, group, status prefix). FHIRsmith parses any
/// code that is not a concept id as an expression (tx/cs/cs-snomed.js `locate`).
pub(crate) fn expression_syntax(code: &str) -> bool {
    code.contains([':', '+', '|', '{', '=', '<'])
}

const MAX_EXPRESSION_CONCEPTS: usize = 500;

struct Parser<'a> {
    rest: &'a str,
    utf16: usize,
    concepts: usize,
}
impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            rest: input,
            utf16: 0,
            concepts: 0,
        }
    }
    fn advance(&mut self, bytes: usize) {
        self.utf16 += self.rest[..bytes].encode_utf16().count();
        self.rest = &self.rest[bytes..];
    }
    fn ws(&mut self) {
        let n = self
            .rest
            .bytes()
            .take_while(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
            .count();
        self.advance(n);
    }
    fn gchar(&mut self, token: char) -> bool {
        if self.rest.starts_with(token) {
            self.advance(token.len_utf8());
            true
        } else {
            false
        }
    }
    fn fixed(&mut self, token: char) -> bool {
        if self.gchar(token) {
            self.ws();
            true
        } else {
            false
        }
    }
    fn concept_id(&mut self) -> Option<String> {
        self.concepts += 1;
        if self.concepts > MAX_EXPRESSION_CONCEPTS {
            return None;
        }
        let n = self.rest.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 || n > 18 {
            return None;
        }
        let code = self.rest[..n].to_owned();
        self.advance(n);
        Some(code)
    }
    fn parse_term(&mut self, trim: bool) -> Option<String> {
        self.ws();
        let pipe = self.rest.find('|')?;
        let raw = &self.rest[..pipe];
        if raw.encode_utf16().count() >= 1024 {
            return None;
        }
        let term = if trim {
            raw.trim().to_owned()
        } else {
            raw.to_owned()
        };
        self.advance(pipe);
        self.ws();
        if !self.fixed('|') {
            return None;
        }
        self.ws();
        Some(term)
    }
    fn concept(&mut self, allow_value: bool) -> Option<ConceptMention> {
        let start = self.utf16;
        self.ws();
        let code = if allow_value && self.rest.starts_with('#') {
            self.fixed('#');
            let end = self
                .rest
                .bytes()
                .take_while(|x| x.is_ascii_digit() || matches!(x, b'.' | b'-' | b'+'))
                .count();
            let raw = &self.rest[..end];
            let digits = raw.trim_start_matches(['+', '-']);
            if raw.len() - digits.len() > 1
                || digits.split('.').count() > 2
                || !digits
                    .split('.')
                    .all(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            let formatted = format!("#{raw}");
            self.advance(end);
            formatted
        } else if allow_value && self.rest.starts_with('"') {
            // SCG concrete string constant (tx/sct/expressions.js `stringConstant`)
            self.fixed('"');
            let mut literal = String::new();
            let mut chars = self.rest.char_indices();
            let mut end_idx = None;
            while let Some((i, ch)) = chars.next() {
                if ch == '"' {
                    end_idx = Some(i);
                    break;
                }
                if literal.len() > 1024 {
                    return None;
                }
                if ch == '\\'
                    && let Some(&(_, next)) = chars.as_str().char_indices().next().as_ref()
                    && matches!(next, '"' | '\\')
                {
                    chars.next();
                    literal.push(next);
                    continue;
                }
                literal.push(ch);
            }
            let end = end_idx?;
            if literal.is_empty() {
                return None;
            }
            self.advance(end);
            if !self.fixed('"') {
                return None;
            }
            serde_json::to_string(&literal).ok()?
        } else {
            self.concept_id()?
        };
        self.ws();
        let term = if self.gchar('|') {
            Some(self.parse_term(true)?)
        } else {
            None
        };
        Some(ConceptMention { code, term, start })
    }
    fn attribute_name(&mut self) -> Option<ConceptMention> {
        let start = self.utf16;
        self.ws();
        let code = self.concept_id()?;
        self.ws();
        let term = if self.gchar('|') {
            Some(self.parse_term(false)?)
        } else {
            None
        };
        Some(ConceptMention { code, term, start })
    }
    fn attr(&mut self, depth: usize) -> Option<ParsedAttr> {
        let name = self.attribute_name()?;
        if !self.fixed('=') {
            return None;
        }
        self.ws();
        let value = if self.gchar('(') {
            let value = self.expr(depth + 1, true)?;
            self.ws();
            if !self.fixed(')') {
                return None;
            }
            value
        } else {
            let c = self.concept(true)?;
            if self.rest.starts_with(':') || self.rest.starts_with('+') {
                return None;
            }
            ParsedExpr {
                focus: vec![c],
                groups: vec![],
            }
        };
        self.ws();
        Some(ParsedAttr { name, value })
    }
    fn expr(&mut self, depth: usize, subexpr: bool) -> Option<ParsedExpr> {
        if depth > 24 {
            return None;
        }
        if subexpr {
            self.ws();
        }
        let mut focus = vec![self.concept(false)?];
        while self.gchar('+') {
            focus.push(self.concept(false)?);
        }
        let mut groups = vec![];
        if self.gchar(':') {
            self.ws();
            let mut first = true;
            loop {
                if !first {
                    let saved_rest = self.rest;
                    let saved_utf16 = self.utf16;
                    let comma = self.gchar(',');
                    self.ws();
                    if !self.rest.starts_with('{') && !comma {
                        self.rest = saved_rest;
                        self.utf16 = saved_utf16;
                        break;
                    }
                }
                if self.rest.starts_with('{') {
                    self.fixed('{');
                    self.ws();
                    let mut group = vec![self.attr(depth)?];
                    while self.gchar(',') {
                        group.push(self.attr(depth)?);
                    }
                    self.ws();
                    if !self.fixed('}') {
                        return None;
                    }
                    self.ws();
                    groups.push((true, group));
                } else {
                    groups.push((false, vec![self.attr(depth)?]));
                }
                self.ws();
                first = false;
            }
        }
        Some(ParsedExpr { focus, groups })
    }
    fn parse(input: &str) -> Option<Expr> {
        Self::parse_detailed(input).map(|(expr, _)| expr.to_expr())
    }
    /// The expression and whether it has the status `<<<` (subsumed by). A status prefix
    /// (`===` equivalent, `<<<` subsumed by) says how the expression relates to what it
    /// stands for; it does not change what it names (tx/sct/expressions.js `parse`,
    /// `prefix`), but `<<<` is kept in its rendering (`renderExpression`).
    fn parse_detailed(input: &str) -> Option<(ParsedExpr, bool)> {
        if input.len() > 32768 {
            return None;
        }
        let mut parser = Parser::new(input);
        parser.ws();
        let subsumed = if parser.rest.starts_with('=') {
            for _ in 0..3 {
                if !parser.fixed('=') {
                    return None;
                }
            }
            parser.ws();
            false
        } else if parser.rest.starts_with('<') {
            for _ in 0..3 {
                if !parser.fixed('<') {
                    return None;
                }
            }
            parser.ws();
            true
        } else {
            false
        };
        let expr = parser.expr(0, false)?;
        parser.rest.is_empty().then_some((expr, subsumed))
    }
    fn parse_with_status(input: &str) -> Option<(Expr, bool)> {
        Self::parse_detailed(input).map(|(expr, subsumed)| (expr.to_expr(), subsumed))
    }
}

pub(crate) fn exercise_parser(input: &str) {
    let _ = expression_syntax(input);
    let _ = fhirsmith_grammar_error(input);
    let _ = snomed_release_key(input);
    let _ = snomed_edition_name(input);
    if let Some((parsed, _)) = Parser::parse_detailed(input) {
        let _ = parsed.to_expr();
        let mut terms = HashMap::new();
        parsed.collect_terms(&mut terms);
    }
}

const INDETERMINATE: &str = "Cannot determine SNOMED expression subsumption";
struct Classifier<'a> {
    ed: &'a Edition,
    steps: usize,
    ancestry: HashMap<(String, String), bool>,
    /// Preserve concrete attribute values (`#num`, `"str"`) in `normal()` (tx/sct/expressions.js
    /// `normaliseExpression` keeps `NO_REFERENCE` concepts as-is for `normalForm`/`normalFormTerse`).
    allow_concrete: bool,
}
impl Classifier<'_> {
    fn tick(&mut self) -> Result<()> {
        self.steps += 1;
        if self.steps > 32000 {
            return Err(EditionError::unsupported(INDETERMINATE));
        }
        self.ed.check_control()
    }
    fn covers_code(&mut self, a: &str, b: &str) -> Result<bool> {
        self.tick()?;
        if a == b {
            return Ok(true);
        }
        if a.starts_with('#') || a.starts_with('"') || b.starts_with('#') || b.starts_with('"') {
            return Ok(false);
        }
        let key = (a.to_owned(), b.to_owned());
        if let Some(result) = self.ancestry.get(&key) {
            return Ok(*result);
        }
        let result = self.ed.subsumption(a, b)? == "subsumes";
        self.ancestry.insert(key, result);
        Ok(result)
    }
    fn covers(&mut self, a: &Expr, b: &Expr) -> Result<bool> {
        for code in &a.focus {
            let mut found = false;
            for other in &b.focus {
                if self.covers_code(code, other)? {
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(false);
            }
        }
        for group in &a.groups {
            let mut found = false;
            'candidate: for candidate in &b.groups {
                for (name, value) in group {
                    let mut matched = false;
                    for (k, v) in candidate {
                        self.tick()?;
                        if name == k && self.covers(value, v)? {
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        continue 'candidate;
                    }
                }
                found = true;
                break;
            }
            if !found {
                return Ok(false);
            }
        }
        Ok(true)
    }
    fn merge(&mut self, a: &Group, b: &Group) -> Result<Option<Group>> {
        // Ambiguous repeated attribute names cannot safely identify corresponding
        // roles across two groups. Keep the original groups in that case.
        if [a, b].iter().any(|g| {
            let mut seen = BTreeSet::new();
            g.iter().any(|(name, _)| !seen.insert(name))
        }) {
            return Ok(None);
        }
        let mut merged = a.clone();
        let mut overlap = false;
        for (name, value) in b {
            let Some((_, existing)) = merged.iter_mut().find(|(k, _)| k == name) else {
                merged.push((name.clone(), value.clone()));
                continue;
            };
            overlap = true;
            if self.covers(existing, value)? {
                *existing = value.clone()
            } else if !self.covers(value, existing)? {
                return Ok(None);
            }
        }
        Ok(overlap.then_some(merged))
    }
    fn normal(&mut self, expr: &Expr, depth: usize) -> Result<Expr> {
        self.tick()?;
        if depth > 24 {
            return Err(EditionError::unsupported(INDETERMINATE));
        }
        let mut out = Expr::default();
        // Match tx/sct/expressions.js `SnomedExpression.canonical()`: explicit refinement groups
        // precede ungrouped refinements before the stable sort by first attribute code.
        let mut ungrouped: Vec<Group> = Vec::new();
        let cmp_groups = |a: &Group, b: &Group| match (a.first(), b.first()) {
            (Some(ra), Some(rb)) => ra.0.cmp(&rb.0),
            _ => a.len().cmp(&b.len()),
        };
        for code in &expr.focus {
            if code.starts_with('#') || code.starts_with('"') {
                if self.allow_concrete && depth > 0 {
                    out.focus.push(code.clone());
                    continue;
                }
                return Err(EditionError::unsupported(INDETERMINATE));
            }
            let id = self.ed.id(code)?.ok_or_else(|| {
                EditionError::Unsupported(format!("Unknown expression concept '{code}'"))
            })?;
            let nf: Option<String> = self
                .ed
                .db
                .prepare_cached(
                    self.ed
                        .sql("SELECT key FROM ix_key WHERE name='normalForm' AND id=+?"),
                )
                .map_err(err)?
                .query_row([id], |r| r.get(0))
                .optional()
                .map_err(err)?;
            if let Some(nf) = nf {
                let parsed =
                    Parser::parse(&nf).ok_or_else(|| EditionError::unsupported(INDETERMINATE))?;
                out.focus.extend(parsed.focus);
                for (group, explicit) in parsed.groups.into_iter().zip(parsed.explicit_groups) {
                    if explicit {
                        out.groups.push(group);
                    } else {
                        for attr in group {
                            ungrouped.push(vec![attr]);
                        }
                    }
                }
            } else {
                out.focus.push(code.clone());
                let primitive = self
                    .ed
                    .db
                    .prepare_cached(self.ed.sql(
                        "SELECT EXISTS(SELECT 1 FROM link l
                      JOIN property p ON p.id=l.property_id
                      JOIN concept c ON c.id=l.target_id
                      WHERE l.subject_id=+? AND l.active=1 AND p.code='definitionStatusId'
                        AND c.code='900000000000074008')",
                    ))
                    .map_err(err)?
                    .query_row([id], |r| r.get::<_, bool>(0))
                    .map_err(err)?;
                if !primitive {
                    return Err(EditionError::unsupported(INDETERMINATE));
                }
                // Match `store.js:linksFrom` (PRIMARY KEY `(subject_id, property_id, group_id,
                // target_id, active)`) and `expressions.js:addDefiningAttributes` (JS Map insertion
                // order for non-zero groups) so tied group/attribute codes stay in identical order.
                let mut q = self
                    .ed
                    .db
                    .prepare_cached(&self.ed.sql_owned(format!(
                        "SELECT l.group_id,p.code,c.code FROM link l
                       JOIN property p ON p.id=l.property_id
                       JOIN concept c ON c.id=l.target_id
                      WHERE l.subject_id=+? AND l.active=1 AND +l.property_id IN ({})
                      ORDER BY l.property_id,l.group_id,l.target_id",
                        self.ed.refinable_link_list()
                    )))
                    .map_err(err)?;
                let rows = q
                    .query_map([id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
                    .map_err(err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(err)?;
                let mut grouped: Vec<(i64, Group)> = Vec::new();
                for (group, name, target) in rows {
                    let attr = (name, self.normal(&Expr::concept(target), depth + 1)?);
                    if group == 0 {
                        ungrouped.push(vec![attr])
                    } else if let Some((_, g)) = grouped.iter_mut().find(|(gid, _)| *gid == group) {
                        g.push(attr);
                    } else {
                        grouped.push((group, vec![attr]));
                    }
                }
                out.groups.extend(grouped.into_iter().map(|(_, g)| g));
            }
        }
        for (i, group) in expr.groups.iter().enumerate() {
            let explicit = expr.explicit_groups.get(i).copied().unwrap_or(true);
            let mut normalized = vec![];
            for (name, value) in group {
                if self.ed.id(name)?.is_none() {
                    return Err(EditionError::Unsupported(format!(
                        "Unknown expression concept '{name}'"
                    )));
                }
                if !self.ed.props.contains_key(name)
                    && !self
                        .ed
                        .subsumption("410662002", name)
                        .is_ok_and(|r| matches!(r, "subsumes" | "equivalent"))
                {
                    return Err(EditionError::unsupported(INDETERMINATE));
                }
                normalized.push((name.clone(), self.normal(value, depth + 1)?));
            }
            if explicit {
                out.groups.push(normalized);
            } else {
                for attr in normalized {
                    ungrouped.push(vec![attr]);
                }
            }
        }
        out.groups.extend(ungrouped);
        for group in &mut out.groups {
            group.sort_by(|a, b| a.0.cmp(&b.0));
            group.dedup();
        }
        out.groups.sort_by(cmp_groups);
        out.groups.dedup();
        let mut i = 0;
        while i < out.groups.len() {
            let mut j = i + 1;
            while j < out.groups.len() {
                self.tick()?;
                if let Some(merged) = self.merge(&out.groups[i], &out.groups[j])? {
                    out.groups[i] = merged;
                    out.groups.remove(j);
                } else {
                    j += 1
                }
            }
            i += 1
        }
        // Publish a deterministic long form after merges, retaining only the
        // most specific root when a conjunction also contains its ancestor.
        out.focus.sort();
        out.focus.dedup();
        let mut roots = vec![];
        for code in &out.focus {
            let mut redundant = false;
            for other in &out.focus {
                if code != other && self.covers_code(code, other)? {
                    redundant = true;
                    break;
                }
            }
            if !redundant {
                roots.push(code.clone())
            }
        }
        out.focus = roots;
        for group in &mut out.groups {
            group.sort_by(|a, b| a.0.cmp(&b.0));
            group.dedup();
        }
        out.groups.sort_by(cmp_groups);
        out.groups.dedup();
        out.explicit_groups = vec![true; out.groups.len()];
        Ok(out)
    }
}

impl Edition {
    /// The expression as FHIRsmith reads it (tx/sct/expressions.js checkExpression,
    /// selfGroupRefinements): an ungrouped refinement whose attribute the MRCM groups in a
    /// domain rule that applies to the focus is put in a relationship group of its own (the
    /// classifiable form of the close-to-user form), after the groups written; the ungrouped
    /// refinements left come first, as FHIRsmith renders them (renderExpressionParts).
    /// Attribute values are read the same way.
    fn self_grouped(&self, expr: &Expr) -> Result<Expr> {
        self.check_control()?;
        let mut ungrouped = vec![];
        let mut written = vec![];
        let mut own = vec![];
        let mut unique_focus: Vec<String> = Vec::with_capacity(expr.focus.len());
        let mut seen_focus = HashSet::new();
        for f in &expr.focus {
            if seen_focus.insert(f.as_str()) {
                unique_focus.push(f.clone());
            }
        }
        let mut grouped_cache: HashMap<String, bool> = HashMap::new();
        for (group, &explicit) in expr.groups.iter().zip(&expr.explicit_groups) {
            let mut read = vec![];
            for (attr, value) in group {
                read.push((attr.clone(), self.self_grouped(value)?));
            }
            if explicit {
                written.push(read);
                continue;
            }
            for (attr, value) in read {
                let grouped = if let Some(&g) = grouped_cache.get(&attr) {
                    g
                } else {
                    let g = self
                        .applicable_domain_rules(&unique_focus, &attr)?
                        .iter()
                        .any(|rule| rule.get(1).is_some_and(|g| g == "1"));
                    grouped_cache.insert(attr.clone(), g);
                    g
                };
                if grouped {
                    own.push(vec![(attr, value)]);
                } else {
                    ungrouped.push(vec![(attr, value)]);
                }
            }
        }
        let mut explicit_groups = vec![false; ungrouped.len()];
        explicit_groups.resize(ungrouped.len() + written.len() + own.len(), true);
        let mut groups = ungrouped;
        groups.extend(written);
        groups.extend(own);
        Ok(Expr {
            focus: expr.focus.clone(),
            groups,
            explicit_groups,
        })
    }
    fn render_expression(
        &self,
        expr: &Expr,
        depth: usize,
        supplied: &HashMap<&str, &str>,
    ) -> Result<Option<(String, String, Vec<Value>)>> {
        let mut code = String::new();
        let mut display = String::new();
        let mut props = vec![];
        let label = |code: &str| {
            if let Some(term) = supplied.get(code) {
                return Ok(Some((*term).to_owned()));
            }
            self.db
                .prepare_cached(self.sql("SELECT display FROM concept WHERE cs_id={cs} AND code=?"))
                .map_err(err)?
                .query_row([code], |r| r.get::<_, String>(0))
                .optional()
                .map_err(err)
        };
        for (n, focus) in expr.focus.iter().enumerate() {
            if n > 0 {
                code.push('+');
                display.push('+')
            }
            code.push_str(focus);
            if focus.starts_with('#') || focus.starts_with('"') {
                display.push_str(focus)
            } else if let Some(term) = label(focus)? {
                display.push_str(&format!("{focus}|{term}|"))
            } else {
                return Ok(None);
            }
        }
        if !expr.groups.is_empty() {
            code.push(':');
            display.push(':')
        }
        for (n, g) in expr.groups.iter().enumerate() {
            self.check_control()?;
            if n > 0 {
                code.push(',');
                display.push(',')
            }
            let grouped = expr.explicit_groups[n];
            if grouped {
                code.push('{');
                display.push('{')
            }
            for (i, (name, value)) in g.iter().enumerate() {
                if i > 0 {
                    code.push(',');
                    display.push(',')
                }
                let Some(term) = label(name)? else {
                    return Ok(None);
                };
                if !self.props.contains_key(name)
                    && !self
                        .subsumption("410662002", name)
                        .is_ok_and(|r| matches!(r, "subsumes" | "equivalent"))
                {
                    return Ok(None);
                }
                let Some((val, rendered, _)) =
                    self.render_expression(value, depth + 1, supplied)?
                else {
                    return Ok(None);
                };
                let nested = !value.simple();
                code.push_str(&format!("{name}="));
                display.push_str(&format!("{name}|{term}|="));
                if nested {
                    code.push('(');
                    display.push('(')
                }
                code.push_str(&val);
                display.push_str(&rendered);
                if nested {
                    code.push(')');
                    display.push(')')
                }
                if depth == 0 {
                    let mut prop = if val.starts_with('#') || val.starts_with('"') {
                        serde_json::json!({"code":name,"_parts":[{"name":"code-display","valueString":term}],"_refinement":true})
                    } else {
                        let desc = if !nested {
                            label(&val)?.unwrap_or_else(|| val.clone())
                        } else {
                            rendered
                        };
                        serde_json::json!({"code":name,"_parts":[{"name":"description","valueString":desc},{"name":"code-display","valueString":term}],"_refinement":true})
                    };
                    if let Some(number) = val.strip_prefix('#') {
                        if let Ok(parsed) = number.parse::<serde_json::Number>() {
                            let is_int = parsed.as_f64().is_some_and(|n| {
                                n.fract() == 0.0 && i32::try_from(n as i64).is_ok()
                            }) && (self.is_integer_attribute(name)?
                                || (!number.contains('.') && !self.is_decimal_attribute(name)?));
                            if is_int && let Some(n) = parsed.as_f64() {
                                prop["valueInteger"] = (n as i64).into();
                            } else {
                                prop["valueDecimal"] = Value::Number(parsed);
                            }
                        } else {
                            prop["valueDecimal"] = Value::String(val);
                        }
                    } else if val.starts_with('"') {
                        prop["valueString"] =
                            serde_json::from_str::<String>(&val).unwrap_or(val).into();
                    } else {
                        prop["valueCode"] = val.into()
                    }
                    props.push(prop)
                }
            }
            if grouped {
                code.push('}');
                display.push('}')
            }
        }
        Ok(Some((code, display, props)))
    }
    pub(crate) fn named_normal_form(&self, code: &str, full: bool) -> Result<Option<String>> {
        let Some(parsed) = Parser::parse(code) else {
            return Ok(None);
        };
        let expr = if parsed.simple() {
            let Some(id) = self.id(&parsed.focus[0])? else {
                return Ok(None);
            };
            let stored: Option<String> = self
                .db
                .prepare_cached(
                    self.sql("SELECT key FROM ix_key WHERE name='normalForm' AND id=+?"),
                )
                .map_err(err)?
                .query_row([id], |r| r.get(0))
                .optional()
                .map_err(err)?;
            match stored {
                Some(form) if !full => return Ok(Some(form)),
                Some(form) => {
                    Parser::parse(&form).ok_or_else(|| EditionError::unsupported(INDETERMINATE))?
                }
                None => {
                    // Primitive concepts absent from ix_key still carry their defining
                    // attributes in normalForm (tx/sct/expressions.js addDefiningAttributes).
                    let mut classifier = Classifier {
                        ed: self,
                        steps: 0,
                        ancestry: HashMap::new(),
                        allow_concrete: true,
                    };
                    classifier.normal(&parsed, 0).unwrap_or(parsed)
                }
            }
        } else {
            let mut classifier = Classifier {
                ed: self,
                steps: 0,
                ancestry: HashMap::new(),
                allow_concrete: true,
            };
            classifier.normal(&parsed, 0)?
        };
        Ok(self
            .render_expression(&expr, 0, &HashMap::new())?
            .map(|(minimal, display, _)| if full { display } else { minimal }))
    }
    pub(crate) fn invalid_expression_reason(&self, input: &str) -> Result<Option<String>> {
        let Some((parsed, _)) = Parser::parse_detailed(input) else {
            // FHIRsmith's wording where its parser rejects the input too
            let reason = fhirsmith_grammar_error(input)
                .unwrap_or_else(|| "Invalid SNOMED CT compositional grammar".to_owned());
            return Ok(Some(format!("Not a valid expression: {reason}")));
        };
        self.check_expression(&parsed)
    }
    /// The concept an expression of one concept (with a term or a status prefix) names.
    pub(super) fn simple_expression_concept(&self, input: &str) -> Option<String> {
        Parser::parse(input)
            .filter(Expr::simple)
            .map(|e| e.focus[0].clone())
    }
    pub(crate) fn expression_membership(&self, input: &str, filters: &[Value]) -> Result<bool> {
        let Some((parsed, _)) = Parser::parse_detailed(input) else {
            return Ok(false);
        };
        if self.check_expression(&parsed)?.is_some() {
            return Ok(false);
        }
        let expr = self.self_grouped(&parsed.to_expr())?;
        for filter in filters {
            if self.expressions_filter(filter) {
                if filter["value"] == "false" {
                    return Ok(false);
                }
            } else if filter["property"] == "constraint" {
                let mut rels = ecl::focus_relations(self, &expr.focus)?;
                let mut next = rels.iter().map(|r| r.group).max().unwrap_or(0);
                for (i, g) in expr.groups.iter().enumerate() {
                    let group = if expr.explicit_groups[i] {
                        next += 1;
                        next
                    } else {
                        0
                    };
                    for (attr, val) in g {
                        let Some((pid, _)) = self.props.get(attr) else {
                            return Ok(false);
                        };
                        let target = if let Some(n) = val.focus[0].strip_prefix('#') {
                            ecl::ExpressionTarget::Number(n.into())
                        } else if let Some(id) = self.id(&val.focus[0])? {
                            ecl::ExpressionTarget::Id(id)
                        } else {
                            return Ok(false);
                        };
                        rels.push(ecl::ExpressionRelation {
                            name: *pid,
                            group,
                            target,
                            reverse: false,
                        });
                    }
                }
                if !ecl::matches_expression(
                    self,
                    filter["value"].as_str().unwrap_or(""),
                    &expr.focus,
                    &rels,
                )? {
                    return Ok(false);
                }
            } else if !self.matches(&expr.focus[0], std::slice::from_ref(filter))? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(super) fn expression_fact(&self, input: &str) -> Result<Option<crate::fact::Fact>> {
        let Some((parsed, subsumed)) = Parser::parse_detailed(input) else {
            return Ok(None);
        };
        if self.check_expression(&parsed)?.is_some() {
            return Ok(None);
        }
        let expr = parsed.to_expr();
        // (one concept is that concept, unless it is `<<<` one: a subtype of it, not it, whose
        // code keeps the `<<<` (sqlite-v2 snomed.js _locate, _nativeAnswer `code`))
        let simple = expr.simple() && !subsumed;
        let mut supplied = HashMap::new();
        parsed.collect_terms(&mut supplied);
        // In its normal form only when written identically to what the expression renders to
        // (tx/cs/cs-snomed.js `code()` / sqlite-v2/snomed.js `_locate` & `_nativeAnswer`:
        // terms (`|...|`), `===` prefix, or extra whitespace are not in normal form; `<<<X`
        // keeps `<<<` as its own normal form).
        // one concept, with a term or a status prefix: that concept
        if simple {
            return Ok(self
                .facts(&expr.focus)?
                .remove(&expr.focus[0])
                .map(|mut f| {
                    f.input_normal = Some(input == expr.focus[0]);
                    f
                }));
        }
        let expr = self.self_grouped(&expr)?;
        let Some((mut code, mut display, props)) = self.render_expression(&expr, 0, &supplied)?
        else {
            return Ok(None);
        };
        self.note_content();
        if subsumed {
            code.insert_str(0, "<<<");
            display.insert_str(0, "<<<");
        }
        let mut focus = self.facts(&expr.focus)?;
        let Some(mut fact) = focus.remove(&expr.focus[0]) else {
            return Ok(None);
        };
        let properties = fact.properties.as_mut().expect("a concept's properties");
        if expr.focus.len() > 1 {
            // Multi-focus SNOMED expressions do not inherit focus concept properties
            // (tx/cs/cs-snomed.js extendLookup: `ctxt.expression?.concepts.length == 1`;
            // sqlite-v2/snomed.js _nativeLookup: `if (ctxt.expression.concepts.length === 1)`).
            properties.clear();
        }
        properties.extend(props.iter().map(crate::fact::Property::from_value));
        fact.input_normal = Some(input == code);
        // One concept written `<<< X` is the concept X for everything but its code, `<<<X`:
        // its display, designations, status and properties are X's (sqlite-v2 snomed.js, the
        // expression context's `answer`, upstream 4a524b60; as cs-snomed.js answers it).
        if expr.simple() {
            fact.code = Some(code.into());
            return Ok(Some(fact));
        }
        fact.code = Some(code.into());
        fact.display = Some(display.clone().into());
        // Complex SNOMED expressions are active and carry no concept status
        // (tx/cs/cs-snomed.js:3381,3396; sqlite-v2/snomed.js:508,511).
        fact.inactive = Some(false);
        fact.abstract_ = Some(false);
        fact.status = None;
        let mut generated = crate::fact::Designation::empty();
        generated.set_language("en-US");
        generated.set_value(display);
        fact.expansion_designations = Some(vec![generated.clone()]);
        // (the generated display is the preferred designation: sqlite-v2 snomed.js
        // _nativeAnswer `designations`)
        fact.designations = Some(vec![
            generated.with_use(crate::fact::preferred_for_language()),
        ]);
        fact.extension_display = Some("generated".into());
        fact.lookup_only_properties = Some(true);
        Ok(Some(fact))
    }
    /// The concept a code names for its terms: X for one concept written `<<< X` (with or
    /// without terms), which is the concept X for everything but its code (sqlite-v2
    /// snomed.js, the expression context's `answer`, upstream 4a524b60); else the code.
    pub(crate) fn term_concept<'a>(&self, code: &'a str) -> std::borrow::Cow<'a, str> {
        if self.config.snomed_grammar
            && code.trim_start().starts_with("<<<")
            && let Some((expr, true)) = Parser::parse_with_status(code)
            && expr.simple()
        {
            return expr.focus[0].clone().into();
        }
        code.into()
    }
    pub(crate) fn expression_relation(&self, a: &str, b: &str) -> Result<&'static str> {
        let (pa, _) =
            Parser::parse_detailed(a).ok_or_else(|| EditionError::unsupported(INDETERMINATE))?;
        let (pb, _) =
            Parser::parse_detailed(b).ok_or_else(|| EditionError::unsupported(INDETERMINATE))?;
        let a = pa.to_expr();
        let b = pb.to_expr();
        if a.simple() && b.simple() {
            for parsed in [&pa, &pb] {
                if let Some(reason) = self.check_expression(parsed)? {
                    return Err(EditionError::Unsupported(reason));
                }
            }
            return self.subsumption(&a.focus[0], &b.focus[0]);
        }
        for parsed in [&pa, &pb] {
            if let Some(reason) = self.check_expression(parsed)? {
                return Err(EditionError::Unsupported(reason));
            }
        }
        let mut classifier = Classifier {
            ed: self,
            steps: 0,
            ancestry: HashMap::new(),
            allow_concrete: true,
        };
        let a = classifier.normal(&a, 0)?;
        let b = classifier.normal(&b, 0)?;
        let rel = match (classifier.covers(&a, &b)?, classifier.covers(&b, &a)?) {
            (true, true) => "equivalent",
            (true, false) => "subsumes",
            (false, true) => "subsumed-by",
            _ => return Err(EditionError::unsupported(INDETERMINATE)),
        };
        self.note_content();
        Ok(rel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expression_parser_preserves_group_boundaries_and_rejects_unhandled_syntax() {
        let expr = Parser::parse("10 |focus| + 11 : {20=(12:30=13),21=14},20=15").unwrap();
        assert_eq!(expr.focus, ["10", "11"]);
        assert_eq!(expr.groups.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(expr.groups[0][0].1.groups[0][0].0, "30");
        for value in [
            "10:20=#3.4.5",
            "10:20=12 trailing",
            "10:{20=12",
            "10:20=(12",
            "10:",
            "10 |unterminated",
        ] {
            assert!(Parser::parse(value).is_none(), "{value}");
        }
    }
    #[test]
    #[ignore = "requires the pinned imported SNOMED test edition"]
    fn normal_forms_independent_controls() {
        let path = crate::edition::test_fixtures_dir().join("sct-test-20250909-lo.db");
        let ed = Edition::open(&path).unwrap();
        assert_eq!(
            ed.expression_relation(
                "64572001:{363698007=10200004,116676008=68790008}",
                "64572001:{116676008=68790008,363698007=10200004}"
            ),
            Ok("equivalent")
        );
        assert_eq!(
            ed.expression_relation(
                "64572001:{363698007=10200004,116676008=68790008}",
                "64572001:{363698007=10200004},{116676008=68790008}"
            ),
            Ok("subsumed-by")
        );
        assert_eq!(
            ed.expression_relation(
                "64572001:363698007=(39607008:272741003=24028007)",
                "64572001:363698007=39607008"
            ),
            Ok("subsumed-by")
        );
        assert_eq!(
            ed.expression_relation(
                "64572001:{363698007=10200004},{363698007=39607008}",
                "64572001:{363698007=10200004}"
            ),
            Ok("subsumed-by")
        );
        assert_eq!(
            ed.expression_relation("64572001:363698007=39607008", "64572001:363698007=10200004"),
            Err(EditionError::unsupported(INDETERMINATE))
        );
        assert_eq!(
            ed.expression_relation(
                "64572001:363698007=10200004",
                "64572001:363698007=10200004,363698007=10200004"
            ),
            Ok("equivalent")
        );
        assert!(
            ed.expression_relation("64572001:363698007=999999999999", "64572001")
                .unwrap_err()
                .contains("999999999999")
        );
        assert_eq!(
            ed.expression_relation("373873005:1142139005=#2", "373873005"),
            Ok("subsumed-by")
        );
        assert_eq!(
            ed.expression_relation("373873005:1142139005=#2", "373873005:1142139005=#3"),
            Err(EditionError::unsupported(INDETERMINATE))
        );
    }
    #[test]
    #[ignore = "requires the pinned imported SNOMED test edition"]
    fn mrcm_uses_the_selected_editions_range_group_and_reference_set_rules() {
        let ed = Edition::open(&crate::edition::test_fixtures_dir().join("sct-test-20250909-lo.db"))
            .unwrap();
        for (code, reason) in [
            ("10200004:272741003=24028007", "723264001"),
            ("39607008:{272741003=24028007}", "relationship group"),
            (
                "39607008:272741003=24028007,272741003=24028007",
                "at most 1",
            ),
            ("373873005:{1142135004=#-1}", "dec(>#0..)"),
            ("373873005:1142139005=#9.5", "int(>#0..)"),
            ("85562004:363698007=39607008", "404684003"),
            ("39607008:272741003=85562004", "182353008"),
        ] {
            assert!(ed.lookup(code).unwrap().is_none(), "{code}");
            assert!(
                ed.invalid_expression_reason(code)
                    .unwrap()
                    .unwrap()
                    .contains(reason),
                "{code}"
            );
        }
        for code in [
            "373873005:{1142135004=#0.25}",
            "39607008:272741003=24028007",
            "373873005:1142139005=#19",
        ] {
            assert!(ed.lookup(code).unwrap().is_some(), "{code}");
        }
    }

    #[test]
    fn scg_parser_handles_concrete_string_values() {
        let parsed = Parser::parse(r#"373873005 : 1142139005 = "str""#).expect("valid SCG");
        assert_eq!(parsed.focus, vec!["373873005"]);
        assert_eq!(parsed.groups.len(), 1);
        assert_eq!(parsed.groups[0][0].0, "1142139005");
        assert_eq!(parsed.groups[0][0].1.focus, vec![r#""str""#]);

        // Escaped quotes inside string constant
        let escaped =
            Parser::parse(r#"373873005 : 1142139005 = "a\"b\\c""#).expect("escaped string");
        assert_eq!(escaped.groups[0][0].1.focus, vec![r#""a\"b\\c""#]);

        // Empty or unterminated string constants are rejected
        assert!(Parser::parse(r#"373873005 : 1142139005 = """#).is_none());
        assert!(Parser::parse(r#"373873005 : 1142139005 = "unterminated"#).is_none());
    }

    #[test]
    fn simple_scg_expressions_with_terms_or_equiv_prefix_are_not_in_normal_form() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct-nf.db");
        let db = super::super::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            1,
            1,
            |_| "73211009".into(),
            |_| Some("Diabetes mellitus".into()),
            &[("grammar", r#""snomed""#)],
        );
        db.execute(
            "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred,rank) VALUES(10,1,0,1,'en','Diabetes mellitus',1,1,0)",
            [],
        )
        .unwrap();
        drop(db);
        let ed = Edition::open(&path).unwrap();

        let with_term = ed
            .expression_fact("73211009 |Diabetes mellitus|")
            .unwrap()
            .expect("concept with term");
        assert_eq!(with_term.code(), Some("73211009"));
        assert_eq!(with_term.input_normal, Some(false));

        let with_equiv = ed
            .expression_fact("===73211009")
            .unwrap()
            .expect("concept with === prefix");
        assert_eq!(with_equiv.code(), Some("73211009"));
        assert_eq!(with_equiv.input_normal, Some(false));

        let subtype = ed
            .expression_fact("<<<73211009")
            .unwrap()
            .expect("concept with <<< prefix");
        assert_eq!(subtype.code(), Some("<<<73211009"));
        assert_eq!(subtype.input_normal, Some(true));

        let subtype_with_term = ed
            .expression_fact("<<<73211009 |Diabetes mellitus|")
            .unwrap()
            .expect("subtype with term");
        assert_eq!(subtype_with_term.code(), Some("<<<73211009"));
        assert_eq!(subtype_with_term.input_normal, Some(false));
    }

    #[test]
    fn normal_form_preserves_focus_group_order_on_attribute_name_ties() {
        // Regression test for pdeep-r5-00412 (`sct-scg-lk-multi_group`):
        // JS SnomedRefinementGroup.compare() compares only refinements[0].name.code using a
        // stable sort, so when focus normalForm and an explicit refinement group share the same
        // first attribute code (116676008), the focus group (=74281007) MUST precede the
        // explicit group (=39607008), even though "39607008" < "74281007".
        let codes = [
            ("22298006", "Myocardial infarction"),
            ("417163006", "Traumatic or non-traumatic injury"),
            ("116676008", "Associated morphology"),
            ("55641003", "Infarct"),
            ("363698007", "Finding site"),
            ("74281007", "Myocardium structure"),
            ("39607008", "Lung structure"),
            ("272741003", "Laterality"),
            ("182353008", "Side"),
            ("246112005", "Severity"),
            ("24484000", "Severe"),
            ("113331007", "Structure of endocrine system"),
            ("900000000000074008", "Primitive"),
        ];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sct-pdeep-00412.db");
        let db = super::super::format1::test_file::create(
            &path,
            "http://snomed.info/sct",
            codes.len() as u32,
            codes.len() as u32,
            |i| codes[(i - 1) as usize].0.into(),
            |i| Some(codes[(i - 1) as usize].1.into()),
            &[("grammar", r#""snomed""#)],
        );
        for (idx, (_, disp)) in codes.iter().enumerate() {
            let id = (idx + 1) as i64;
            db.execute(
                "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred,rank) VALUES(?1,?2,0,1,'en',?3,1,1,0)",
                rusqlite::params![100 + id, id, disp],
            )
            .unwrap();
        }
        // Properties: definitionStatusId + the 4 refining attributes.
        let props = [
            (1, "definitionStatusId", 0),
            (2, "116676008", 1),
            (3, "363698007", 1),
            (4, "272741003", 1),
            (5, "246112005", 1),
        ];
        for (pid, code, refinable) in props {
            db.execute(
                "INSERT INTO property(id,cs_id,code,shape,refinable) VALUES(?1,1,?2,'link',?3)",
                rusqlite::params![pid, code, refinable],
            )
            .unwrap();
        }
        // Mark all non-fully-defined concepts as primitive (id 13 = 900000000000074008).
        for id in 2..=12i64 {
            db.execute(
                "INSERT INTO link(subject_id,property_id,group_id,target_id,active,seq) VALUES(?1,1,0,13,1,0)",
                [id],
            )
            .unwrap();
        }
        // 39607008 (id 7, Lung structure) has defining attribute 272741003=182353008 (prop 4 -> id 9).
        db.execute(
            "INSERT INTO link(subject_id,property_id,group_id,target_id,active,seq) VALUES(7,4,0,9,1,0)",
            [],
        )
        .unwrap();
        // 22298006 (id 1) has stored normalForm: 417163006:{116676008=55641003,363698007=74281007}
        db.execute(
            "INSERT INTO ix_key(name,key,id) VALUES('normalForm','417163006:{116676008=55641003,363698007=74281007}',1)",
            [],
        )
        .unwrap();
        drop(db);

        let ed = Edition::open(&path).unwrap();
        let input = "22298006 : 246112005 = 24484000, { 363698007 = 39607008, 116676008 = 55641003 }{ 363698007 = 113331007 }";
        let nf = ed
            .named_normal_form(input, true)
            .unwrap()
            .expect("normalForm");
        assert_eq!(
            nf,
            "417163006|Traumatic or non-traumatic injury|:{116676008|Associated morphology|=55641003|Infarct|,363698007|Finding site|=74281007|Myocardium structure|},{116676008|Associated morphology|=55641003|Infarct|,363698007|Finding site|=(39607008|Lung structure|:{272741003|Laterality|=182353008|Side|})},{246112005|Severity|=24484000|Severe|},{363698007|Finding site|=113331007|Structure of endocrine system|}"
        );
    }
}
