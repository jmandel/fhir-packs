//! `CompliesWithChecker`: whether a profile allows only what another profile allows, when it claims
//! to comply with it.

use crate::chain::chain;
use crate::timezone::TimeZone;
use crate::validator::nulls::{null_pointer, null_result};
use super::super::super::report::Messages;
use super::super::super::text::join_with_last;
use super::super::super::{Failure, Result, Structure, Validator};
use super::navigator::Navigator;
use super::{extension_values, Subject, COMPLIES_WITH};
use crate::definitions::{ext, BindingStrength, Constraint, Discriminator, DiscriminatorKind, ElementDefinition, SlicingRules, NULL};
use crate::fhirpath::decimal::BigDecimal;
use crate::fhirpath::temporal::{DateTime, Kind};
use crate::fhirpath::text::{capitalize, hash_order};
use crate::json::Node;
use crate::message::Severity;
use crate::terminology::model::{Contains, Rule, ValueSet};
use crate::terminology::ExpansionOptions;
use crate::tree::{self, Choice};
use crate::{msg, rule, warning};
use std::rc::Rc;
use std::sync::Arc;

/// What makes a slice, for one discriminator.
enum Selector {
    Value { type_name: String, node: Node },
    Text { type_name: &'static str, text: String },
    ValueSet(Arc<ValueSet>),
    /// The place that the discriminator leads to does not say.
    Unknown,
}

impl Selector {
    fn describe(&self) -> Result<String> {
        match self {
            Selector::Value { type_name, node } => Ok(java_value(type_name, node)),
            Selector::Text { type_name, text } => Ok(format!("{type_name}[{text}]")),
            Selector::ValueSet(vs) => {
                let named = |name: &str| vs.node.str_at(name).filter(|t| !t.is_empty()).map(str::to_string);
                Ok(named("title").or_else(|| named("name")).unwrap_or_else(|| format!("ValueSet[{}]", vs.meta.versioned_url())))
            }
            Selector::Unknown => {
                Err(null_pointer("org.hl7.fhir.model.core.ValueSet.present()", "\"this.vs\""))
            }
        }
    }
}

/// `toString()` of a value.
fn java_value(type_name: &str, node: &Node) -> String {
    let text = |n: &Node, name: &str| n.str_at(name).map(str::to_string);
    let coding = |c: &Node| {
        let mut out = text(c, "system").unwrap_or_default();
        if let Some(v) = text(c, "version") {
            out += &format!("|{v}");
        }
        out += &format!("#{}", text(c, "code").unwrap_or_else(|| "null".into()));
        if let Some(d) = text(c, "display") {
            out += &format!(" ('{d}')");
        }
        out
    };
    match type_name {
        "string" | "code" | "markdown" | "id" if node.as_object().is_none() => node.primitive_text().unwrap_or("null").to_string(),
        _ if node.as_object().is_none() => {
            format!("{}Type[{}]", capitalize(type_name), node.primitive_text().unwrap_or("null"))
        }
        "Coding" => coding(node),
        "CodeableConcept" => match node.list("coding") {
            [] => format!("[{}]", text(node, "text").unwrap_or_else(|| "null".into())),
            codings => format!("[{}]", codings.iter().map(coding).collect::<Vec<_>>().join(", ")),
        },
        "Reference" => match (text(node, "reference"), text(node, "display")) {
            (Some(r), _) => format!("Reference[{r}]"),
            (None, Some(d)) => format!("Reference['{d}']"),
            (None, None) => "Reference[??]".into(),
        },
        // Java prints an address in memory for the others.
        t => format!("org.hl7.fhir.model.core.{t}"),
    }
}

fn show(value: Option<Choice>) -> Option<String> {
    let value = value?;
    let empty = Node { kind: crate::json::Kind::Null, ..tree::object() };
    Some(java_value(value.type_name, value.value.unwrap_or(&empty)))
}

/// Whether everything in a value is also in the other, and the same.
fn fits(wanted: &Node, actual: &Node) -> Result<bool> {
    let (Some(w), Some(_)) = (wanted.as_object(), actual.as_object()) else {
        return Ok(wanted.primitive_text() == actual.primitive_text());
    };
    for p in w.props.iter().filter(|p| !tree::is_empty(&p.value)) {
        let Some(other) = actual.get(&p.name) else { return Ok(false) };
        let (Some(a), Some(b)) = (p.value.as_array(), other.as_array()) else {
            if !fits(&p.value, other)? {
                return Ok(false);
            }
            continue;
        };
        if a.len() > b.len() {
            return Ok(false);
        }
        for (i, b) in b.iter().enumerate() {
            let length = a.len();
            let a = a.get(i).ok_or_else(|| {
                Failure::Exception(format!("Index {i} out of bounds for length {length}"))
            })?;
            if !fits(a, b)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn choice_fits(wanted: &Choice, actual: &Choice) -> Result<bool> {
    let part = |a: Option<&Node>, b: Option<&Node>| match (a, b) {
        (Some(a), Some(b)) => fits(a, b),
        (a, _) => Ok(a.is_none_or(tree::is_empty)),
    };
    Ok(wanted.type_name == actual.type_name
        && part(wanted.value, actual.value)?
        && part(wanted.extra, actual.extra)?)
}

fn strength_name(s: Option<BindingStrength>) -> String {
    s.map_or_else(|| "null".into(), |s| s.code().to_uppercase())
}

/// Whether Java considers a maximum not to be less than another. (It reports those that are not.)
fn not_less(a: &Choice, b: Option<Choice>, zone: TimeZone) -> Result<bool> {
    let Some(b) = b.filter(|b| b.type_name == a.type_name) else { return Ok(true) };
    let (x, y) = (a.text().unwrap_or_default(), b.text().unwrap_or_default());
    let class = |t: &str| format!("org.hl7.fhir.model.core.{}Type", capitalize(t));
    Ok(match a.type_name {
        "date" | "instant" => {
            let (from, to) = (class(a.type_name), class("dateTime"));
            return Err(Failure::Exception(format!(
                "class {from} cannot be cast to class {to} ({from} and {to} are in unnamed module of loader 'app')"
            )));
        }
        "dateTime" => {
            let read = |t: &str| DateTime::parse(Kind::DateTime, t, zone);
            !read(x)?.starts_before(&read(y)?)
        }
        "time" => x >= y,
        "decimal" => match (BigDecimal::parse(x), BigDecimal::parse(y)) {
            (Some(x), Some(y)) => x.compare(&y).is_ge(),
            _ => true,
        },
        // Java parses the description of the object rather than its value.
        "integer" | "integer64" | "positiveInt" | "unsignedInt" => {
            let text = format!("{}Type[{x}]", capitalize(a.type_name));
            return Err(Failure::Exception(format!("For input string: \"{text}\"")));
        }
        _ => true,
    })
}

fn has_error_constraint(c: &Constraint, list: &[Constraint]) -> bool {
    list.iter().any(|t| t.severity.as_deref() == Some("error") && t.expression == c.expression)
}

fn same_types(a: &ElementDefinition, b: &ElementDefinition) -> bool {
    let find = |code: &str| b.types.iter().find(|t| t.raw_code == code);
    a.types.len() == b.types.len()
        && a.types.iter().all(|t| find(&t.raw_code).is_some_and(|o| tree::same(&o.source, &t.source)))
}

/// Codes of one expansion that are not in another.
fn not_in(list: &[Contains], others: &[Contains], found: &mut Vec<String>) {
    fn has(list: &[Contains], c: &Contains) -> bool {
        list.iter().any(|t| (t.system == c.system && t.code == c.code) || has(&t.contains, c))
    }
    for c in list {
        let code = c.code.clone().unwrap_or_else(|| "null".into());
        if !has(others, c) && !found.contains(&code) {
            found.push(code);
        }
        not_in(&c.contains, others, found);
    }
}

fn codes(vs: &ValueSet) -> &[Contains] {
    vs.expansion.as_ref().map_or(&[], |e| &e.contains)
}

struct Checker<'a> {
    validator: &'a Validator,
    messages: Vec<(Severity, String)>,
}

type Nav = Rc<Navigator>;

impl Validator {
    pub(super) fn check_compliance(&self, m: &mut Messages, s: &Subject, at: &str, ok: &mut bool) -> Result<()> {
        for claim in s.sd.source.list("extension").iter().filter(|e| e.str_at("url") == Some(COMPLIES_WITH)) {
            let missing = || null_result("org.hl7.fhir.model.core.DataType.primitiveValue()", "org.hl7.fhir.model.core.Extension.getValue()");
            let value = tree::choice(claim, "value").ok_or_else(missing)?;
            let url = value.text();
            let Some(claimed) = self.structure(url) else {
                *ok &= rule!(m, "invalid", at, false, "SD_EXTENSION_COMPLIES_WITH_UNKNOWN", url);
                continue;
            };
            let mut c = Checker { validator: self, messages: Vec::new() };
            c.check_profile(&s.sd, &claimed)?;
            let of = |severity: Severity| -> Vec<String> {
                c.messages.iter().filter(|(s, _)| *s == severity).map(|(_, t)| t.clone()).collect()
            };
            let (errors, warnings) = (of(Severity::Error), of(Severity::Warning));
            // Java does not count this against the profile, and gives it again if the profile is claimed twice.
            let before = std::mem::take(&mut m.list);
            if !errors.is_empty() {
                let why = join_with_last(&errors, " and ");
                rule!(m, "invalid", at, false, "SD_EXTENSION_COMPLIES_WITH_ERROR", url, why);
            } else if !warnings.is_empty() {
                let why = join_with_last(&warnings, " and ");
                warning!(m, "invalid", at, false, "SD_EXTENSION_COMPLIES_WITH_WARNING", url, why);
            }
            let reported = std::mem::replace(&mut m.list, before);
            m.list.extend(reported);
        }
        Ok(())
    }
}

impl Checker<'_> {
    fn error(&mut self, text: String) {
        self.messages.push((Severity::Error, text));
    }

    fn warn(&mut self, text: String) {
        self.messages.push((Severity::Warning, text));
    }

    fn check_profile(&mut self, own: &Structure, claimed: &Structure) -> Result<()> {
        let (a, b) = (Navigator::new(own)?, Navigator::new(claimed)?);
        let path = own.type_name.clone();
        if path != claimed.type_name {
            self.error(msg!("PROFILE_COMPLIES_WITH_WRONG_TYPE", path, &claimed.type_name));
            return Ok(());
        }
        self.check(&path, &a, &b, false)
    }

    fn check(&mut self, path: &str, own: &Nav, claimed: &Nav, is_slice: bool) -> Result<()> {
        let context = &self.validator.context.clone();
        if !self.check_element(own, claimed, is_slice)? {
            return Ok(());
        }
        let differs = !same_types(own.current(), claimed.current())
            || own.has_inline_children(context)?
            || claimed.has_inline_children(context)?;
        if differs {
            for child in claimed.children(context)? {
                self.check_child(path, own, child)?;
            }
        }
        Ok(())
    }

    fn check_child(&mut self, path: &str, own: &Nav, claimed: &Nav) -> Result<()> {
        let path = format!("{path}.{}", claimed.name());
        let Some(own) = own.child(&self.validator.context, claimed.name())? else {
            self.error(msg!("PROFILE_COMPLIES_WITH_MISSING", &claimed.path));
            return Ok(());
        };
        if !claimed.is_sliced() && !own.is_sliced() {
            return self.check(&path, &own, claimed, false);
        }
        if !own.has_slices() {
            let rules = claimed.current().slicing.as_ref().and_then(|s| s.rules);
            let matters = rules == Some(SlicingRules::Closed) || claimed.slices().iter().any(|s| s.current().min() > 0);
            if claimed.has_slices() && matters {
                self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_UNSLICED", &path));
            }
            return self.check(&path, &own, claimed, false);
        }
        if !claimed.has_slices() {
            let name = own.current().slice_name.as_deref().unwrap_or("null").to_string();
            for slice in own.slices() {
                self.check(&format!("{path}:{name}"), &slice, claimed, true)?;
            }
            return Ok(());
        }
        self.check_slices(&path, &own, claimed)
    }

    fn check_slices(&mut self, path: &str, own: &Nav, claimed: &Nav) -> Result<()> {
        let Some(discriminators) = self.common_discriminators(path, own, claimed)? else { return Ok(()) };
        let mut processed: Vec<Nav> = Vec::new();
        let slice_path = |n: &Nav| format!("{path}:{}", n.current().slice_name.as_deref().unwrap_or("null"));
        for wanted in claimed.slices() {
            let mut values = Vec::new();
            for d in &discriminators {
                values.push(self.selector(&wanted, d)?);
            }
            let mut matching = Vec::new();
            for slice in own.slices() {
                let mut same = true;
                let mut own_values = Vec::new();
                for d in &discriminators {
                    own_values.push(self.selector(&slice, d)?);
                }
                for (d, (a, b)) in discriminators.iter().zip(values.iter().zip(&own_values)) {
                    same = same && self.is_match(d, a.as_ref(), b.as_ref())?;
                }
                if same {
                    matching.push(slice);
                }
            }
            let closed = |n: &Nav| n.current().slicing.as_ref().and_then(|s| s.rules) == Some(SlicingRules::Closed);
            if matching.is_empty() && !closed(&wanted) {
                let kinds: Vec<String> = discriminators
                    .iter()
                    .map(|d| format!("{}:{}", d.kind.map_or("?", DiscriminatorKind::code), d.path.as_deref().unwrap_or(NULL)))
                    .collect();
                let values: Result<Vec<String>> = values.iter().flatten().map(Selector::describe).collect();
                let id = "PROFILE_COMPLIES_WITH_SLICING_NO_SLICE";
                self.error(msg!(id, slice_path(&wanted), kinds.join("|"), values?.join("|")));
            }
            for slice in matching {
                if !processed.iter().any(|p| Rc::ptr_eq(p, &slice)) {
                    processed.push(slice.clone());
                }
                self.check(&slice_path(&slice), &slice, &wanted, false)?;
            }
        }
        let is_open = claimed.current().slicing.as_ref().and_then(|s| s.rules) == Some(SlicingRules::Open);
        for slice in own.slices() {
            if processed.iter().any(|p| Rc::ptr_eq(p, &slice)) {
                continue;
            }
            if !is_open {
                let name = slice.current().slice_name.as_deref();
                self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_EXTRA_SLICE", path, name));
            }
            self.check(&slice_path(&slice), &slice, claimed, true)?;
        }
        Ok(())
    }

    /// Both have to be sliced in the same way. Gives the discriminators of the claimed profile.
    fn common_discriminators(&mut self, path: &str, own: &Nav, claimed: &Nav) -> Result<Option<Vec<Discriminator>>> {
        let (Some(own), Some(claimed)) = (own.current().slicing.clone(), claimed.current().slicing.clone()) else { return Ok(None) };
        let code = |r: Option<SlicingRules>| match r {
            Some(SlicingRules::Closed) => "closed",
            Some(SlicingRules::Open) => "open",
            Some(SlicingRules::OpenAtEnd) => "openAtEnd",
            None => "null",
        };
        if claimed.rules != Some(SlicingRules::Open) && own.rules != claimed.rules {
            self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_RULES", path, code(claimed.rules), code(own.rules)));
            return Ok(None);
        }
        if claimed.ordered == Some(true) && own.ordered != Some(true) {
            self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_ORDER", path));
            return Ok(None);
        }
        for d in &claimed.discriminators {
            if own.discriminators.iter().any(|o| o.kind == d.kind && o.path.is_none()) {
                let of = "org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionSlicingDiscriminatorComponent.getPath()";
                return Err(null_result("String.equals(Object)", of));
            }
            if !own.discriminators.contains(d) {
                let kind = d.kind.map_or("null".into(), |k| k.code().to_uppercase());
                self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_DISCRIMINATOR", path, kind, d.path.as_deref().unwrap_or(NULL)));
                return Ok(None);
            }
        }
        Ok(Some(claimed.discriminators))
    }

    fn follow(&self, from: &Nav, path: &str) -> Result<Option<Nav>> {
        let mut place = from.clone();
        for step in path.split('.') {
            if step == "$this" {
                return Ok(Some(place));
            }
            match place.child(&self.validator.context, step)? {
                Some(p) => place = p,
                None => return Ok(None),
            }
        }
        Ok(Some(place))
    }

    fn selector(&mut self, slice: &Nav, d: &Discriminator) -> Result<Option<Selector>> {
        let place = self.follow(slice, d.path.as_deref().unwrap_or_default())?;
        let text = |type_name, text: String| Some(Selector::Text { type_name, text });
        let ed = place.as_ref().map(|p| p.current());
        match d.kind {
            Some(DiscriminatorKind::Exists) => Ok(ed.map_or(Some(Selector::Unknown), |e| {
                text("BooleanType", (e.max.as_deref() == Some("1")).to_string())
            })),
            Some(DiscriminatorKind::Type) => {
                Ok(ed.map_or(Some(Selector::Unknown), |e| text("StringType", e.type_summary())))
            }
            Some(DiscriminatorKind::Profile) => {
                let profile = ed.and_then(|e| e.types.first()?.profiles.first().cloned());
                Ok(profile.map_or(Some(Selector::Unknown), |p| text("CanonicalType", p)))
            }
            Some(DiscriminatorKind::Value | DiscriminatorKind::Pattern) => match ed {
                Some(e) => self.value_of(e),
                None => Ok(None),
            },
            Some(DiscriminatorKind::Position) => {
                Err(Failure::Exception("Discriminator type 'Position' Not supported yet".into()))
            }
            None => Err(Failure::Exception("Discriminator type 'Null' Not supported yet".into())),
        }
    }

    fn value_of(&mut self, e: &ElementDefinition) -> Result<Option<Selector>> {
        if let Some(v) = e.fixed().or(e.pattern()) {
            let node = v.value.cloned().unwrap_or_else(tree::object);
            return Ok(Some(Selector::Value { type_name: v.type_name.to_string(), node }));
        }
        let required = e.binding.as_ref().filter(|b| b.strength == Some(BindingStrength::Required));
        let Some(binding) = required else {
            self.error(msg!("PROFILE_COMPLIES_WITH_SLICING_NO_VALUE"));
            return Ok(None);
        };
        let v = self.validator;
        let url = binding.value_set.as_deref();
        let outcome = v.terminology.expand_url(&ExpansionOptions::default(), url.unwrap_or_default())?;
        match (outcome.error, outcome.value_set) {
            (None, Some(vs)) => Ok(Some(Selector::ValueSet(vs))),
            (error, _) => {
                self.warn(msg!("PROFILE_COMPLIES_WITH_SLICING_NO_EXPAND", url, error));
                Ok(None)
            }
        }
    }

    fn is_match(&self, d: &Discriminator, a: Option<&Selector>, b: Option<&Selector>) -> Result<bool> {
        let (Some(a), Some(b)) = (a, b) else { return Ok(a.is_none() && b.is_none()) };
        let text = |s: &Selector, name: &str| match s {
            Selector::Text { text, .. } => Ok(text.clone()),
            _ => Err(null_pointer("org.hl7.fhir.model.core.DataType.primitiveValue()", &format!("\"{name}.value\""))),
        };
        match d.kind {
            Some(DiscriminatorKind::Type) => Ok(text(a, "dt1")? == text(b, "dt2")?),
            Some(DiscriminatorKind::Profile) => Ok(self.is_profile_match(&text(a, "dt1")?, &text(b, "dt2")?)),
            Some(DiscriminatorKind::Value | DiscriminatorKind::Pattern) => Ok(match (a, b) {
                (Selector::Value { type_name: t, node: x }, Selector::Value { type_name: u, node: y }) => {
                    t == u && tree::same(x, y)
                }
                (Selector::ValueSet(x), Selector::ValueSet(y)) => codes(x).iter().any(|x| {
                    codes(y).iter().any(|y| {
                        x.system.is_some() && x.system == y.system && x.version == y.version && x.code.is_some() && x.code == y.code
                    })
                }),
                _ => false,
            }),
            _ => Ok(false),
        }
    }

    fn is_profile_match(&self, a: &str, b: &str) -> bool {
        let v = self.validator;
        let (Some(a), Some(b)) = (v.structure(Some(a)), v.structure(Some(b))) else { return false };
        let mut accepted = extension_values(&b, &[COMPLIES_WITH]);
        accepted.extend(extension_values(&b, ext::IMPOSE_PROFILE));
        chain(Some(a), |sd| v.structure_base(sd)).any(|sd| {
            let own = sd.versioned_url();
            accepted.iter().any(|u| *u == sd.url || *u == own) || own == b.versioned_url()
        })
    }

    fn differs(&mut self, own: &ElementDefinition, what: &str, wanted: Option<String>, actual: Option<String>) {
        self.error(msg!("PROFILE_COMPLIES_WITH_NOT_VALID", what, wanted, actual, &own.id));
    }

    /// Compares two elements. Gives whether to go on to their content.
    fn check_element(&mut self, own_nav: &Nav, claimed_nav: &Nav, in_slice: bool) -> Result<bool> {
        let (own, claimed) = (own_nav.current().clone(), claimed_nav.current().clone());
        let (own, claimed) = (&*own, &*claimed);
        if !in_slice && claimed.min() > own.min() {
            self.error(msg!("PROFILE_COMPLIES_WITH_NOT_VALID", "min", claimed.min(), own.min(), &own.id));
        }
        if claimed.max()? < own.max()? {
            self.differs(own, "max", claimed.max.clone(), own.max.clone());
        }
        if let Some(wanted) = claimed.fixed() {
            if !own.fixed().map_or(Ok(false), |f| choice_fits(&wanted, &f))? {
                self.differs(own, "fixed", show(Some(wanted)), show(own.fixed()));
            }
        } else if let Some(wanted) = claimed.pattern() {
            let actual = own.fixed().or(own.pattern());
            if !actual.map_or(Ok(false), |f| choice_fits(&wanted, &f))? {
                self.differs(own, "pattern", show(Some(wanted)), show(actual));
            }
        }
        let mut go_on = true;
        // The definition of this one has changed over time, which is not the profile's doing.
        if own.base_path.as_deref() != Some("Resource.id") {
            for t in &own.types {
                if !claimed.types.iter().any(|c| c.code == t.code && c.versioning == t.versioning) {
                    self.error(msg!("PROFILE_COMPLIES_WITH_BAD_TYPE", &t.code));
                }
                go_on = false;
            }
        }
        // Java does not compare minimum values.
        if let Some(max) = claimed.max_value() {
            if not_less(&max, own.max_value(), self.validator.context.time_zone)? {
                self.differs(own, "maxValue", show(Some(max)), show(own.max_value()));
            }
        }
        if claimed.max_length.is_some_and(|l| l < own.max_length.unwrap_or(0)) {
            // Java shows the maximum values instead.
            self.differs(own, "maxLength", show(claimed.max_value()), show(own.max_value()));
        }
        if claimed.must_have_value && !own.must_have_value {
            self.differs(own, "mustHaveValue", Some("true".into()), Some("false".into()));
        }
        if !claimed.value_alternatives.is_empty() {
            for a in own.value_alternatives.iter().filter(|a| !claimed.value_alternatives.contains(a)) {
                let shown = format!("CanonicalType[{a}]");
                self.error(msg!("PROFILE_COMPLIES_WITH_BAD_ELEMENT", "valueAlternatives", shown));
            }
        }
        for c in claimed.constraints.iter().filter(|c| c.severity.as_deref() == Some("error")) {
            if !has_error_constraint(c, &own.constraints) {
                self.error(msg!("PROFILE_COMPLIES_WITH_MISSING_ELEMENT", "constraint", c.expression.as_deref()));
            }
        }
        self.check_binding(own_nav, claimed_nav)?;
        Ok(go_on)
    }

    fn check_binding(&mut self, own_nav: &Nav, claimed_nav: &Nav) -> Result<()> {
        use BindingStrength::{Extensible, Required};
        let own = own_nav.current().clone();
        let claimed = claimed_nav.current().clone();
        let Some(wanted) = &claimed.binding else { return Ok(()) };
        let Some(wanted_set) = wanted.value_set.as_deref() else { return Ok(()) };
        if !matches!(wanted.strength, Some(Required | Extensible)) {
            return Ok(());
        }
        let Some(binding) = &own.binding else {
            if own.types.iter().any(|t| self.is_bindable(&t.code)) {
                self.differs(&own, "binding", Some(wanted_set.to_string()), Some("null".into()));
            }
            return Ok(());
        };
        let is_weaker = !matches!(binding.strength, Some(Required | Extensible))
            || (binding.strength == Some(Extensible) && wanted.strength == Some(Required));
        if is_weaker {
            let (a, b) = (strength_name(wanted.strength), strength_name(binding.strength));
            self.differs(&own, "binding.strength", Some(a), Some(b));
            return Ok(());
        }
        let Some(own_set) = binding.value_set.as_deref() else {
            let call = "org.hl7.fhir.model.core.ElementDefinition$ElementDefinitionBindingComponent.getValueSet()";
            return Err(null_pointer("String.equals(Object)", &format!("the return value of \"{call}\"")));
        };
        if own_set == wanted_set {
            return Ok(());
        }
        let v = self.validator;
        let find = |url: &str, n: &Nav| v.terminology.fetch_value_set(url, Rule::Default, None, Some(&referrer(n)));
        let (Some(a), Some(b)) = (find(own_set, own_nav), find(wanted_set, claimed_nav)) else {
            let missing = if find(wanted_set, claimed_nav).is_none() { wanted_set } else { own_set };
            self.warn(msg!("PROFILE_COMPLIES_WITH_NO_VS", missing));
            return Ok(());
        };
        if a.meta.versioned_url() == b.meta.versioned_url() {
            return Ok(());
        }
        let options = ExpansionOptions { cache_ok: true, ..ExpansionOptions::default() };
        let (x, y) = (v.terminology.expand(&options, &a)?, v.terminology.expand(&options, &b)?);
        for (vs, e) in [(&b, &y.error), (&a, &x.error)] {
            if e.is_some() {
                self.warn(msg!("PROFILE_COMPLIES_WITH_NO_VS_EXP", vs.meta.versioned_url(), e));
            }
        }
        let (None, None, Some(x), Some(y)) = (&x.error, &y.error, &x.value_set, &y.value_set) else { return Ok(()) };
        let mut wrong = Vec::new();
        not_in(codes(x), codes(y), &mut wrong);
        if wrong.is_empty() {
            return Ok(());
        }
        let mut wrong = hash_order(wrong);
        if wrong.len() >= 5 {
            wrong.truncate(4);
            wrong.push("etc".into());
        }
        let id = "PROFILE_COMPLIES_WITH_NO_VS_NO";
        let text = msg!(id, a.meta.versioned_url(), b.meta.versioned_url(), wrong.join(", "));
        let severity = if binding.strength == Some(Required) { Severity::Error } else { Severity::Warning };
        self.messages.push((severity, text));
        Ok(())
    }

    fn is_bindable(&self, code: &str) -> bool {
        let known = ["CodeableConcept", "Coding", "code", "CodeableReference", "string", "uri", "Quantity"];
        known.contains(&code)
            || self.validator.fetch_type(code).is_some_and(|sd| {
                extension_values(&sd, ext::TYPE_CHARACTERISTICS).contains(&"can-bind")
            })
    }
}

/// Stands for the profile that has a binding, whose package and content decide what the binding means.
fn referrer(n: &Nav) -> ValueSet {
    let mut node = tree::object();
    tree::copy_element(&n.structure.source, &mut node, "url");
    tree::copy_element(&n.structure.source, &mut node, "contained");
    ValueSet::from_node(Arc::new(node), n.structure.package.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn everything_wanted_has_to_be_there() {
        let n = |t: &str| parse(t).unwrap();
        let wanted = n(r#"{"coding":[{"system":"s"}]}"#);
        assert!(fits(&wanted, &n(r#"{"coding":[{"system":"s","code":"c"}],"text":"t"}"#)).unwrap());
        assert!(!fits(&wanted, &n(r#"{"text":"t"}"#)).unwrap());
        assert!(fits(&wanted, &n(r#"{"coding":[{"system":"s"},{"system":"s"}]}"#)).is_err());
    }

    #[test]
    fn values_are_shown_as_java_does() {
        let c = parse(r#"{"coding":[{"system":"s","version":"1","code":"c","display":"d"}]}"#).unwrap();
        assert_eq!(java_value("CodeableConcept", &c), "[s|1#c ('d')]");
        assert_eq!(java_value("uri", &tree::string("u")), "UriType[u]");
    }
}
