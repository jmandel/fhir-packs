//! Validate explicit refinements against active post-coordinate MRCM member rows.
use super::*;

const DOMAIN: &str = "723561005";
const RANGE: &str = "723562003";

impl Edition {
    fn model_rows(&self, kind: &str, attr: &str) -> Result<Vec<Vec<String>>> {
        // the MRCM reference set's active rows about the attribute, precoordination
        // and all-content rows (contentTypeId, the last column), all-content last
        let (Some(refset), Some(attr)) = (self.plain_id(kind)?, self.plain_id(attr)?) else {
            return Ok(vec![]);
        };
        let mut rows: Vec<Vec<String>> = self
            .refset_rows(refset, Some(attr), None)?
            .into_iter()
            .map(|r| {
                r.values
                    .into_iter()
                    .map(|v| v.as_str().unwrap_or_default().to_owned())
                    .collect::<Vec<String>>()
            })
            .filter(|v| {
                v.last()
                    .is_some_and(|c| c == "723596005" || c == "723595009")
            })
            .collect();
        rows.sort_by_key(|v| v.last().is_some_and(|c| c == "723595009"));
        Ok(rows)
    }
    /// Whether a reference set has a row about the concept.
    fn refset_has(&self, refset: Id, concept: Option<Id>) -> Result<bool> {
        let Some(concept) = concept else {
            return Ok(false);
        };
        Ok(self.refset_members(refset)?.contains(&concept))
    }
    /// Whether the reference set with this code has any row.
    fn refset_has_rows(&self, code: &str) -> Result<bool> {
        Ok(match self.plain_id(code)? {
            Some(id) => self.is_refset_id(id)?,
            None => false,
        })
    }
    pub(in crate::edition) fn is_integer_attribute(&self, code: &str) -> Result<bool> {
        Ok(self
            .model_rows(RANGE, code)?
            .last()
            .and_then(|r| r.first())
            .is_some_and(|r| r.starts_with("int(")))
    }
    pub(in crate::edition) fn is_decimal_attribute(&self, code: &str) -> Result<bool> {
        Ok(self
            .model_rows(RANGE, code)?
            .last()
            .and_then(|r| r.first())
            .is_some_and(|r| r.starts_with("dec(")))
    }
    fn describe_model_code(&self, code: &str) -> Result<String> {
        let term:Option<String>=self.db.query_row(
            self.sql("SELECT text FROM item d JOIN concept c ON c.id=d.concept_id
               JOIN item_use u USING(use_id)
              WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs} AND d.active=1 AND u.role IN ('fsn','synonym')
              ORDER BY d.id LIMIT 1"),[code],|r|r.get(0)).optional().map_err(err)?;
        Ok(term.map_or_else(|| code.to_owned(), |t| format!("{code} |{t}|")))
    }
    fn range_allows(&self, range: &str, value: &Expr) -> Result<Option<bool>> {
        let concrete_num = value.focus.first().and_then(|c| c.strip_prefix('#'));
        let concrete_str = value.focus.first().filter(|c| c.starts_with('"'));
        if let Some((kind, inner)) = range.strip_suffix(')').and_then(|r| r.split_once('('))
            && matches!(kind, "int" | "dec" | "str")
        {
            if kind == "str" {
                return Ok(Some(concrete_str.is_some()));
            }
            let Some(literal) = concrete_num else {
                return Ok(Some(false));
            };
            if kind == "int" && literal.contains('.') {
                return Ok(Some(false));
            }
            let Ok(number) = literal.parse::<f64>() else {
                return Ok(None);
            };
            if !number.is_finite() {
                return Ok(Some(false));
            }
            let Some((lo, hi)) = inner.split_once("..") else {
                return Ok(None);
            };
            for (bound, lower) in [(lo, true), (hi, false)] {
                let bound = bound.trim();
                if bound.is_empty() {
                    continue;
                }
                let Some((op, n)) = bound.split_once('#') else {
                    return Ok(None);
                };
                let Ok(n) = n.parse::<f64>() else {
                    return Ok(None);
                };
                let ok = match op.trim() {
                    ">" => number > n,
                    "<" => number < n,
                    ">=" => number >= n,
                    "<=" => number <= n,
                    "" if lower => number >= n,
                    "" => number <= n,
                    _ => return Ok(None),
                };
                if !ok {
                    return Ok(Some(false));
                }
            }
            return Ok(Some(true));
        }
        if concrete_num.is_some() || concrete_str.is_some() {
            return Ok(Some(false));
        }
        // Simple hierarchy constraints are common, and the persisted closure
        // answers them without materializing every descendant in an edition.
        let refined = !value.groups.is_empty();
        let mut tokens = range.split('|');
        let prefix = tokens.next().unwrap_or("").trim();
        let label = tokens.next();
        if label.is_none()
            || tokens.next().is_some_and(|tail| tail.trim().is_empty()) && tokens.next().is_none()
        {
            let (op, bound) = if let Some(rest) = prefix.strip_prefix("<<") {
                ("<<", rest.trim())
            } else if let Some(rest) = prefix.strip_prefix('<') {
                ("<", rest.trim())
            } else {
                ("", prefix)
            };
            if !bound.is_empty()
                && bound.bytes().all(|b| b.is_ascii_digit())
                && self.id(bound)?.is_some()
            {
                // A refined expression is strictly below its focus concept(s), so it
                // can satisfy `<` or `<<` when every focus is `<= bound`, never bare `bound`
                // (tx/sqlite-v2/sct-native.js `exprConcept`).
                if refined && op.is_empty() {
                    return Ok(Some(false));
                }
                for code in &value.focus {
                    let result = self.subsumption(bound, code)?;
                    let ok = match op {
                        "<<" => matches!(result, "subsumes" | "equivalent"),
                        "<" if refined => matches!(result, "subsumes" | "equivalent"),
                        "<" => result == "subsumes",
                        _ => result == "equivalent",
                    };
                    if !ok {
                        return Ok(Some(false));
                    }
                }
                return Ok(Some(true));
            }
        }
        if refined {
            let rels = self.range_expression_relations(value)?;
            return match ecl::matches_expression(self, range, &value.focus, &rels) {
                Ok(matched) => Ok(Some(matched)),
                Err(e)
                    if e.starts_with("Unsupported")
                        || e.starts_with("syntax error")
                        || e.contains("is not known") =>
                {
                    Ok(None)
                }
                Err(e) => Err(e),
            };
        }
        let selection = match ecl::evaluate(self, range) {
            Ok(set) => set,
            Err(e)
                if e.starts_with("Unsupported")
                    || e.starts_with("syntax error")
                    || e.contains("is not known") =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        for focus in &value.focus {
            if !self.id(focus)?.is_some_and(|id| selection.contains(&id)) {
                return Ok(Some(false));
            }
        }
        Ok(Some(true))
    }
    /// Collect focus and explicit refinement relations of a refined sub-expression value for
    /// ECL range evaluation (`tx/sqlite-v2/sct-native.js` `exprRels`).
    fn range_expression_relations(&self, expr: &Expr) -> Result<Vec<ecl::ExpressionRelation>> {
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
                    continue;
                };
                let Some(first) = val.focus.first() else {
                    continue;
                };
                let target = if let Some(n) = first.strip_prefix('#') {
                    ecl::ExpressionTarget::Number(n.into())
                } else if let Some(s) = first.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    ecl::ExpressionTarget::Text(s.into())
                } else if let Some(id) = self.id(first)? {
                    ecl::ExpressionTarget::Id(id)
                } else {
                    continue;
                };
                rels.push(ecl::ExpressionRelation {
                    name: *pid,
                    group,
                    target,
                    reverse: false,
                });
            }
        }
        Ok(rels)
    }
    /// Whether a domain rule holds for one of the focus concepts: membership when the
    /// domain is a reference set, else subsumption.
    fn domain_holds(&self, domain: &str, focus: &[String]) -> Result<bool> {
        let Some(domain_id) = self.id(domain)? else {
            return Ok(false);
        };
        let refset = self.is_refset_id(domain_id)?;
        for code in focus
            .iter()
            .filter(|c| !c.starts_with('#') && !c.starts_with('"'))
        {
            let holds = if refset {
                let id = self.id(code)?;
                self.refset_has(domain_id, id)?
            } else {
                self.id(code)?.is_some()
                    && matches!(self.subsumption(domain, code)?, "equivalent" | "subsumes")
            };
            if holds {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The attribute's MRCM domain rules that apply to an expression with this focus
    /// (FHIRsmith `applicableDomainRules`, tx/sct/expressions.js): when the attribute has
    /// mandatory rules, those that hold, together with its optional rules, which narrow
    /// them and must all hold; without mandatory rules, the optional rules that hold. None
    /// when no rule applies. Each rule is its row's fields (domain, grouped, ...).
    pub(super) fn applicable_domain_rules(
        &self,
        focus: &[String],
        attr: &str,
    ) -> Result<Vec<Vec<String>>> {
        let rules = self.model_rows(DOMAIN, attr)?;
        let optional = |r: &Vec<String>| r.get(4).is_some_and(|s| s == "723598006");
        let (mandatory, restrictions): (Vec<_>, Vec<_>) =
            rules.into_iter().partition(|r| !optional(r));
        let (alternatives, restrictions) = if mandatory.is_empty() {
            (restrictions, vec![])
        } else {
            (mandatory, restrictions)
        };
        let mut matched = vec![];
        for rule in alternatives {
            if self.domain_holds(rule.first().map_or("", String::as_str), focus)? {
                matched.push(rule);
            }
        }
        if matched.is_empty() {
            return Ok(vec![]);
        }
        for rule in &restrictions {
            if !self.domain_holds(rule.first().map_or("", String::as_str), focus)? {
                return Ok(vec![]);
            }
        }
        matched.extend(restrictions);
        Ok(matched)
    }
    /// Normalize a term for SCG `|term|` matching (tx/sct/expressions.js `normalizeText`):
    /// collapse runs of ASCII whitespace (` `, `\t`, `\n`, `\r`) to a single space, lowercase,
    /// and trim.
    fn normalize_term(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut was_ws = false;
        for ch in text.chars() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                if !was_ws {
                    out.push(' ');
                    was_ws = true;
                }
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
                was_ws = false;
            }
        }
        out.trim().to_owned()
    }
    /// Active FSN and synonym terms of `code` in description order, falling back to
    /// `concept.display` when an edition has no typed FSN/synonym rows
    /// (tx/sqlite-v2/sct-native.js `listDisplayNames`).
    fn expression_display_names(&self, code: &str) -> Result<Vec<String>> {
        let mut stmt = self
            .db
            .prepare_cached(self.sql(
                "SELECT trim(d.text) FROM item d
                   JOIN concept c ON c.id=d.concept_id
                   JOIN item_use u USING(use_id)
                  WHERE c.cs_id={cs} AND c.code=? AND d.cs_id={cs}
                    AND d.active=1 AND u.role IN ('fsn','synonym')
                  ORDER BY d.id",
            ))
            .map_err(err)?;
        let mut out: Vec<String> = stmt
            .query_map([code], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        if out.is_empty()
            && let Some(display) = self
                .db
                .prepare_cached(self.sql("SELECT display FROM concept WHERE cs_id={cs} AND code=?"))
                .map_err(err)?
                .query_row([code], |r| r.get::<_, Option<String>>(0))
                .optional()
                .map_err(err)?
                .flatten()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        {
            out.push(display);
        }
        Ok(out)
    }
    /// Validate one concept mention (tx/sct/expressions.js `checkConcept`,
    /// tx/sqlite-v2/sct-native.js `checkConcept`): existence, optional attribute-hierarchy
    /// check (`410662002`), and `|term|` match against active defined terms.
    fn check_concept(
        &self,
        concept: &ConceptMention,
        must_be_attribute: bool,
    ) -> Result<Option<String>> {
        let code = &concept.code;
        if code.starts_with('#') || code.starts_with('"') {
            return Ok(None);
        }
        if self.id(code)?.is_none() {
            if code == "111115" {
                return Ok(None);
            }
            return Ok(Some(format!(
                "Not a valid expression: Concept {code} not found"
            )));
        }
        if must_be_attribute
            && self.id("410662002")?.is_some()
            && self.subsumption("410662002", code)? != "subsumes"
        {
            return Ok(Some(format!(
                "Not a valid expression: Concept {} is not valid in this context (must be a descendant of {})",
                self.describe_model_code(code)?,
                self.describe_model_code("410662002")?
            )));
        }
        if let Some(term) = concept.term.as_deref()
            && !term.is_empty()
        {
            let display_names = self.expression_display_names(code)?;
            let wanted = Self::normalize_term(term);
            let ok = display_names
                .iter()
                .any(|d| Self::normalize_term(d) == wanted);
            if !ok {
                let valid_terms = display_names.join("\", \"");
                return Ok(Some(format!(
                    "Not a valid expression: Term \"{term}\" doesn't match a defined term at position {} (valid terms would be from this list: \"{valid_terms}\")",
                    concept.start
                )));
            }
        }
        Ok(None)
    }
    fn check_refinement_domain(&self, focus: &[String], attr: &str) -> Result<Option<String>> {
        const PREFIX: &str = "Not a valid expression: The SNOMED CT concept model";
        let rules = self.model_rows(DOMAIN, attr)?;
        let name = self.describe_model_code(attr)?;
        if rules.is_empty() {
            if self.refset_has_rows(DOMAIN)? {
                return Ok(Some(format!(
                    "{PREFIX} does not define any domain for the attribute {name}, so it cannot be used in an expression"
                )));
            }
            return Ok(None);
        }
        let mandatory = rules
            .iter()
            .any(|r| r.get(4).is_some_and(|s| s != "723598006"));
        let mut matched = false;
        let mut alternatives = vec![];
        let mut restrictions = vec![];
        for rule in rules {
            let [domain, _, _, _, strength, _] = rule.as_slice() else {
                continue;
            };
            let Some(domain_id) = self.id(domain)? else {
                continue;
            };
            let refset = self.is_refset_id(domain_id)?;
            let mut holds = false;
            for code in focus {
                if refset {
                    let id = self.id(code)?;
                    holds |= self.refset_has(domain_id, id)?;
                } else if self.id(code)?.is_some() {
                    holds |= matches!(self.subsumption(domain, code)?, "equivalent" | "subsumes");
                }
            }
            let description = format!(
                "{} {}",
                if refset {
                    "for concepts in"
                } else {
                    "in the domain"
                },
                self.describe_model_code(domain)?
            );
            if strength == "723598006" && mandatory {
                if !holds {
                    restrictions.push(description);
                }
            } else {
                alternatives.push(description);
                matched |= holds;
            }
        }
        if !matched || !restrictions.is_empty() {
            let mut reasons = vec![];
            if !matched {
                reasons.push(alternatives.join(", or "));
            }
            reasons.extend(restrictions);
            let focus_desc = focus
                .iter()
                .map(|c| self.describe_model_code(c))
                .collect::<Result<Vec<_>>>()?
                .join(" + ");
            return Ok(Some(format!(
                "{PREFIX} does not allow the attribute {name} on {focus_desc} (the attribute is only valid {})",
                reasons.join(", and ")
            )));
        }
        Ok(None)
    }
    fn check_refinement_range(&self, attr: &str, value: &ParsedExpr) -> Result<Option<String>> {
        const PREFIX: &str = "Not a valid expression: The SNOMED CT concept model";
        if let Some(rule) = self.model_rows(RANGE, attr)?.last()
            && let Some(range) = rule.first()
        {
            let value_expr = value.to_expr();
            if self.range_allows(range, &value_expr)? == Some(false) {
                let name = self.describe_model_code(attr)?;
                let description = value_expr
                    .focus
                    .iter()
                    .map(|c| self.describe_model_code(c))
                    .collect::<Result<Vec<_>>>()?
                    .join(" + ");
                return Ok(Some(format!(
                    "{PREFIX} does not allow {description} as the value of the attribute {name} (the value must satisfy \"{range}\")"
                )));
            }
        }
        Ok(None)
    }
    fn check_refinement<'a>(
        &self,
        focus: &[String],
        attr: &'a ParsedAttr,
        domain_checked: &mut HashSet<&'a str>,
    ) -> Result<Option<String>> {
        if let Some(reason) = self.check_concept(&attr.name, true)? {
            return Ok(Some(reason));
        }
        if let Some(reason) = self.check_expression(&attr.value)? {
            return Ok(Some(reason));
        }
        if !domain_checked.contains(attr.name.code.as_str()) {
            if let Some(reason) = self.check_refinement_domain(focus, &attr.name.code)? {
                return Ok(Some(reason));
            }
            domain_checked.insert(attr.name.code.as_str());
        }
        self.check_refinement_range(&attr.name.code, &attr.value)
    }
    /// Validate expression structure, concept references, `|term|` labels, MRCM domain/range,
    /// and cardinality in the exact order of FHIRsmith (`tx/sct/expressions.js` `checkExpression`).
    pub(super) fn check_expression(&self, expr: &ParsedExpr) -> Result<Option<String>> {
        let mut seen_plain_focus: HashSet<&str> = HashSet::new();
        for concept in &expr.focus {
            self.check_control()?;
            if concept.term.is_none() && !seen_plain_focus.insert(concept.code.as_str()) {
                continue;
            }
            if let Some(reason) = self.check_concept(concept, false)? {
                return Ok(Some(reason));
            }
        }
        let mut focus_codes: Vec<String> = Vec::with_capacity(expr.focus.len());
        let mut seen_codes: HashSet<&str> = HashSet::new();
        for c in &expr.focus {
            if seen_codes.insert(c.code.as_str()) {
                focus_codes.push(c.code.clone());
            }
        }
        let mut domain_checked: HashSet<&str> = HashSet::new();
        // Ungrouped refinements first, then explicit relationship groups.
        for (_, group) in expr.groups.iter().filter(|(explicit, _)| !*explicit) {
            for attr in group {
                self.check_control()?;
                if let Some(reason) =
                    self.check_refinement(&focus_codes, attr, &mut domain_checked)?
                {
                    return Ok(Some(reason));
                }
            }
        }
        for (_, group) in expr.groups.iter().filter(|(explicit, _)| *explicit) {
            for attr in group {
                self.check_control()?;
                if let Some(reason) =
                    self.check_refinement(&focus_codes, attr, &mut domain_checked)?
                {
                    return Ok(Some(reason));
                }
            }
        }
        self.check_expression_cardinality(&focus_codes, expr)
    }
    fn check_expression_cardinality(
        &self,
        focus: &[String],
        expr: &ParsedExpr,
    ) -> Result<Option<String>> {
        const PREFIX: &str = "Not a valid expression: The SNOMED CT concept model";
        if !self.refset_has_rows(DOMAIN)? {
            return Ok(None);
        }
        let bump = |map: &mut Vec<(String, usize)>, attr: &str| {
            if let Some((_, count)) = map.iter_mut().find(|(k, _)| k == attr) {
                *count += 1;
            } else {
                map.push((attr.to_owned(), 1));
            }
        };
        let mut rules_cache: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        let mut remaining_ungrouped = vec![];
        let mut self_grouped = vec![];
        for (_, group) in expr.groups.iter().filter(|(explicit, _)| !*explicit) {
            for attr in group {
                self.check_control()?;
                let rules = if let Some(r) = rules_cache.get(&attr.name.code) {
                    r
                } else {
                    let r = self.applicable_domain_rules(focus, &attr.name.code)?;
                    rules_cache.entry(attr.name.code.clone()).or_insert(r)
                };
                let grouped = rules
                    .iter()
                    .any(|rule| rule.get(1).is_some_and(|g| g == "1"));
                if grouped {
                    self_grouped.push(attr.name.code.as_str());
                } else {
                    remaining_ungrouped.push(attr.name.code.as_str());
                }
            }
        }
        let mut total: Vec<(String, usize)> = vec![];
        for attr in remaining_ungrouped {
            bump(&mut total, attr);
        }
        let mut per_group: Vec<Vec<(String, usize)>> = vec![];
        for (_, group) in expr.groups.iter().filter(|(explicit, _)| *explicit) {
            let mut counts = vec![];
            for attr in group {
                bump(&mut counts, &attr.name.code);
                bump(&mut total, &attr.name.code);
            }
            per_group.push(counts);
        }
        for attr in self_grouped {
            let mut counts = vec![];
            bump(&mut counts, attr);
            bump(&mut total, attr);
            per_group.push(counts);
        }
        let limit = |card: &str| {
            card.split_once("..")
                .and_then(|(_, m)| m.parse::<usize>().ok())
                .unwrap_or(usize::MAX)
        };
        let mut limits_cache: HashMap<String, (usize, usize)> = HashMap::new();
        let mut attr_limits = |attr: &str| -> Result<(usize, usize)> {
            if let Some(&v) = limits_cache.get(attr) {
                return Ok(v);
            }
            let rules = if let Some(r) = rules_cache.get(attr) {
                r.clone()
            } else {
                let r = self.applicable_domain_rules(focus, attr)?;
                rules_cache.insert(attr.to_owned(), r.clone());
                r
            };
            let mut max = usize::MAX;
            let mut max_group = usize::MAX;
            for rule in rules {
                if let Some(card) = rule.get(2) {
                    max = max.min(limit(card));
                }
                if let Some(in_group) = rule.get(3) {
                    max_group = max_group.min(limit(in_group));
                }
            }
            limits_cache.insert(attr.to_owned(), (max, max_group));
            Ok((max, max_group))
        };
        for (attr, used) in &total {
            let (max, _) = attr_limits(attr)?;
            if *used > max {
                let name = self.describe_model_code(attr)?;
                return Ok(Some(format!(
                    "{PREFIX} allows the attribute {name} at most {max} time(s) on one concept, but it is used {used} times"
                )));
            }
        }
        for counts in &per_group {
            for (attr, used) in counts {
                let (_, max_group) = attr_limits(attr)?;
                if *used > max_group {
                    let name = self.describe_model_code(attr)?;
                    if max_group == 0 {
                        return Ok(Some(format!(
                            "{PREFIX} does not allow the attribute {name} to appear in a relationship group"
                        )));
                    }
                    return Ok(Some(format!(
                        "{PREFIX} allows the attribute {name} at most {max_group} time(s) in one relationship group, but it is used {used} times"
                    )));
                }
            }
        }
        Ok(None)
    }
}
