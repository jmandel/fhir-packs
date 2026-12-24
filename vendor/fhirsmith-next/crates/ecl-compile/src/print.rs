//! The syntax tree written back as brief-syntax ECL. Parsing what this writes gives the same
//! tree (the tests check it), so the text is a canonical spelling of the expression.
use crate::ast::*;
use std::fmt::{Display, Formatter, Result};

fn list<T>(
    f: &mut Formatter<'_>,
    items: &[T],
    sep: &str,
    mut one: impl FnMut(&mut Formatter<'_>, &T) -> Result,
) -> Result {
    for (i, x) in items.iter().enumerate() {
        if i > 0 {
            f.write_str(sep)?;
        }
        one(f, x)?;
    }
    Ok(())
}

fn quoted(f: &mut Formatter<'_>, s: &str) -> Result {
    f.write_str("\"")?;
    for c in s.chars() {
        match c {
            '"' => f.write_str("\\\"")?,
            '\\' => f.write_str("\\\\")?,
            c => write!(f, "{c}")?,
        }
    }
    f.write_str("\"")
}

fn terms(f: &mut Formatter<'_>, t: &[SearchTerm]) -> Result {
    let one = |f: &mut Formatter<'_>, t: &SearchTerm| match t {
        SearchTerm::Match(s) => quoted(f, s),
        // (a wild term keeps its escapes for `*` and `\`; only quotes are escaped here)
        SearchTerm::Wild(s) => write!(f, "wild:\"{}\"", s.replace('"', "\\\"")),
    };
    if t.len() == 1 {
        one(f, &t[0])
    } else {
        f.write_str("(")?;
        list(f, t, " ", one)?;
        f.write_str(")")
    }
}

fn tokens(
    f: &mut Formatter<'_>,
    items: &[String],
    mut one: impl FnMut(&mut Formatter<'_>, &String) -> Result,
) -> Result {
    if items.len() == 1 {
        one(f, &items[0])
    } else {
        f.write_str("(")?;
        list(f, items, " ", one)?;
        f.write_str(")")
    }
}

fn times(f: &mut Formatter<'_>, t: &[String]) -> Result {
    tokens(f, t, |f, t| write!(f, "\"{t}\""))
}

impl Display for Expr {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            Expr::Sub(s) => write!(f, "{s}"),
            Expr::Refined(s, r) => write!(f, "{s} : {r}"),
            Expr::And(v) => list(f, v, " AND ", |f, s| write!(f, "{s}")),
            Expr::Or(v) => list(f, v, " OR ", |f, s| write!(f, "{s}")),
            Expr::Minus(a, b) => write!(f, "{a} MINUS {b}"),
            Expr::Dotted(s, names) => {
                write!(f, "{s}")?;
                for n in names {
                    write!(f, " . {n}")?;
                }
                Ok(())
            }
        }
    }
}

impl Display for Sub {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        if let Some(op) = self.op {
            let brief = match op {
                HierOp::DescendantOf => "<",
                HierOp::DescendantOrSelfOf => "<<",
                HierOp::ChildOf => "<!",
                HierOp::ChildOrSelfOf => "<<!",
                HierOp::AncestorOf => ">",
                HierOp::AncestorOrSelfOf => ">>",
                HierOp::ParentOf => ">!",
                HierOp::ParentOrSelfOf => ">>!",
                HierOp::Top => "!!>",
                HierOp::Bottom => "!!<",
            };
            write!(f, "{brief} ")?;
        }
        write!(f, "{}", self.focus)?;
        for b in &self.filters {
            write!(f, " {b}")?;
        }
        if let Some(h) = &self.history {
            match h {
                History::Default => f.write_str(" {{ + HISTORY }}")?,
                History::Min => f.write_str(" {{ + HISTORY-MIN }}")?,
                History::Mod => f.write_str(" {{ + HISTORY-MOD }}")?,
                History::Max => f.write_str(" {{ + HISTORY-MAX }}")?,
                History::Subset(e) => write!(f, " {{{{ + HISTORY ({e}) }}}}")?,
            }
        }
        Ok(())
    }
}

impl Display for Focus {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            Focus::Concept(id) => f.write_str(id),
            Focus::Wildcard => f.write_str("*"),
            Focus::Alt(a) => {
                let plain = a
                    .scheme
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_alphabetic())
                    && a.scheme
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && a.code
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
                    && !a.code.ends_with('.');
                if plain {
                    write!(f, "{}#{}", a.scheme, a.code)
                } else {
                    quoted(f, &format!("{}#{}", a.scheme, a.code))
                }
            }
            Focus::Nested(e) => write!(f, "({e})"),
            Focus::MemberOf {
                fields,
                target,
                filters,
            } => {
                f.write_str("^ ")?;
                match fields {
                    None => {}
                    Some(FieldSelection::All) => f.write_str("[*] ")?,
                    Some(FieldSelection::Names(n)) => {
                        f.write_str("[")?;
                        list(f, n, ", ", |f, s| f.write_str(s))?;
                        f.write_str("] ")?;
                    }
                }
                write!(f, "{target}")?;
                for b in filters {
                    f.write_str(" {{ M ")?;
                    list(f, b, ", ", |f, m| write!(f, "{m}"))?;
                    f.write_str(" }}")?;
                }
                Ok(())
            }
        }
    }
}

impl Display for Refinement {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        let inner = |f: &mut Formatter<'_>, r: &Refinement| match r {
            Refinement::And(_) | Refinement::Or(_) => write!(f, "({r})"),
            _ => write!(f, "{r}"),
        };
        match self {
            Refinement::Attr(a) => write!(f, "{a}"),
            Refinement::Group(c, r) => {
                card(f, c)?;
                write!(f, "{{ {r} }}")
            }
            Refinement::And(v) => list(f, v, ", ", inner),
            Refinement::Or(v) => list(f, v, " OR ", inner),
        }
    }
}

fn card(f: &mut Formatter<'_>, c: &Card) -> Result {
    if *c == Card::DEFAULT {
        return Ok(());
    }
    match c.max {
        Some(m) => write!(f, "[{}..{m}] ", c.min),
        None => write!(f, "[{}..*] ", c.min),
    }
}

impl Display for Attribute {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        card(f, &self.card)?;
        if self.reverse {
            f.write_str("R ")?;
        }
        write!(f, "{} ", self.name)?;
        match &self.cmp {
            Comparison::Expr(o, s) => write!(f, "{} {s}", o.text()),
            Comparison::Number(o, n) => write!(f, "{} #{n}", o.text()),
            Comparison::String(o, t) => {
                write!(f, "{} ", o.text())?;
                terms(f, t)
            }
            Comparison::Boolean(o, b) => write!(f, "{} {b}", o.text()),
        }
    }
}

fn id_set(f: &mut Formatter<'_>, s: &IdSet) -> Result {
    match s {
        IdSet::Sub(s) => write!(f, "{s}"),
        IdSet::Ids(ids) if ids.len() == 1 => f.write_str(&ids[0]),
        IdSet::Ids(ids) => tokens(f, ids, |f, s| f.write_str(s)),
    }
}

fn acceptability(f: &mut Formatter<'_>, a: &Acceptability) -> Result {
    f.write_str(" (")?;
    list(f, &a.0, " ", |f, s| f.write_str(s))?;
    f.write_str(")")
}

impl Display for FilterBlock {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            FilterBlock::Description(v) => {
                f.write_str("{{ D ")?;
                list(f, v, ", ", |f, d| write!(f, "{d}"))?;
            }
            FilterBlock::Concept(v) => {
                f.write_str("{{ C ")?;
                list(f, v, ", ", |f, d| write!(f, "{d}"))?;
            }
        }
        f.write_str(" }}")
    }
}

impl Display for DescFilter {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            DescFilter::Term(o, t) => {
                write!(f, "term {} ", o.text())?;
                terms(f, t)
            }
            DescFilter::Language(o, c) => {
                write!(f, "language {} ", o.text())?;
                tokens(f, c, |f, s| f.write_str(s))
            }
            DescFilter::TypeId(o, s) => {
                write!(f, "typeId {} ", o.text())?;
                id_set(f, s)
            }
            DescFilter::Dialect(o, ds) => {
                let by_id = ds
                    .iter()
                    .all(|d| !matches!(d.target, DialectTarget::Alias(_)));
                write!(
                    f,
                    "{} {} ",
                    if by_id { "dialectId" } else { "dialect" },
                    o.text()
                )?;
                let one = |f: &mut Formatter<'_>, d: &Dialect| {
                    match &d.target {
                        DialectTarget::Id(id) => f.write_str(id)?,
                        DialectTarget::Sub(s) => write!(f, "{s}")?,
                        DialectTarget::Alias(a) => f.write_str(a)?,
                    }
                    if let Some(a) = &d.acceptability {
                        acceptability(f, a)?;
                    }
                    Ok(())
                };
                if ds.len() == 1 {
                    one(f, &ds[0])?;
                } else {
                    f.write_str("(")?;
                    list(f, ds, " ", one)?;
                    f.write_str(")")?;
                }
                Ok(())
            }
            DescFilter::Module(o, s) => {
                write!(f, "moduleId {} ", o.text())?;
                id_set(f, s)
            }
            DescFilter::EffectiveTime(o, t) => {
                write!(f, "effectiveTime {} ", o.text())?;
                times(f, t)
            }
            DescFilter::Active(b) => write!(f, "active = {b}"),
            DescFilter::Id(o, ids) => {
                write!(f, "id {} ", o.text())?;
                tokens(f, ids, |f, s| f.write_str(s))
            }
        }
    }
}

impl Display for ConceptFilter {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            ConceptFilter::DefinitionStatusId(o, s) => {
                write!(f, "definitionStatusId {} ", o.text())?;
                id_set(f, s)
            }
            ConceptFilter::Module(o, s) => {
                write!(f, "moduleId {} ", o.text())?;
                id_set(f, s)
            }
            ConceptFilter::EffectiveTime(o, t) => {
                write!(f, "effectiveTime {} ", o.text())?;
                times(f, t)
            }
            ConceptFilter::Active(b) => write!(f, "active = {b}"),
        }
    }
}

impl Display for MemberFilter {
    fn fmt(&self, f: &mut Formatter<'_>) -> Result {
        match self {
            MemberFilter::Module(o, s) => {
                write!(f, "moduleId {} ", o.text())?;
                id_set(f, s)
            }
            MemberFilter::EffectiveTime(o, t) => {
                write!(f, "effectiveTime {} ", o.text())?;
                times(f, t)
            }
            MemberFilter::Active(b) => write!(f, "active = {b}"),
            MemberFilter::Field(name, c) => {
                write!(f, "{name} ")?;
                match c {
                    FieldComparison::Expr(o, s) => write!(f, "{} {s}", o.text()),
                    FieldComparison::Number(o, n) => write!(f, "{} #{n}", o.text()),
                    FieldComparison::String(o, t) => {
                        write!(f, "{} ", o.text())?;
                        terms(f, t)
                    }
                    FieldComparison::Boolean(o, b) => write!(f, "{} {b}", o.text()),
                    FieldComparison::Time(o, t) => {
                        write!(f, "{} ", o.text())?;
                        times(f, t)
                    }
                }
            }
        }
    }
}
