//! A recursive-descent parser over the characters of the text, one function per production of
//! the ECL 2.2 brief-syntax ABNF (and the long-syntax spellings of its operators).
//!
//! Nesting (bracketed expression constraints, refinement brackets and groups, attribute values)
//! is limited to [`MAX_DEPTH`] levels and the number of sub expression constraints to
//! [`MAX_TERMS`], as FHIRsmith's ECL parser limits them (tx/sct/ecl.js MAX_ECL_DEPTH,
//! MAX_ECL_TERMS); the text to [`MAX_LENGTH`] bytes. The parser never backtracks over more than
//! a flat list (a concept reference set, a dialect alias, a keyword), so its time is linear in
//! the text but for the scan that tells a bracketed attribute name from a bracketed refinement
//! (linear in the bracket, so at most [`MAX_DEPTH`] times the text).
use crate::ast::*;
use crate::{Error, ErrorKind};

pub const MAX_DEPTH: usize = 100;
pub const MAX_TERMS: usize = 500;
pub const MAX_VALUES: usize = 1000;
pub const MAX_LENGTH: usize = 1 << 16;

type R<T> = Result<T, Error>;

pub(crate) struct Parser<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    depth: usize,
    terms: usize,
}

const FSN: &str = "900000000000003001";
const SYN: &str = "900000000000013009";
const DEF: &str = "900000000000550004";
const PREFERRED: &str = "900000000000548007";
const ACCEPTABLE: &str = "900000000000549004";
const PRIMITIVE: &str = "900000000000074008";
const DEFINED: &str = "900000000000073002";

/// The long-syntax constraint operators.
const LONG_OPS: &[(&str, HierOp)] = &[
    ("descendantOrSelfOf", HierOp::DescendantOrSelfOf),
    ("descendantOf", HierOp::DescendantOf),
    ("childOrSelfOf", HierOp::ChildOrSelfOf),
    ("childOf", HierOp::ChildOf),
    ("ancestorOrSelfOf", HierOp::AncestorOrSelfOf),
    ("ancestorOf", HierOp::AncestorOf),
    ("parentOrSelfOf", HierOp::ParentOrSelfOf),
    ("parentOf", HierOp::ParentOf),
];

pub(crate) fn parse(text: &str) -> R<Expr> {
    if text.len() > MAX_LENGTH {
        return Err(Error {
            kind: ErrorKind::Limit,
            position: 0,
            message: format!("The expression is longer than {MAX_LENGTH} characters"),
        });
    }
    let mut p = Parser {
        s: text,
        b: text.as_bytes(),
        i: 0,
        depth: 0,
        terms: 0,
    };
    p.ws()?;
    if p.i == p.b.len() {
        return Err(p.expected("an expression constraint"));
    }
    let e = p.expression()?;
    p.ws()?;
    if p.i != p.b.len() {
        return Err(p.expected("the end of the expression"));
    }
    Ok(e)
}

/// The compound expression of `items` joined by `op`.
fn compound_of(op: Compound, items: Vec<Expr>) -> Expr {
    match op {
        Compound::And => Expr::And(items),
        Compound::Or => Expr::Or(items),
        Compound::Minus => {
            let mut it = items.into_iter();
            let a = it.next().unwrap();
            Expr::Minus(Box::new(a), Box::new(it.next().unwrap()))
        }
    }
}

/// The focus an expression constraint in brackets is: brackets around a focus alone say
/// nothing.
fn bracketed(e: Expr) -> Focus {
    match e {
        Expr::Sub(s)
            if s.op.is_none()
                && s.filters.is_empty()
                && s.history.is_none()
                && !matches!(s.focus, Focus::MemberOf { .. }) =>
        {
            s.focus
        }
        e => Focus::Nested(Box::new(e)),
    }
}

/// An attribute's comparison (never effective times, which only a member field compares).
fn attribute_comparison(cmp: FieldComparison) -> Comparison {
    match cmp {
        FieldComparison::Expr(o, s) => Comparison::Expr(o, s),
        FieldComparison::Number(o, n) => Comparison::Number(o, n),
        FieldComparison::String(o, t) => Comparison::String(o, t),
        FieldComparison::Boolean(o, b) => Comparison::Boolean(o, b),
        FieldComparison::Time(..) => unreachable!(),
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

impl Parser<'_> {
    // ---- errors and position ----
    fn position(&self, at: usize) -> usize {
        self.s[..at.min(self.s.len())].chars().count()
    }
    fn found(&self) -> String {
        match self.s[self.i..].chars().next() {
            None => "the end of the expression".into(),
            Some(_) => {
                let rest: String = self.s[self.i..].chars().take(12).collect();
                format!("'{rest}'")
            }
        }
    }
    fn expected(&self, what: &str) -> Error {
        Error {
            kind: ErrorKind::Syntax,
            position: self.position(self.i),
            message: format!("expected {what}, found {}", self.found()),
        }
    }
    fn invalid_at(&self, at: usize, message: String) -> Error {
        Error {
            kind: ErrorKind::Syntax,
            position: self.position(at),
            message,
        }
    }
    fn enter(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Error {
                kind: ErrorKind::Limit,
                position: self.position(self.i),
                message: format!("The expression nests more than {MAX_DEPTH} levels deep"),
            });
        }
        Ok(())
    }
    fn leave(&mut self) {
        self.depth -= 1;
    }

    // ---- characters ----
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn peek_at(&self, k: usize) -> Option<u8> {
        self.b.get(self.i + k).copied()
    }
    fn starts(&self, lit: &str) -> bool {
        self.b
            .get(self.i..)
            .is_some_and(|rest| rest.starts_with(lit.as_bytes()))
    }
    fn eat(&mut self, lit: &str) -> bool {
        if self.starts(lit) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, lit: &str) -> R<()> {
        if self.eat(lit) {
            Ok(())
        } else {
            Err(self.expected(&format!("'{lit}'")))
        }
    }
    /// A keyword (ASCII case-insensitive) ending at a word boundary, at the cursor.
    fn at_keyword(&self, kw: &str) -> bool {
        let n = kw.len();
        self.b.len() >= self.i + n
            && self.b[self.i..self.i + n].eq_ignore_ascii_case(kw.as_bytes())
            && !self.b.get(self.i + n).copied().is_some_and(is_word)
    }
    fn eat_keyword(&mut self, kw: &str) -> bool {
        if self.at_keyword(kw) {
            self.i += kw.len();
            true
        } else {
            false
        }
    }
    /// The run of letters, digits and underscores at the cursor.
    fn word(&self) -> &str {
        let Some(rest) = self.b.get(self.i..) else {
            return "";
        };
        let n = rest.iter().take_while(|b| is_word(**b)).count();
        &self.s[self.i..self.i + n]
    }

    /// `ws`: spaces, tabs, line ends and comments
    fn ws(&mut self) -> R<bool> {
        let start = self.i;
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.i += 1,
                Some(b'/') if self.peek_at(1) == Some(b'*') => {
                    let open = self.i;
                    match self.s[self.i + 2..].find("*/") {
                        Some(k) => self.i += 2 + k + 2,
                        None => {
                            return Err(
                                self.invalid_at(open, "unterminated comment: expected '*/'".into())
                            );
                        }
                    }
                }
                _ => return Ok(self.i > start),
            }
        }
    }
    /// `mws`: at least one space, line end or comment
    fn mws(&mut self, after: &str) -> R<()> {
        if self.ws()? {
            Ok(())
        } else {
            Err(self.expected(&format!("whitespace after {after}")))
        }
    }

    // ---- expressions ----
    /// `expressionConstraint` (without its surrounding `ws`)
    ///
    /// (Each production that nests calls itself through a few functions per level, so their
    /// frames are kept small: what a nesting does not pass through is in functions of its
    /// own, as `dotted` and `compound` here. The deepest expression read takes some
    /// [`MAX_DEPTH`] times those frames of stack, unoptimised builds included.)
    fn expression(&mut self) -> R<Expr> {
        self.enter()?;
        let first = self.sub()?;
        let e = self.after_first(first);
        if e.is_ok() {
            self.leave();
        }
        e
    }

    /// The rest of an expression constraint after its first operand: a refinement, dotted
    /// attributes, or the operands of a compound expression, if any.
    fn after_first(&mut self, first: Sub) -> R<Expr> {
        let save = self.i;
        self.ws()?;
        if self.eat(":") {
            self.ws()?;
            let r = self.refinement(false)?;
            return Ok(Expr::Refined(first, Box::new(r)));
        }
        if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
            return self.dotted(first);
        }
        if let Some(op) = self.compound_op()? {
            return self.compound(first, op);
        }
        self.i = save;
        Ok(Expr::Sub(first))
    }

    /// The dotted attributes after the first operand of `expression`.
    fn dotted(&mut self, first: Sub) -> R<Expr> {
        let mut names = vec![];
        loop {
            let save = self.i;
            self.ws()?;
            if self.peek() == Some(b'.') && self.peek_at(1) != Some(b'.') {
                self.i += 1;
                self.ws()?;
                names.push(self.sub()?);
            } else {
                self.i = save;
                break;
            }
        }
        Ok(Expr::Dotted(first, names))
    }

    /// The operands of a compound expression after its first operand and operator `op`.
    fn compound(&mut self, first: Sub, op: Compound) -> R<Expr> {
        let mut items = vec![Expr::Sub(first)];
        let mut current = op;
        loop {
            self.ws()?;
            let operand = self.compound_operand()?;
            // (a refinement after an operand is that operand's, and takes what follows)
            let refined = matches!(operand, Expr::Refined(..));
            items.push(operand);
            if refined {
                break;
            }
            match self.next_compound_op(current)? {
                Some(next) => current = next,
                None => break,
            }
        }
        Ok(compound_of(current, items))
    }

    /// An operand of a compound expression, with the refinement after it if it has one.
    fn compound_operand(&mut self) -> R<Expr> {
        let operand = self.sub()?;
        let save = self.i;
        self.ws()?;
        if self.eat(":") {
            self.ws()?;
            let r = self.refinement(false)?;
            return Ok(Expr::Refined(operand, Box::new(r)));
        }
        self.i = save;
        Ok(Expr::Sub(operand))
    }

    /// The operator after an operand of a compound expression whose operator is `current`:
    /// None (the cursor unmoved) when there is none; an error when it is another operator, or
    /// a second MINUS.
    fn next_compound_op(&mut self, current: Compound) -> R<Option<Compound>> {
        let save = self.i;
        self.ws()?;
        let at = self.i;
        match self.compound_op()? {
            None => {
                self.i = save;
                Ok(None)
            }
            Some(next) if next == current && next != Compound::Minus => Ok(Some(next)),
            Some(_) => Err(self.invalid_at(
                at,
                if current == Compound::Minus {
                    "MINUS takes two operands: put each further operator's operands in brackets"
                        .into()
                } else {
                    "AND, OR and MINUS cannot be mixed without brackets".into()
                },
            )),
        }
    }

    /// `conjunction` / `disjunction` / `exclusion` at the cursor, consumed with the `mws` the
    /// keywords take.
    fn compound_op(&mut self) -> R<Option<Compound>> {
        if self.eat(",") {
            return Ok(Some(Compound::And));
        }
        for (kw, op) in [
            ("AND", Compound::And),
            ("OR", Compound::Or),
            ("MINUS", Compound::Minus),
        ] {
            if self.at_keyword(kw) {
                self.i += kw.len();
                self.mws(kw)?;
                return Ok(Some(op));
            }
        }
        Ok(None)
    }

    /// `subExpressionConstraint`
    fn sub(&mut self) -> R<Sub> {
        self.count_term()?;
        let op = self.constraint_operator()?;
        let focus = if self.member_of()? {
            self.member_of_focus()?
        } else {
            self.focus()?
        };
        let (filters, history) = self.sub_filters()?;
        Ok(Sub {
            op,
            focus,
            filters,
            history,
        })
    }

    /// One more sub expression constraint: an error past [`MAX_TERMS`].
    fn count_term(&mut self) -> R<()> {
        self.terms += 1;
        if self.terms > MAX_TERMS {
            return Err(Error {
                kind: ErrorKind::Limit,
                position: self.position(self.i),
                message: format!("The expression has more than {MAX_TERMS} terms"),
            });
        }
        Ok(())
    }

    /// The focus after `memberOf`: its field selection, target and member filters.
    fn member_of_focus(&mut self) -> R<Focus> {
        self.ws()?;
        let fields = self.member_fields()?;
        let target = self.focus()?;
        let mut filters = vec![];
        loop {
            let save = self.i;
            self.ws()?;
            if self.starts("{{") && self.block_marker() == Some(b'm') {
                filters.push(self.member_block()?);
            } else {
                self.i = save;
                break;
            }
        }
        Ok(Focus::MemberOf {
            fields,
            target: Box::new(target),
            filters,
        })
    }

    /// The field selection `[...]` after `memberOf`, if any, with the `ws` after it.
    fn member_fields(&mut self) -> R<Option<FieldSelection>> {
        if !self.eat("[") {
            return Ok(None);
        }
        self.ws()?;
        let sel = if self.eat("*") {
            FieldSelection::All
        } else {
            let mut names = vec![self.field_name()?];
            loop {
                self.ws()?;
                if !self.eat(",") {
                    break;
                }
                self.ws()?;
                names.push(self.field_name()?);
            }
            FieldSelection::Names(names)
        };
        self.ws()?;
        self.expect("]")?;
        self.ws()?;
        Ok(Some(sel))
    }

    /// The filters and history supplement after the focus of a sub expression constraint.
    fn sub_filters(&mut self) -> R<(Vec<FilterBlock>, Option<History>)> {
        let mut filters = vec![];
        let mut history = None;
        loop {
            let save = self.i;
            self.ws()?;
            if !self.starts("{{") {
                self.i = save;
                break;
            }
            let at = self.i;
            match self.block_marker() {
                Some(b'+') => {
                    history = Some(self.history()?);
                    break;
                }
                Some(b'm') => {
                    return Err(self.invalid_at(
                        at,
                        "a member filter ({{ M ... }}) may only follow a memberOf (^) focus, before any other filter".into(),
                    ));
                }
                Some(b'c') => filters.push(FilterBlock::Concept(self.concept_block()?)),
                Some(b'd') => filters.push(FilterBlock::Description(self.description_block(true)?)),
                _ => filters.push(FilterBlock::Description(self.description_block(false)?)),
            }
        }
        Ok((filters, history))
    }

    /// What a `{{` block at the cursor is: `+`, `m`, `c`, `d` (the marker letter, lower case) or
    /// None (a description filter without its marker). A marker letter followed by a letter
    /// is a marker only when the word it begins is not a filter keyword.
    fn block_marker(&mut self) -> Option<u8> {
        let save = self.i;
        self.i += 2;
        let found = self.ws().ok().and_then(|_| {
            let c = self.peek()?;
            if c == b'+' {
                return Some(b'+');
            }
            let c = c.to_ascii_lowercase();
            if !matches!(c, b'm' | b'c' | b'd') {
                return None;
            }
            match self.peek_at(1) {
                Some(n) if n.is_ascii_alphabetic() => {
                    let w = self.word().to_ascii_lowercase();
                    let keyword = [
                        "term",
                        "language",
                        "typeid",
                        "type",
                        "dialectid",
                        "dialect",
                        "moduleid",
                        "effectivetime",
                        "active",
                        "id",
                        "definitionstatusid",
                        "definitionstatus",
                    ]
                    .contains(&w.as_str());
                    (!keyword).then_some(c)
                }
                _ => Some(c),
            }
        });
        self.i = save;
        found
    }

    fn constraint_operator(&mut self) -> R<Option<HierOp>> {
        let brief = [
            ("<<!", HierOp::ChildOrSelfOf),
            ("<<", HierOp::DescendantOrSelfOf),
            ("<!", HierOp::ChildOf),
            ("<", HierOp::DescendantOf),
            (">>!", HierOp::ParentOrSelfOf),
            (">>", HierOp::AncestorOrSelfOf),
            (">!", HierOp::ParentOf),
            (">", HierOp::AncestorOf),
            ("!!>", HierOp::Top),
            ("!!<", HierOp::Bottom),
        ];
        for (lit, op) in brief {
            if self.eat(lit) {
                self.ws()?;
                return Ok(Some(op));
            }
        }
        for (kw, op) in LONG_OPS {
            if self.at_keyword(kw) {
                self.i += kw.len();
                self.mws(kw)?;
                return Ok(Some(*op));
            }
        }
        Ok(None)
    }

    fn member_of(&mut self) -> R<bool> {
        if self.eat("^") {
            return Ok(true);
        }
        if self.at_keyword("memberOf") {
            self.i += "memberOf".len();
            self.mws("memberOf")?;
            return Ok(true);
        }
        Ok(false)
    }

    /// `eclFocusConcept` or a bracketed expression constraint
    fn focus(&mut self) -> R<Focus> {
        if self.peek() == Some(b'(') {
            return self.bracketed_focus();
        }
        self.plain_focus()
    }

    /// A bracketed expression constraint as a focus
    fn bracketed_focus(&mut self) -> R<Focus> {
        self.i += 1;
        self.ws()?;
        let e = self.expression()?;
        self.ws()?;
        self.expect(")")?;
        Ok(bracketed(e))
    }

    /// `eclFocusConcept` (not a bracket)
    fn plain_focus(&mut self) -> R<Focus> {
        match self.peek() {
            Some(b'*') => {
                self.i += 1;
                Ok(Focus::Wildcard)
            }
            Some(b'0'..=b'9') => Ok(Focus::Concept(self.concept_reference()?)),
            Some(b'"') => {
                let alt = self.quoted_alt()?;
                self.optional_term()?;
                Ok(Focus::Alt(alt))
            }
            Some(c) if c.is_ascii_alphabetic() => {
                if self.at_keyword("ANY") {
                    self.i += 3;
                    return Ok(Focus::Wildcard);
                }
                let alt = self.alt()?;
                self.optional_term()?;
                Ok(Focus::Alt(alt))
            }
            _ => {
                Err(self
                    .expected("a concept id, '*', '(' or an alternate identifier (scheme#code)"))
            }
        }
    }

    /// `sctId`: 6 to 18 digits, the first not 0
    fn sctid(&mut self) -> R<String> {
        let start = self.i;
        let n = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if n == 0 {
            return Err(self.expected("a concept id"));
        }
        let id = &self.s[start..start + n];
        if !(6..=18).contains(&n) || id.starts_with('0') {
            return Err(self.invalid_at(
                start,
                format!(
                    "'{id}' is not a SNOMED CT identifier: expected 6 to 18 digits, the first not 0"
                ),
            ));
        }
        self.i += n;
        Ok(id.to_owned())
    }

    /// `eclConceptReference`: an id and the term written after it, if any (read, not kept)
    fn concept_reference(&mut self) -> R<String> {
        let id = self.sctid()?;
        self.optional_term()?;
        Ok(id)
    }

    fn optional_term(&mut self) -> R<()> {
        let save = self.i;
        self.ws()?;
        if !self.eat("|") {
            self.i = save;
            return Ok(());
        }
        let open = self.i - 1;
        match self.s[self.i..].find('|') {
            Some(k) => {
                if self.s[self.i..self.i + k].trim().is_empty() {
                    return Err(
                        self.invalid_at(open, "a term between '|' must not be empty".into())
                    );
                }
                self.i += k + 1;
                Ok(())
            }
            None => Err(self.invalid_at(open, "unterminated term: expected '|'".into())),
        }
    }

    /// `altIdentifierSchemeAlias "#" altIdentifierCodeWithoutQuotes`
    fn alt(&mut self) -> R<AltId> {
        let start = self.i;
        let n = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count();
        let scheme = self.s[start..start + n].to_owned();
        self.i += n;
        if !self.eat("#") {
            self.i = start;
            return Err(
                self.expected("a concept id, '*', '(' or an alternate identifier (scheme#code)")
            );
        }
        let code_start = self.i;
        let mut k = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
            .count();
        // (a code does not end with '.': that is the dot of a dotted attribute)
        while k > 0 && self.b[code_start + k - 1] == b'.' {
            k -= 1;
        }
        if k == 0 {
            return Err(self.expected(&format!("a code after {scheme}#")));
        }
        self.i += k;
        Ok(AltId {
            scheme,
            code: self.s[code_start..code_start + k].to_owned(),
        })
    }

    /// `QM altIdentifierSchemeAlias "#" altIdentifierCodeWithinQuotes QM`
    fn quoted_alt(&mut self) -> R<AltId> {
        let open = self.i;
        let text = self.quoted()?;
        let Some((scheme, code)) = text.split_once('#') else {
            return Err(self.invalid_at(
                open,
                "a quoted focus must be an alternate identifier (\"scheme#code\")".into(),
            ));
        };
        if scheme.is_empty() || code.is_empty() {
            return Err(self.invalid_at(
                open,
                "an alternate identifier needs a scheme and a code".into(),
            ));
        }
        Ok(AltId {
            scheme: scheme.into(),
            code: code.into(),
        })
    }

    /// A string between double quotes, `\"` and `\\` unescaped.
    fn quoted(&mut self) -> R<String> {
        let open = self.i;
        self.expect("\"")?;
        let mut out = String::new();
        let mut chars = self.s[self.i..].char_indices();
        while let Some((k, c)) = chars.next() {
            match c {
                '"' => {
                    self.i += k + 1;
                    return Ok(out);
                }
                '\\' => match chars.next() {
                    Some((_, e @ ('"' | '\\'))) => out.push(e),
                    Some((_, e)) => {
                        out.push('\\');
                        out.push(e)
                    }
                    None => break,
                },
                c => out.push(c),
            }
        }
        Err(self.invalid_at(open, "unterminated string: expected '\"'".into()))
    }

    // ---- refinements ----
    /// `eclRefinement` (`in_group`: `eclAttributeSet`, inside `{ }`), one level of AND/OR
    fn refinement(&mut self, in_group: bool) -> R<Refinement> {
        let mut items = vec![self.sub_refinement(in_group)?];
        let mut or = None;
        while let Some(next_or) = self.refinement_operator(or)? {
            or = Some(next_or);
            items.push(self.sub_refinement(in_group)?);
        }
        Ok(match (items.len(), or) {
            (1, _) => items.pop().unwrap(),
            (_, Some(true)) => Refinement::Or(items),
            _ => Refinement::And(items),
        })
    }

    /// The conjunction or disjunction between two sub refinements at the cursor, with the
    /// `ws` after it: Some(true) for OR, Some(false) for AND, None (the cursor unmoved) when
    /// there is none; an error when it is not the one before it (`or`).
    fn refinement_operator(&mut self, or: Option<bool>) -> R<Option<bool>> {
        let save = self.i;
        self.ws()?;
        let at = self.i;
        let next_or = if self.eat(",") {
            false
        } else if self.at_keyword("AND") {
            self.i += 3;
            self.mws("AND")?;
            false
        } else if self.at_keyword("OR") {
            self.i += 2;
            self.mws("OR")?;
            true
        } else {
            self.i = save;
            return Ok(None);
        };
        if or.is_some_and(|o| o != next_or) {
            return Err(self.invalid_at(
                at,
                "AND and OR cannot be mixed in a refinement without brackets".into(),
            ));
        }
        self.ws()?;
        Ok(Some(next_or))
    }

    fn sub_refinement(&mut self, in_group: bool) -> R<Refinement> {
        if self.peek() == Some(b'(') && !self.bracket_is_attribute_name() {
            return self.bracketed_refinement(in_group);
        }
        let card = self.cardinality()?;
        if self.peek() == Some(b'{') {
            return self.attribute_group(in_group, card);
        }
        Ok(Refinement::Attr(
            self.attribute(card.unwrap_or(Card::DEFAULT))?,
        ))
    }

    /// A refinement in brackets
    fn bracketed_refinement(&mut self, in_group: bool) -> R<Refinement> {
        self.enter()?;
        self.i += 1;
        self.ws()?;
        let r = self.refinement(in_group)?;
        self.ws()?;
        self.expect(")")?;
        self.leave();
        Ok(r)
    }

    /// `eclAttributeGroup` after its cardinality
    fn attribute_group(&mut self, in_group: bool, card: Option<Card>) -> R<Refinement> {
        if in_group {
            return Err(self.expected("an attribute (attribute groups do not nest)"));
        }
        self.enter()?;
        self.i += 1;
        self.ws()?;
        let r = self.refinement(true)?;
        self.ws()?;
        self.expect("}")?;
        self.leave();
        Ok(Refinement::Group(
            card.unwrap_or(Card::DEFAULT),
            Box::new(r),
        ))
    }

    /// Whether the bracket at the cursor holds an attribute name: what follows its matching
    /// `)` is a comparison operator.
    fn bracket_is_attribute_name(&self) -> bool {
        let mut k = self.i;
        let mut level = 0usize;
        while k < self.b.len() {
            match self.b[k] {
                b'(' => level += 1,
                b')' => {
                    level -= 1;
                    if level == 0 {
                        k += 1;
                        break;
                    }
                }
                b'|' => {
                    if let Some(n) = self.s[k + 1..].find('|') {
                        k += n + 1;
                    }
                }
                b'"' => {
                    k += 1;
                    while k < self.b.len() && self.b[k] != b'"' {
                        if self.b[k] == b'\\' {
                            k += 1;
                        }
                        if k < self.b.len() {
                            k += 1;
                        }
                    }
                    if k >= self.b.len() {
                        break;
                    }
                }
                b'/' if self.b.get(k + 1) == Some(&b'*') => {
                    if let Some(n) = self.s[k + 2..].find("*/") {
                        k += n + 3;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        let mut p = Parser {
            s: self.s,
            b: self.b,
            i: k.min(self.b.len()),
            depth: 0,
            terms: 0,
        };
        if p.ws().is_err() {
            return false;
        }
        // (filters of the bracketed name: `{{ ... }}` blocks)
        while p.starts("{{") {
            let mut depth = 0usize;
            while p.i < p.b.len() {
                match p.b[p.i] {
                    b'"' => {
                        p.i += 1;
                        while p.i < p.b.len() && p.b[p.i] != b'"' {
                            if p.b[p.i] == b'\\' {
                                p.i += 1;
                            }
                            if p.i < p.b.len() {
                                p.i += 1;
                            }
                        }
                        if p.i >= p.b.len() {
                            return false;
                        }
                    }
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            p.i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                p.i += 1;
            }
            if depth != 0 || p.ws().is_err() {
                return false;
            }
        }
        matches!(p.peek(), Some(b'=' | b'<' | b'>'))
            || p.starts("!=")
            || (p.at_keyword("NOT") && {
                p.i += 3;
                p.ws().is_ok() && p.peek() == Some(b'=')
            })
    }

    /// `"[" cardinality "]"`, followed by its `ws`
    fn cardinality(&mut self) -> R<Option<Card>> {
        if !self.eat("[") {
            return Ok(None);
        }
        self.ws()?;
        let min = self.non_negative()?;
        self.ws()?;
        self.expect("..")?;
        self.ws()?;
        let max = if self.eat("*") || self.eat_keyword("many") {
            None
        } else {
            Some(self.non_negative()?)
        };
        self.ws()?;
        self.expect("]")?;
        if max.is_some_and(|m| m < min) {
            return Err(self.invalid_at(
                self.i - 1,
                format!("the cardinality's maximum is less than its minimum {min}"),
            ));
        }
        self.ws()?;
        Ok(Some(Card { min, max }))
    }

    /// `nonNegativeIntegerValue`
    fn non_negative(&mut self) -> R<u64> {
        let n = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if n == 0 {
            return Err(self.expected("a number"));
        }
        let t = &self.s[self.i..self.i + n];
        if n > 1 && t.starts_with('0') {
            return Err(self.expected("a number without leading zeros"));
        }
        let v = t
            .parse()
            .map_err(|_| self.invalid_at(self.i, format!("the number {t} is too large")))?;
        self.i += n;
        Ok(v)
    }

    /// `eclAttribute` after its cardinality
    /// `eclAttribute` after its cardinality (boxed as `Refinement::Attr` holds it)
    fn attribute(&mut self, card: Card) -> R<Box<Attribute>> {
        let reverse = self.reverse_flag()?;
        let name = self.sub()?;
        let cmp = self.attribute_value()?;
        Ok(Box::new(Attribute {
            card,
            reverse,
            name,
            cmp,
        }))
    }

    /// The comparison operator and value of an attribute, after its name.
    fn attribute_value(&mut self) -> R<Comparison> {
        self.ws()?;
        let op = self.comparison_operator()?;
        self.ws()?;
        Ok(attribute_comparison(
            self.comparison_value(op, "an attribute")?,
        ))
    }

    /// `reverseFlag` and its `ws`, if there is one
    fn reverse_flag(&mut self) -> R<bool> {
        Ok(if self.at_keyword("reverseOf") {
            self.i += "reverseOf".len();
            self.mws("reverseOf")?;
            true
        } else if matches!(self.peek(), Some(b'R' | b'r'))
            && !self
                .peek_at(1)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'#'))
        {
            self.i += 1;
            self.ws()?;
            true
        } else {
            false
        })
    }

    fn comparison_operator(&mut self) -> R<CmpOp> {
        for (lit, op) in [
            ("!=", CmpOp::Ne),
            ("<>", CmpOp::Ne),
            ("<=", CmpOp::Le),
            (">=", CmpOp::Ge),
            ("=", CmpOp::Eq),
            ("<", CmpOp::Lt),
            (">", CmpOp::Gt),
        ] {
            if self.eat(lit) {
                return Ok(op);
            }
        }
        if self.at_keyword("NOT") {
            let save = self.i;
            self.i += 3;
            self.ws()?;
            if self.eat("=") {
                return Ok(CmpOp::Ne);
            }
            self.i = save;
        }
        Err(self.expected("a comparison operator (=, !=, <, <=, >, >=)"))
    }

    fn eq_only(&self, op: CmpOp, at: usize, what: &str) -> R<EqOp> {
        match op {
            CmpOp::Eq => Ok(EqOp::Eq),
            CmpOp::Ne => Ok(EqOp::Ne),
            _ => Err(self.invalid_at(
                at,
                format!("{what} is compared with = or != only, not {}", op.text()),
            )),
        }
    }

    /// The value compared after an operator: an expression, `#number`, search terms,
    /// `true`/`false`, or (`time`: a member field) effective times.
    fn comparison_value(&mut self, op: CmpOp, what: &str) -> R<FieldComparison> {
        self.comparison_value_of(op, what, false)
    }

    fn comparison_value_of(&mut self, op: CmpOp, what: &str, time: bool) -> R<FieldComparison> {
        let at = self.i;
        if let Some(value) = self.literal_value(op, what, time)? {
            return Ok(value);
        }
        let eq = self.eq_only_with(op, at, what, "an expression")?;
        Ok(FieldComparison::Expr(eq, self.sub()?))
    }

    /// `eq_only` of `what` compared `with` something.
    fn eq_only_with(&self, op: CmpOp, at: usize, what: &str, with: &str) -> R<EqOp> {
        self.eq_only(op, at, &format!("{what} with {with}"))
    }

    /// The value compared after an operator when it is not an expression: `#number`, search
    /// terms, `true`/`false`, or (`time`: a member field) effective times; None (the cursor
    /// unmoved) when it is an expression.
    fn literal_value(&mut self, op: CmpOp, what: &str, time: bool) -> R<Option<FieldComparison>> {
        let at = self.i;
        if self.eat("#") {
            return Ok(Some(FieldComparison::Number(op, self.numeric()?)));
        }
        if self.at_search_terms() {
            if time && !matches!(op, CmpOp::Eq | CmpOp::Ne) {
                return Ok(Some(FieldComparison::Time(op, self.time_values()?)));
            }
            let eq = self.eq_only_with(op, at, what, "a string")?;
            return Ok(Some(FieldComparison::String(eq, self.search_terms(true)?)));
        }
        if time && self.peek() == Some(b'(') && !matches!(op, CmpOp::Eq | CmpOp::Ne) {
            return Ok(Some(FieldComparison::Time(op, self.time_values()?)));
        }
        for (kw, v) in [("true", true), ("false", false)] {
            if self.at_keyword(kw) {
                self.i += kw.len();
                let eq = self.eq_only_with(op, at, what, "a boolean")?;
                return Ok(Some(FieldComparison::Boolean(eq, v)));
            }
        }
        Ok(None)
    }

    /// `numericValue` after `#`
    fn numeric(&mut self) -> R<String> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let int = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        if int == 0 || (int > 1 && self.b[self.i] == b'0') {
            self.i = start;
            return Err(self
                .expected("a number after '#' (an integer without leading zeros, or a decimal)"));
        }
        self.i += int;
        if self.peek() == Some(b'.') && self.peek_at(1).is_some_and(|b| b.is_ascii_digit()) {
            self.i += 1;
            self.i += self.b[self.i..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
        }
        // (a `+` sign says nothing)
        Ok(self.s[start..self.i].trim_start_matches('+').to_owned())
    }

    /// Whether `typedSearchTerm` / `typedSearchTermSet` starts at the cursor.
    fn at_search_terms(&self) -> bool {
        if self.peek() == Some(b'"') || self.at_typed_prefix() {
            return true;
        }
        if self.peek() != Some(b'(') {
            return false;
        }
        let mut p = Parser {
            s: self.s,
            b: self.b,
            i: self.i + 1,
            depth: 0,
            terms: 0,
        };
        p.ws().is_ok() && (p.peek() == Some(b'"') || p.at_typed_prefix())
    }

    fn at_typed_prefix(&self) -> bool {
        let mut p = Parser {
            s: self.s,
            b: self.b,
            i: self.i,
            depth: 0,
            terms: 0,
        };
        (p.eat_keyword("match") || p.eat_keyword("wild"))
            && p.ws().is_ok()
            && p.peek() == Some(b':')
    }

    /// `typedSearchTerm / typedSearchTermSet` (or concrete/member `stringValue` when `allow_empty`)
    fn search_terms(&mut self, allow_empty: bool) -> R<Vec<SearchTerm>> {
        if self.eat("(") {
            self.ws()?;
            let mut out = vec![self.search_term(allow_empty)?];
            loop {
                let ws = self.ws()?;
                if self.eat(")") {
                    break;
                }
                if !ws {
                    return Err(self.expected("whitespace or ')'"));
                }
                if out.len() >= MAX_VALUES {
                    return Err(Error {
                        kind: ErrorKind::Limit,
                        position: self.position(self.i),
                        message: format!("The value set has more than {MAX_VALUES} values"),
                    });
                }
                out.push(self.search_term(allow_empty)?);
            }
            Ok(out)
        } else {
            Ok(vec![self.search_term(allow_empty)?])
        }
    }

    fn search_term(&mut self, allow_empty: bool) -> R<SearchTerm> {
        let wild = if self.eat_keyword("wild") {
            self.ws()?;
            self.expect(":")?;
            self.ws()?;
            true
        } else {
            if self.eat_keyword("match") {
                self.ws()?;
                self.expect(":")?;
                self.ws()?;
            }
            false
        };
        let open = self.i;
        if wild {
            // (`\*` and `\\` stay escaped: they are a literal star and backslash)
            self.expect("\"")?;
            let mut out = String::new();
            let mut chars = self.s[self.i..].char_indices();
            while let Some((k, c)) = chars.next() {
                match c {
                    '"' => {
                        self.i += k + 1;
                        if !allow_empty && out.is_empty() {
                            return Err(self
                                .invalid_at(open, "a wild: search term must not be empty".into()));
                        }
                        return Ok(SearchTerm::Wild(out));
                    }
                    '\\' => match chars.next() {
                        Some((_, '"')) => out.push('"'),
                        Some((_, e)) => {
                            out.push('\\');
                            out.push(e)
                        }
                        None => break,
                    },
                    c => out.push(c),
                }
            }
            return Err(self.invalid_at(open, "unterminated string: expected '\"'".into()));
        }
        let text = self.quoted()?;
        if allow_empty {
            return Ok(SearchTerm::Match(text));
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return Err(self.invalid_at(open, "a search term must not be empty".into()));
        }
        Ok(SearchTerm::Match(words.join(" ")))
    }

    // ---- filters ----
    /// `{{` and, when `marker` is given, its marker letter (which `block_marker` found).
    fn block_open(&mut self, marker: Option<u8>) -> R<()> {
        self.expect("{{")?;
        self.ws()?;
        if let Some(m) = marker {
            if self.peek().map(|c| c.to_ascii_lowercase()) != Some(m) {
                return Err(self.expected(&format!("'{}'", m.to_ascii_uppercase() as char)));
            }
            self.i += 1;
            self.ws()?;
        }
        Ok(())
    }

    fn block_close(&mut self) -> R<bool> {
        self.ws()?;
        if self.eat("}}") {
            return Ok(true);
        }
        if self.eat(",") {
            self.ws()?;
            return Ok(false);
        }
        Err(self.expected("',' or '}}'"))
    }

    /// A filter keyword and its operator: (keyword, lower case; operator).
    fn filter_key(&mut self, what: &str) -> R<(String, usize, CmpOp)> {
        let at = self.i;
        let w = self.word().to_ascii_lowercase();
        if w.is_empty() || !w.bytes().next().unwrap().is_ascii_alphabetic() {
            return Err(self.expected(what));
        }
        self.i += w.len();
        self.ws()?;
        let op = self.comparison_operator()?;
        self.ws()?;
        Ok((w, at, op))
    }

    fn description_block(&mut self, marked: bool) -> R<Vec<DescFilter>> {
        self.block_open(marked.then_some(b'd'))?;
        let mut out = vec![];
        loop {
            let (key, at, op) = self.filter_key(
                "term, language, typeId, type, dialectId, dialect, moduleId, effectiveTime, active or id",
            )?;
            let eq = |p: &Self| p.eq_only(op, at, &format!("{key} in a description filter"));
            out.push(match key.as_str() {
                "term" => {
                    let e = eq(self)?;
                    if !self.at_search_terms() {
                        return Err(self.expected("a search term (\"...\", match:\"...\" or wild:\"...\")"));
                    }
                    DescFilter::Term(e, self.search_terms(false)?)
                }
                "language" => {
                    let e = eq(self)?;
                    DescFilter::Language(e, self.token_set(|p| p.language_code())?)
                }
                "typeid" => {
                    let e = eq(self)?;
                    DescFilter::TypeId(e, self.id_set()?)
                }
                "type" => {
                    let e = eq(self)?;
                    DescFilter::TypeId(
                        e,
                        IdSet::Ids(self.token_set(|p| {
                            p.token(&[("syn", SYN), ("fsn", FSN), ("def", DEF)], "syn, fsn or def")
                        })?),
                    )
                }
                "dialectid" | "dialect" => {
                    let e = eq(self)?;
                    let by_id = key == "dialectid";
                    let mut dialects = self.dialects(by_id)?;
                    let save = self.i;
                    self.ws()?;
                    if self.peek() == Some(b'(') {
                        let acc = self.acceptability()?;
                        for d in &mut dialects {
                            if d.acceptability.is_none() {
                                d.acceptability = Some(acc.clone());
                            }
                        }
                    } else {
                        self.i = save;
                    }
                    DescFilter::Dialect(e, dialects)
                }
                "moduleid" => {
                    let e = eq(self)?;
                    DescFilter::Module(e, self.id_set()?)
                }
                "effectivetime" => DescFilter::EffectiveTime(op, self.time_values()?),
                "active" => {
                    let e = eq(self)?;
                    DescFilter::Active(self.active_value()? == (e == EqOp::Eq))
                }
                "id" => {
                    let e = eq(self)?;
                    DescFilter::Id(e, self.token_set(|p| p.sctid())?)
                }
                _ => {
                    return Err(self.invalid_at(
                        at,
                        format!("unknown description filter '{key}': expected term, language, typeId, type, dialectId, dialect, moduleId, effectiveTime, active or id"),
                    ));
                }
            });
            if self.block_close()? {
                return Ok(out);
            }
        }
    }

    fn concept_block(&mut self) -> R<Vec<ConceptFilter>> {
        self.block_open(Some(b'c'))?;
        let mut out = vec![];
        loop {
            let (key, at, op) = self.filter_key(
                "definitionStatusId, definitionStatus, moduleId, effectiveTime or active",
            )?;
            let eq = |p: &Self| p.eq_only(op, at, &format!("{key} in a concept filter"));
            out.push(match key.as_str() {
                "definitionstatusid" => {
                    let e = eq(self)?;
                    ConceptFilter::DefinitionStatusId(e, self.id_set()?)
                }
                "definitionstatus" => {
                    let e = eq(self)?;
                    ConceptFilter::DefinitionStatusId(
                        e,
                        IdSet::Ids(self.token_set(|p| {
                            p.token(
                                &[("primitive", PRIMITIVE), ("defined", DEFINED)],
                                "primitive or defined",
                            )
                        })?),
                    )
                }
                "moduleid" => {
                    let e = eq(self)?;
                    ConceptFilter::Module(e, self.id_set()?)
                }
                "effectivetime" => ConceptFilter::EffectiveTime(op, self.time_values()?),
                "active" => {
                    let e = eq(self)?;
                    ConceptFilter::Active(self.active_value()? == (e == EqOp::Eq))
                }
                _ => {
                    return Err(self.invalid_at(
                        at,
                        format!("unknown concept filter '{key}': expected definitionStatusId, definitionStatus, moduleId, effectiveTime or active"),
                    ));
                }
            });
            if self.block_close()? {
                return Ok(out);
            }
        }
    }

    fn member_block(&mut self) -> R<Vec<MemberFilter>> {
        self.block_open(Some(b'm'))?;
        let mut out = vec![];
        loop {
            let at = self.i;
            let name = self.field_name()?;
            self.ws()?;
            let op = self.comparison_operator()?;
            self.ws()?;
            let lower = name.to_ascii_lowercase();
            let eq = |p: &Self| p.eq_only(op, at, &format!("{name} in a member filter"));
            out.push(match lower.as_str() {
                "moduleid" => {
                    let e = eq(self)?;
                    MemberFilter::Module(e, self.id_set()?)
                }
                "effectivetime" => MemberFilter::EffectiveTime(op, self.time_values()?),
                "active" => {
                    let e = eq(self)?;
                    MemberFilter::Active(self.active_value()? == (e == EqOp::Eq))
                }
                _ => {
                    MemberFilter::Field(name, self.comparison_value_of(op, "a member field", true)?)
                }
            });
            if self.block_close()? {
                return Ok(out);
            }
        }
    }

    fn history(&mut self) -> R<History> {
        self.expect("{{")?;
        self.ws()?;
        self.expect("+")?;
        self.ws()?;
        if !self.starts_keyword_prefix("HISTORY") {
            return Err(self.expected("HISTORY, HISTORY-MIN, HISTORY-MOD or HISTORY-MAX"));
        }
        self.i += "HISTORY".len();
        let h = if self.eat("-") {
            if self.eat_keyword("MIN") {
                History::Min
            } else if self.eat_keyword("MOD") {
                History::Mod
            } else if self.eat_keyword("MAX") {
                History::Max
            } else {
                return Err(self.expected("MIN, MOD or MAX after HISTORY-"));
            }
        } else {
            if self.peek().is_some_and(is_word) {
                return Err(self.expected("HISTORY, HISTORY-MIN, HISTORY-MOD or HISTORY-MAX"));
            }
            let save = self.i;
            self.ws()?;
            if self.eat("(") {
                self.enter()?;
                self.ws()?;
                let e = self.expression()?;
                self.ws()?;
                self.expect(")")?;
                self.leave();
                History::Subset(Box::new(e))
            } else {
                self.i = save;
                // (`HISTORY` alone is `HISTORY-MAX`)
                History::Max
            }
        };
        self.ws()?;
        self.expect("}}")?;
        Ok(h)
    }

    fn starts_keyword_prefix(&self, kw: &str) -> bool {
        self.b.len() >= self.i + kw.len()
            && self.b[self.i..self.i + kw.len()].eq_ignore_ascii_case(kw.as_bytes())
    }

    /// `refsetFieldName`: letters
    fn field_name(&mut self) -> R<String> {
        let n = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_alphabetic())
            .count();
        if n == 0 {
            return Err(self.expected("a reference set field name"));
        }
        let name = self.s[self.i..self.i + n].to_owned();
        self.i += n;
        Ok(name)
    }

    /// One value or `( value value ... )`.
    fn token_set(&mut self, mut one: impl FnMut(&mut Self) -> R<String>) -> R<Vec<String>> {
        if self.eat("(") {
            self.ws()?;
            let mut out = vec![one(self)?];
            loop {
                let ws = self.ws()?;
                if self.eat(")") {
                    return Ok(out);
                }
                if !ws {
                    return Err(self.expected("whitespace or ')'"));
                }
                out.push(one(self)?);
            }
        }
        Ok(vec![one(self)?])
    }

    fn token(&mut self, choices: &[(&str, &str)], what: &str) -> R<String> {
        for (kw, id) in choices {
            if self.eat_keyword(kw) {
                return Ok((*id).to_owned());
            }
        }
        Err(self.expected(what))
    }

    /// `languageCode`: two letters
    fn language_code(&mut self) -> R<String> {
        let w = self.word();
        if w.len() == 2 && w.bytes().all(|b| b.is_ascii_alphabetic()) {
            let w = w.to_ascii_lowercase();
            self.i += 2;
            Ok(w)
        } else {
            Err(self.expected("a two-letter language code"))
        }
    }

    fn active_value(&mut self) -> R<bool> {
        for (kw, v) in [("true", true), ("false", false), ("1", true), ("0", false)] {
            if self.eat_keyword(kw) {
                return Ok(v);
            }
        }
        Err(self.expected("true, false, 1 or 0"))
    }

    /// `timeValue / timeValueSet`: YYYYMMDD in quotes (or `""`)
    fn time_values(&mut self) -> R<Vec<String>> {
        let mut count = 0usize;
        self.token_set(|p| {
            if count >= MAX_VALUES {
                return Err(Error {
                    kind: ErrorKind::Limit,
                    position: p.position(p.i),
                    message: format!("The value set has more than {MAX_VALUES} values"),
                });
            }
            count += 1;
            let at = p.i;
            let v = p.quoted()?;
            if !(v.is_empty() || (v.len() == 8 && v.bytes().all(|b| b.is_ascii_digit()))) {
                return Err(p.invalid_at(
                    at,
                    format!("invalid effectiveTime \"{v}\": expected \"YYYYMMDD\""),
                ));
            }
            Ok(v)
        })
    }

    /// `subExpressionConstraint / eclConceptReferenceSet`
    fn id_set(&mut self) -> R<IdSet> {
        if self.peek() == Some(b'(') {
            let save = self.i;
            if let Ok(ids) = self.reference_set() {
                return Ok(IdSet::Ids(ids));
            }
            self.i = save;
        }
        let s = self.sub()?;
        Ok(match s.focus {
            Focus::Concept(id) if s.op.is_none() && s.filters.is_empty() && s.history.is_none() => {
                IdSet::Ids(vec![id])
            }
            _ => IdSet::Sub(Box::new(s)),
        })
    }

    /// `eclConceptReferenceSet`: `( ref ref ... )`
    fn reference_set(&mut self) -> R<Vec<String>> {
        self.expect("(")?;
        self.ws()?;
        let mut out = vec![self.concept_reference()?];
        loop {
            let ws = self.ws()?;
            if self.eat(")") {
                return Ok(out);
            }
            if !ws {
                return Err(self.expected("whitespace or ')'"));
            }
            out.push(self.concept_reference()?);
        }
    }

    fn dialects(&mut self, by_id: bool) -> R<Vec<Dialect>> {
        let one = |p: &mut Self| -> R<Dialect> {
            let target = if by_id {
                DialectTarget::Id(p.concept_reference()?)
            } else {
                DialectTarget::Alias(p.dialect_alias()?)
            };
            let save = p.i;
            p.ws()?;
            let acceptability = if p.peek() == Some(b'(') && p.at_acceptability() {
                Some(p.acceptability()?)
            } else {
                p.i = save;
                None
            };
            Ok(Dialect {
                target,
                acceptability,
            })
        };
        if self.peek() == Some(b'(') {
            let save = self.i;
            let attempt = (|| -> R<Vec<Dialect>> {
                self.i += 1;
                self.ws()?;
                let mut out = vec![one(self)?];
                loop {
                    let ws = self.ws()?;
                    if self.eat(")") {
                        return Ok(out);
                    }
                    if !ws {
                        return Err(self.expected("whitespace or ')'"));
                    }
                    out.push(one(self)?);
                }
            })();
            match attempt {
                Ok(v) => return Ok(v),
                Err(e) if !by_id => return Err(e),
                Err(_) => self.i = save,
            }
        }
        if by_id && self.peek().is_some_and(|b| !b.is_ascii_digit()) {
            let s = self.sub()?;
            let save = self.i;
            self.ws()?;
            let acceptability = if self.peek() == Some(b'(') && self.at_acceptability() {
                Some(self.acceptability()?)
            } else {
                self.i = save;
                None
            };
            return Ok(vec![Dialect {
                target: DialectTarget::Sub(Box::new(s)),
                acceptability,
            }]);
        }
        Ok(vec![one(self)?])
    }

    /// Whether the bracket at the cursor is an acceptability set (not a dialect set).
    fn at_acceptability(&self) -> bool {
        let mut p = Parser {
            s: self.s,
            b: self.b,
            i: self.i + 1,
            depth: 0,
            terms: 0,
        };
        p.ws().is_ok()
            && (p.at_keyword("prefer")
                || p.at_keyword("preferred")
                || p.at_keyword("accept")
                || p.at_keyword("acceptable")
                || p.peek().is_some_and(|b| b.is_ascii_digit()))
    }

    /// `dialectAlias`: a letter, then letters, digits and dashes
    fn dialect_alias(&mut self) -> R<String> {
        let n = self.b[self.i..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count();
        if n == 0 || !self.b[self.i].is_ascii_alphabetic() {
            return Err(self.expected("a dialect alias such as en-us or en-gb"));
        }
        let a = self.s[self.i..self.i + n].to_ascii_lowercase();
        self.i += n;
        Ok(a)
    }

    /// `acceptabilitySet`: `( prefer preferred accept acceptable )` or `( id id )`
    fn acceptability(&mut self) -> R<Acceptability> {
        self.expect("(")?;
        self.ws()?;
        let one = |p: &mut Self| -> R<String> {
            if p.eat_keyword("preferred") || p.eat_keyword("prefer") {
                Ok(PREFERRED.into())
            } else if p.eat_keyword("acceptable") || p.eat_keyword("accept") {
                Ok(ACCEPTABLE.into())
            } else if p.peek().is_some_and(|b| b.is_ascii_digit()) {
                p.concept_reference()
            } else {
                Err(p.expected(
                    "prefer, preferred, accept, acceptable or an acceptability concept id",
                ))
            }
        };
        let mut out = vec![one(self)?];
        loop {
            let ws = self.ws()?;
            if self.eat(")") {
                return Ok(Acceptability(out));
            }
            if !ws {
                return Err(self.expected("whitespace or ')'"));
            }
            out.push(one(self)?);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Compound {
    And,
    Or,
    Minus,
}
