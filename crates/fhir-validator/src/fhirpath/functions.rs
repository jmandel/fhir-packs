//! The functions of FHIRPath and of FHIR's additions to it.

use crate::characters::{self, JavaText};
use super::check::type_text;
use super::decimal::{decimal_error, BigDecimal};
use super::engine::{fail, fail_plural};
use super::error::{Error, Result};
use super::eval::{utf16_len, Env, Items, Looked, Run, MAX_REPEAT_ROUNDS, MAX_STRING_LENGTH};
use super::host::Identifier;
use super::index::Different;
use super::item::{Class, Data, Item, Value};
use super::node::{Function, Id, Kind, Quantity};
use super::ops::{bad_decimal, bad_double, bad_number, compare_text, is_normal_size, is_normal_text, trim_zeros, UCUM};
use super::temporal::{self, DateTime};
use super::text::{self, is_decimal, is_integer, ParseNumber};
use super::ucum;
use crate::msg;
use crate::signatures::null_call;
use crate::{timsort, units};
use crate::xhtml::{self, XhtmlNode};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

/// What Java throws for a quantity without a value.
pub(super) const NO_ABSOLUTE_VALUE: &str = r#"Cannot invoke "java.math.BigDecimal.abs()" because the return value of "org.hl7.fhir.model.core.Quantity.getValue()" is null"#;

/// The items as numbers, for the functions that work on floating point.
type Real = fn(f64) -> f64;

/// What Java says of a primitive with only extensions.
const NO_VALUE: &str = "Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"value\" is null";

fn one(item: impl Into<Item>) -> Items {
    vec![item.into()]
}

fn maybe(value: Option<impl Into<Item>>) -> Items {
    value.map(Into::into).into_iter().collect()
}

impl Run<'_> {
    fn is_text(&self, item: &Item) -> bool {
        item.is_text(self.model) || self.engine.settings.implicit_string_conversion
    }

    fn is_number(&self, item: &Item) -> bool {
        item.has_type(self.model, &["integer", "decimal", "unsignedInt", "positiveInt"])
    }

    /// Evaluates a parameter against the item the function was called on.
    pub fn parameter(&mut self, env: &Env, id: Id, index: usize) -> Result<Items> {
        let parameter = self.e[id].parameters()[index];
        let this: Items = env.this.iter().cloned().collect();
        self.execute(env, &this, parameter, true)
    }

    /// The same, without a copy if it is `$total`.
    fn look_at_parameter<'t>(&mut self, env: &'t Env, id: Id, index: usize) -> Result<Looked<'t>> {
        let parameter = self.e[id].parameters()[index];
        let this: Items = env.this.iter().cloned().collect();
        self.look(env, &this, parameter, true)
    }

    /// Evaluates the first parameter on each item of the focus.
    fn on_each(&mut self, env: &Env, item: &Item, id: Id) -> Result<Items> {
        let parameter = self.e[id].parameters()[0];
        self.execute(&env.on(item), std::slice::from_ref(item), parameter, true)
    }

    fn check_singleton(&self, focus: &[Item], name: &str, id: Id) -> Result<()> {
        if focus.len() <= 1 {
            return Ok(());
        }
        let count = focus.len();
        Err(fail_plural!(self.engine, self.e, id, count, "FHIRPATH_FOCUS", name, count))
    }

    fn no_collection(&self, name: &str, count: usize, id: Id) -> Error {
        fail!(self.engine, self.e, id, "FHIRPATH_NO_COLLECTION", name, count)
    }

    fn many_values(&self, name: &str, wanted: &str, id: Id) -> Error {
        let id_ = "FHIRPATH_WRONG_PARAM_TYPE";
        self.engine.error(id_, msg!(id_, name, "0", "Multiple Values", wanted), self.e, id)
    }

    /// Evaluates a function of this engine, or of the host.
    pub fn function(
        &mut self,
        env: &Env,
        focus: &[Item],
        id: Id,
        function: Function,
    ) -> Result<Items> {
        use Function::*;
        let name = function.code();
        Ok(match function {
            // JAVA-BUG(resource-without-content): a resource with nothing but its type counts as nothing. Right would be whether there are items.
            Empty => one(focus.iter().all(|i| i.is_empty(self.model))),
            Not => maybe(self.truth(focus, id)?.map(|b| !b)),
            Exists => one(self.exists(env, focus, id)?),
            All => one(self.all(env, focus, id)?),
            SubsetOf => {
                let other = self.parameter(env, id, 0)?;
                one(self.is_subset(focus, &other, id)?)
            }
            SupersetOf => {
                let other = self.parameter(env, id, 0)?;
                one(self.is_subset(&other, focus, id)?)
            }
            IsDistinct => maybe(self.distinct(focus, id)?.map(|d| d.len() == focus.len())),
            Distinct => self.distinct(focus, id)?.unwrap_or_default(),
            Count => one(focus.len() as i32),
            Where => self.filter(env, focus, id)?,
            Select => self.select(env, focus, id)?,
            Repeat => self.repeat(env, focus, id)?,
            Aggregate => self.aggregate(env, focus, id)?,
            Item => {
                let index = self.parameter(env, id, 0)?;
                let index = self.join(&index)?;
                let index = Some(index).filter(|i| is_integer(i)).and_then(|i| i.parse_number().ok());
                maybe(index.and_then(|i: usize| focus.get(i).cloned()))
            }
            Is => self.is_function(focus, id)?,
            As | OfType => self.of_type(focus, id, function == As)?,
            Type => focus.iter().map(|i| self::Item::TypeInfo(i.clone().into())).collect(),
            // JAVA-BUG(empty-input-of-single): nothing is an error too. Right would be nothing.
            Single => match focus {
                [_] => crate::budget::copy(focus),
                _ => return Err(self.no_collection(name, focus.len(), id)),
            },
            First => maybe(focus.first().cloned()),
            Last => maybe(focus.last().cloned()),
            Tail => crate::budget::collect(focus.iter().skip(1).cloned()),
            Skip | Take => {
                let count = self.parameter(env, id, 0)?;
                let Some(count) = count.first() else { return Ok(Items::new()) };
                let count = usize::try_from(self.integer(count)?).unwrap_or(0);
                if function == Skip {
                    crate::budget::collect(focus.iter().skip(count).cloned())
                } else {
                    crate::budget::collect(focus.iter().take(count).cloned())
                }
            }
            Union => {
                let mut result = Different::default();
                self.add_new(focus, &mut result, id)?;
                let other = self.parameter(env, id, 0)?;
                self.add_new(&other, &mut result, id)?;
                result.items
            }
            Combine => {
                let other = self.look_at_parameter(env, id, 0)?;
                // Before there is one with too many items.
                self.check_limits(id, focus.len() + other.len(), 1)?;
                [focus, &other].concat()
            }
            Intersect | Exclude => {
                let other = self.parameter(env, id, 0)?;
                self.common(focus, &other, function == Exclude, id)?
            }
            Iif => self.iif(env, focus, id)?,
            Coalesce => self.coalesce(env, focus, id)?,
            Lower | Upper | ToChars | Length | Trim => self.on_string(focus, function)?,
            IndexOf => self.index_of(env, focus, id)?,
            Substring => self.substring(env, focus, id)?,
            StartsWith | EndsWith | Contains => maybe(self.has_part(env, focus, id, function)?),
            Matches | MatchesFull => maybe(self.matches(env, focus, id, function)?),
            ReplaceMatches => self.replace_matches(env, focus, id)?,
            Replace => self.replace(env, focus, id)?,
            Split => self.split(env, focus, id)?,
            Join => self.join_strings(env, focus, id)?,
            Encode | Decode | Escape | Unescape => self.recode(env, focus, id, function)?,
            Children => {
                let mut result = Items::new();
                focus.iter().for_each(|i| i.all_children(self.model, &mut result));
                result
            }
            Descendants => self.descendants(focus, id)?,
            MemberOf => self.member_of(env, focus, id)?,
            Trace => {
                let label = self.parameter(env, id, 0)?;
                let label = self.first_text(&label)?;
                if self.e[id].parameters().len() == 2 {
                    let shown = self.parameter(env, id, 1)?;
                    self.trace(&label, &shown)?;
                } else {
                    self.trace(&label, focus)?;
                }
                crate::budget::copy(focus)
            }
            // Own text: the evaluation has done it before.
            DefineVariable => return Err(Error::new("defineVariable() was not expected here")),
            Check => self.check(env, focus, id)?,
            Today => one(DateTime::today(self.engine.settings.zone)),
            Now => {
                // JAVA-BUG(now-has-another-type): this one is not marked as a System value. Right would be to do so, as
                // for `today()`.
                let now = Data::Date(DateTime::now(self.engine.settings.zone).into());
                vec![self::Item::Value(Value { data: now, system: false })]
            }
            Resolve => self.resolve(focus, id)?,
            Extension => self.extension(env, focus, id)?,
            AllTrue | AllFalse | AnyTrue | AnyFalse => one(self.quantify(focus, function)?),
            HasValue => one(match focus {
                [only] => only.text(self.model).is_some_and(|t| !t.is_empty()),
                _ => false,
            }),
            HtmlChecks => maybe(self.html_names(focus)?),
            HtmlChecks2 => one(self.html_content(focus)?),
            Comparable => one(self.comparable(env, focus, id)?),
            ToInteger => self.to_integer(focus)?,
            ToDecimal => self.to_decimal(focus)?,
            ToString => self.to_text(focus, id)?,
            ToBoolean => self.to_boolean(focus)?,
            ToQuantity => self.to_quantity(focus)?,
            ToDate => {
                self.check_convertible(focus, name, id)?;
                let date = focus.first().and_then(|i| self.date_text(i));
                match date {
                    Some(d) => {
                        let zone = self.engine.settings.zone;
                        one(DateTime::parse(temporal::Kind::Date, &d, zone)?)
                    }
                    None => Items::new(),
                }
            }
            ToDateTime => {
                self.check_convertible(focus, name, id)?;
                self.to_date_time(focus)?
            }
            ToTime => {
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_NOT_IMPLEMENTED", name));
            }
            ConvertsToInteger | ConvertsToDecimal | ConvertsToString | ConvertsToBoolean
            | ConvertsToQuantity | ConvertsToDateTime | ConvertsToDate | ConvertsToTime => {
                one(self.converts(focus, function)?)
            }
            ConformsTo if !self.host.is_there() => {
                return Err(fail!(self.engine, self.e, id, "FHIRPATH_HO_HOST_SERVICES", "conformsTo"));
            }
            ConformsTo => {
                let [only] = focus else { return Ok(one(false)) };
                let url = self.parameter(env, id, 0)?;
                let url = self.join(&url)?;
                one(self.host.conforms_to(only, &url)?)
            }
            Round => self.round(env, focus, id)?,
            Sqrt => self.real(focus, id, name, f64::sqrt)?,
            Exp => self.real(focus, id, name, f64::exp)?,
            Ln => self.real(focus, id, name, f64::ln)?,
            Abs => self.abs(focus, id)?,
            Ceiling => self.to_whole(focus, id, name, f64::ceil)?,
            Floor => self.to_whole(focus, id, name, f64::floor)?,
            Truncate => self.truncate(focus, id)?,
            Log | Power => self.real_with(env, focus, id, function)?,
            Sort => self.sort(env, focus, id)?,
            LowBoundary | HighBoundary => self.boundary(env, focus, id, function)?,
            Precision => self.precision(focus, id)?,
            HasTemplateIdOf => self.has_template(env, focus, id)?,
            Debug => {
                if !self.e[id].parameters().is_empty() {
                    self.parameter(env, id, 0)?;
                }
                crate::budget::copy(focus)
            }
            Section | Entry | EntryIn | Resources | ResourcesIn | SameSubject | HasCoding
            | IsKnown | HasData => self.document_function(env, focus, id, function)?,
            Custom => self.custom(env, focus, id)?,
        })
    }

    fn custom(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let e = self.e;
        let name = e[id].name().unwrap_or("");
        let mut parameters = Vec::new();
        if self.host.is_type_parameter(name, 0) {
            if let Some(p) = e[id].parameters().first() {
                let written = type_text(e, *p);
                let named = if e[*p].inner.is_some() { written } else { format!("FHIR.{written}") };
                let data = Data::Text("code", named.into());
                parameters.push(vec![Item::Value(Value { data, system: false })]);
            }
        } else {
            for i in 0..e[id].parameters().len() {
                parameters.push(self.parameter(env, id, i)?);
            }
        }
        self.host.execute_function(name, focus, &parameters)
    }

    fn exists(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<bool> {
        if self.e[id].parameters().is_empty() {
            // JAVA-BUG(resource-without-content): as for `empty()`.
            return Ok(focus.iter().any(|i| !i.is_empty(self.model)));
        }
        let mut found = false;
        for item in focus {
            // JAVA-BUG(index-in-where): `$index` stays as it was. Right would be the place of the item, as in `select`.
            let result = self.on_each(env, item, id)?;
            found |= self.truth(&result, id)? == Some(true);
        }
        Ok(found)
    }

    fn all(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<bool> {
        for item in focus {
            let holds = if self.e[id].parameters().is_empty() {
                self.truth_of(item)
            } else {
                // JAVA-BUG(index-in-where): `$index` stays as it was. Right would be the place of the item, as in
                // `select`.
                let result = self.on_each(env, item, id)?;
                self.truth(&result, id)?
            };
            if holds != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn quantify(&self, focus: &[Item], function: Function) -> Result<bool> {
        let wanted = matches!(function, Function::AllTrue | Function::AnyTrue);
        let any = matches!(function, Function::AnyTrue | Function::AnyFalse);
        for item in focus {
            if !item.is_boolean(self.model) {
                let shown = self.text(item)?.unwrap_or("null".into());
                return Err(Error::new(format!("Unable to convert '{shown}' to a boolean")));
            }
            if (self.truth_of(item) == Some(wanted)) == any {
                return Ok(any);
            }
        }
        Ok(!any)
    }

    fn is_subset(&mut self, items: &[Item], of: &[Item], id: Id) -> Result<bool> {
        let index = self.index_for(of, items.len());
        for item in items {
            self.check_limits(id, 0, of.len())?;
            if !self.find(of, index.as_ref(), item, |other| self.equals(item, other))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The items without repeats, keeping the last of each; `None` if two cannot be compared.
    fn distinct(&mut self, focus: &[Item], id: Id) -> Result<Option<Items>> {
        if focus.len() <= 1 {
            return Ok(Some(crate::budget::copy(focus)));
        }
        if let Some(keys) = self.equality_keys(focus)? {
            let mut seen = HashSet::new();
            let kept = focus.iter().zip(&keys).rev().filter(|(_, key)| seen.insert(*key));
            let mut result: Items = kept.map(|(item, _)| item.clone()).collect();
            result.reverse();
            return Ok(Some(result));
        }
        let index = self.index_for(focus, focus.len());
        let mut result = Items::new();
        for (i, item) in focus.iter().enumerate() {
            let later = self.later_candidates(focus, index.as_ref(), i);
            self.check_limits(id, 0, later.len())?;
            let mut repeated = false;
            for other in later.into_iter().map(|c| &focus[c]) {
                match self.equals(other, item)? {
                    None => return Ok(None),
                    Some(true) => {
                        repeated = true;
                        break;
                    }
                    Some(false) => {}
                }
            }
            if !repeated {
                result.push(item.clone());
            }
        }
        Ok(Some(result))
    }

    /// Texts that are equal exactly when the items are, if there are such: comparing every pair is
    /// slow for long lists.
    fn equality_keys<'a>(&self, focus: &'a [Item]) -> Result<Option<Vec<Cow<'a, str>>>> {
        let model = self.model;
        let mut keys = Vec::with_capacity(focus.len());
        let mut has_decimal = false;
        for item in focus {
            let special = item.has_type(model, &["date", "dateTime", "instant", "Quantity"]);
            let text = item.text(model).filter(|_| item.is_primitive(model) && !special);
            let Some(mut key) = text else { return Ok(None) };
            if item.has_type(model, &["decimal"]) {
                has_decimal = true;
                match canonical_number(&key) {
                    Some(number) => key = number.into(),
                    None => return Ok(None),
                }
            }
            keys.push(key);
        }
        if has_decimal {
            // Other text that is a number has to be written as the decimals' keys are.
            let plain =
                |key: &str| canonical_number(key).is_none_or(|n| n == key) && trim_zeros(key) == key;
            if !keys.iter().all(|k| plain(k)) {
                return Ok(None);
            }
        }
        Ok(Some(keys))
    }

    fn filter(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let mut result = Items::new();
        for item in focus {
            // JAVA-BUG(index-in-where): `$index` stays as it was. Right would be the place of the item, as in `select`.
            let holds = self.on_each(env, item, id)?;
            if self.truth(&holds, id)? == Some(true) {
                result.push(item.clone());
            }
        }
        Ok(result)
    }

    fn select(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let parameter = self.e[id].parameters()[0];
        let mut result = Items::new();
        for (i, item) in focus.iter().enumerate() {
            let mut env = env.on(item);
            env.index = i as i32;
            crate::budget::extend(&mut result, self.execute(&env, std::slice::from_ref(item), parameter, true)?);
            self.check_limits(id, result.len(), 1)?;
        }
        Ok(result)
    }

    fn repeat(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let mut result = Items::new();
        // Where those are in the result that can be equal: by their likeness, and those that have none.
        let mut alike: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut others: Vec<usize> = Vec::new();
        let mut current = crate::budget::copy(focus);
        let mut rounds = 0;
        while !current.is_empty() || rounds == 0 {
            rounds += 1;
            if rounds > MAX_REPEAT_ROUNDS {
                let limit = MAX_REPEAT_ROUNDS.to_string();
                let id_ = "FHIRPATH_REPEAT_TOO_MANY_ROUNDS";
                return Err(self.engine.error(id_, msg!(id_, limit), self.e, id));
            }
            let mut added = Items::new();
            for item in &current {
                crate::budget::extend(&mut added, self.on_each(env, item, id)?);
                self.check_limits(id, added.len(), 1)?;
            }
            current.clear();
            for item in added {
                self.check_limits(id, result.len(), result.len())?;
                let zone = self.engine.settings.zone;
                let likeness = item.likeness(self.model);
                let mut candidates: Vec<usize> = match likeness {
                    Some(l) => alike.get(&l).into_iter().flatten().chain(&others).copied().collect(),
                    None => (0..result.len()).collect(),
                };
                // In their order, as a comparison can fail.
                candidates.sort_unstable();
                let mut is_known = false;
                for r in candidates {
                    is_known = is_known || item.equals_deep(&result[r], self.model, zone)?;
                }
                #[cfg(debug_assertions)]
                for r in result.iter().filter(|_| !is_known) {
                    assert!(!item.equals_deep(r, self.model, zone)?);
                }
                if !is_known {
                    likeness.map_or(&mut others, |l| alike.entry(l).or_default()).push(result.len());
                    result.push(item.clone());
                    current.push(item);
                }
            }
        }
        Ok(result)
    }

    fn aggregate(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let parameters = self.e[id].parameters();
        let mut total = match parameters.get(1) {
            Some(p) => self.execute(env, focus, *p, false)?,
            None => Items::new(),
        };
        for item in focus {
            let mut env = env.on(item);
            (env.total, env.index) = (Some(Rc::new(total)), 1);
            // Java evaluates this on nothing, so only $this and $total lead anywhere.
            total = self.execute(&env, &[], parameters[0], true)?;
        }
        Ok(total)
    }

    fn common(&mut self, focus: &[Item], other: &[Item], exclude: bool, id: Id) -> Result<Items> {
        let index = self.index_for(other, focus.len());
        let mut result = Different::default();
        for item in focus {
            self.check_limits(id, result.items.len(), result.items.len() + other.len())?;
            if exclude {
                if !self.holds(other, index.as_ref(), item)? {
                    result.items.push(item.clone());
                }
            } else if !self.has(&result, item)? && self.holds(other, index.as_ref(), item)? {
                self.push(item, &mut result);
            }
        }
        Ok(result.items)
    }

    fn is_function(&self, focus: &[Item], id: Id) -> Result<Items> {
        let [item] = focus else { return Ok(Items::new()) };
        let parameter = &self.e[self.e[id].parameters()[0]];
        let wrong = |index: &str| {
            let found = parameter.kind.name();
            fail!(self.engine, self.e, id, "FHIRPATH_PARAM_WRONG", found, index, "is")
        };
        if !matches!(parameter.kind, Kind::Name(_)) {
            return Err(wrong("0"));
        }
        if parameter.inner.is_some_and(|i| !matches!(self.e[i].kind, Kind::Name(_))) {
            return Err(wrong("1"));
        }
        let name = type_text(self.e, self.e[id].parameters()[0]);
        let Some(resolved) = self.engine.resolve_type_name(&name) else { return Ok(one(false)) };
        Ok(one(if let Some(name) = resolved.strip_prefix("System.") {
            let found = item.is_system().then(|| self.system_name(item)).unwrap_or_default();
            found == name || found == "Date" && name == "DateTime"
        } else {
            resolved.starts_with("FHIR.") && self.is_of_type(item, &resolved, true)
        }))
    }

    fn of_type(&self, focus: &[Item], id: Id, single: bool) -> Result<Items> {
        let resolved = self.known_type(&type_text(self.e, self.e[id].parameters()[0]))?;
        if single {
            self.check_single_as(focus.len(), self.e.text(id))?;
            if resolved.starts_with("CDA.") {
                return Ok(Items::new());
            }
        }
        let wanted = focus.iter().filter(|i| self.is_of_type(i, &resolved, false));
        Ok(wanted.cloned().collect())
    }

    fn iif(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        if focus.len() > 1 {
            return Err(self.no_collection("iif", focus.len(), id));
        }
        let parameters = self.e[id].parameters();
        let condition = match focus.first() {
            Some(item) => self.execute(&env.on(item), focus, parameters[0], true)?,
            None => self.execute(env, focus, parameters[0], true)?,
        };
        let branch = if self.truth(&condition, id)? == Some(true) { 1 } else { 2 };
        match parameters.get(branch) {
            Some(p) => self.execute(env, focus, *p, true),
            None => Ok(Items::new()),
        }
    }

    fn coalesce(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        for p in self.e[id].parameters() {
            let found = self.execute(env, focus, *p, true)?;
            if !found.is_empty() {
                return Ok(found);
            }
        }
        Ok(Items::new())
    }

    fn check(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let parameters = self.e[id].parameters();
        let found = self.execute(env, focus, parameters[0], true)?;
        if !self.engine.to_bool(&found) {
            let message = self.execute(env, focus, parameters[1], true)?;
            let message = self.first_text(&message)?;
            return Err(fail!(self.engine, self.e, id, "FHIRPATH_CHECK_FAILED", message));
        }
        Ok(crate::budget::copy(focus))
    }

    fn on_string(&self, focus: &[Item], function: Function) -> Result<Items> {
        // JAVA-BUG(several-items-where-one-is-asked): more than one is nothing here, the first alone or false in others.
        // Right would be an error in all of them.
        let [item] = focus else { return Ok(Items::new()) };
        let found = match function {
            Function::Trim => item.text(self.model).map(Cow::into_owned),
            _ if self.is_text(item) => self.text(item)?,
            _ => None,
        };
        let Some(s) = found else { return Ok(Items::new()) };
        Ok(match function {
            Function::Trim => one(s.trim_matches(|c| c <= ' ')),
            Function::Length => one(utf16_len(&s) as i32),
            Function::ToChars => crate::budget::collect(units::each(&s).into_iter().map(Item::from)),
            _ if s.is_empty() => Items::new(),
            Function::Lower => one(characters::lower(&s)),
            _ => one(characters::upper(&s)),
        })
    }

    fn index_of(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        let part = self.parameter(env, id, 0)?;
        if part.is_empty() {
            return Ok(Items::new());
        }
        let part = self.join(&part)?;
        if part.is_empty() {
            return Ok(one(0));
        }
        if !self.is_text(item) {
            return Ok(Items::new());
        }
        let Some(s) = self.text(item)? else { return Ok(one(0)) };
        Ok(one(units::find(&s, &part).map_or(-1, |i| i as i32)))
    }

    fn substring(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        if focus.is_empty() {
            return Ok(Items::new());
        }
        let start = self.parameter(env, id, 0)?;
        let Some(start) = start.first() else { return Ok(Items::new()) };
        let start = self.integer(start)?;
        let mut length = i32::MAX;
        if self.e[id].parameters().len() == 2 {
            if let Some(found) = self.parameter(env, id, 1)?.first() {
                let whole = found.is_primitive(self.model)
                    && found.text(self.model).is_some_and(|t| is_integer(&t));
                if !whole {
                    return Ok(Items::new());
                }
                length = self.integer(found)?;
            }
        }
        let [item] = focus else { return Ok(Items::new()) };
        let Some(s) = self.text(item)?.filter(|_| self.is_text(item)) else {
            return Ok(Items::new());
        };
        let units: Vec<u16> = units::units(&s).collect();
        let Some(rest) = usize::try_from(start).ok().and_then(|i| units.get(i..)) else {
            return Ok(Items::new());
        };
        if rest.is_empty() {
            return Ok(Items::new());
        }
        let end = usize::try_from(length).unwrap_or(0).min(rest.len());
        Ok(one(units::text(rest[..end].iter().copied())))
    }

    fn has_part(
        &mut self,
        env: &Env,
        focus: &[Item],
        id: Id,
        function: Function,
    ) -> Result<Option<bool>> {
        let part = self.parameter(env, id, 0)?;
        let text = self.join(&part)?;
        let Some(item) = focus.first().filter(|_| !part.is_empty()) else { return Ok(None) };
        if function == Function::Contains && (focus.len() != 1 || part.len() != 1) {
            return Ok(None);
        }
        if text.is_empty() {
            return Ok(Some(true));
        }
        if !self.is_text(item) {
            return Ok(None);
        }
        let Some(s) = self.text(item)? else { return Ok(Some(false)) };
        Ok(Some(match function {
            Function::StartsWith => units::starts_with(&s, &text),
            Function::EndsWith => focus.len() == 1 && units::ends_with(&s, &text),
            _ => units::find(&s, &text).is_some(),
        }))
    }

    fn matches(
        &mut self,
        env: &Env,
        focus: &[Item],
        id: Id,
        function: Function,
    ) -> Result<Option<bool>> {
        let full = function == Function::MatchesFull;
        let found = self.parameter(env, id, 0)?;
        let pattern = self.join(&found)?;
        if !full && (focus.is_empty() || found.is_empty()) {
            return Ok(None);
        }
        let [item] = focus else { return Ok(Some(false)) };
        // JAVA-BUG(empty-text-in-matches): an empty pattern matches nothing, and no pattern an empty text. Right would be
        // to ask the pattern.
        if pattern.is_empty() {
            return Ok(Some(false));
        }
        if !self.is_text(item) {
            return Ok(None);
        }
        let Some(s) = self.text(item)?.filter(|s| !s.is_empty()) else { return Ok(Some(false)) };
        let regex = self.engine.regexes.get(&format!("(?s){pattern}"))?;
        let found = if full { regex.matches(&s) } else { regex.find(&s) };
        Ok(Some(found.map_err(|e| timeout(e, &pattern))?))
    }

    fn replace_matches(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let pattern_items = self.parameter(env, id, 0)?;
        let pattern = self.join(&pattern_items)?;
        let with_items = self.parameter(env, id, 1)?;
        let with = self.join(&with_items)?;
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        if pattern_items.is_empty() || with_items.is_empty() {
            return Ok(Items::new());
        }
        let text = self.text(item)?;
        if focus.len() > 1 || pattern.is_empty() {
            // An element without a value gives a string without one.
            return Ok(one(text.map_or(Data::NoValue("string"), |t| Data::Text("string", t.into()))));
        }
        let Some(s) = text.filter(|_| self.is_text(item)) else { return Ok(Items::new()) };
        let regex = self.engine.regexes.get(&pattern)?;
        let replaced = regex.replace_all(&s, &with, MAX_STRING_LENGTH);
        match replaced.map_err(|e| timeout(e, &pattern))? {
            Some(s) => Ok(one(s)),
            None => {
                let limit = MAX_STRING_LENGTH.to_string();
                Err(fail!(self.engine, self.e, id, "FHIRPATH_STRING_TOO_LONG", limit))
            }
        }
    }

    fn replace(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let part_items = self.parameter(env, id, 0)?;
        let part = self.join(&part_items)?;
        let with_items = self.parameter(env, id, 1)?;
        let with = self.join(&with_items)?;
        if focus.is_empty() || part_items.is_empty() || with_items.is_empty() {
            return Ok(Items::new());
        }
        let [item] = focus else { return Err(self.no_collection("replace", focus.len(), id)) };
        if !self.is_text(item) {
            return Ok(Items::new());
        }
        let s = self.text(item)?.unwrap_or_default();
        if s.is_empty() {
            return Ok(one(""));
        }
        let count = if part.is_empty() { utf16_len(&s) + 1 } else { units::count(&s, &part) };
        let length = utf16_len(&s) + count * utf16_len(&with);
        self.check_length(id, length.saturating_sub(count * utf16_len(&part)))?;
        Ok(one(units::replace(&s, &part, &with)))
    }

    fn split(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let part = self.parameter(env, id, 0)?;
        let has_text = part.first().is_none_or(|p| p.text(self.model).is_some());
        let part = self.first_text(&part)?;
        let [item] = focus else { return Ok(Items::new()) };
        let Some(s) = item.text(self.model) else { return Ok(Items::new()) };
        if !has_text {
            let text = "Cannot invoke \"String.length()\" because \"div\" is null";
            return Err(Error::new(text));
        }
        if part.is_empty() && !s.is_empty() {
            return Ok(crate::budget::collect(units::each(&s).into_iter().map(Item::from)));
        }
        if part.is_empty() {
            return Ok(one(""));
        }
        Ok(crate::budget::collect(units::split(&s, &part).into_iter().map(Item::from)))
    }

    fn join_strings(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        if focus.is_empty() {
            return Ok(Items::new());
        }
        let mut separator = String::new();
        if !self.e[id].parameters().is_empty() {
            let found = self.parameter(env, id, 0)?;
            separator = self.first_text(&found)?;
        }
        let texts: Vec<Cow<str>> = focus.iter().filter_map(|i| i.text(self.model)).collect();
        let length: usize = texts.iter().map(|t| utf16_len(t)).sum();
        self.check_length(id, length + focus.len() * utf16_len(&separator))?;
        Ok(one(units::joined(texts.join(&separator))))
    }

    fn recode(&mut self, env: &Env, focus: &[Item], id: Id, function: Function) -> Result<Items> {
        let format = self.parameter(env, id, 0)?;
        let format = self.first_text(&format)?;
        let [item] = focus else { return Ok(Items::new()) };
        let Some(s) = item.text(self.model) else { return Ok(Items::new()) };
        let bytes = |b: std::result::Result<Vec<u8>, String>| {
            Ok::<_, Error>(crate::utf8::decode(&b?).into_owned())
        };
        let result = match (function, format.as_str()) {
            (Function::Encode, "hex") => units::written(&s).bytes().map(|b| format!("{b:02X}")).collect(),
            (Function::Encode, "base64") => text::encode_base64(units::written(&s).as_bytes(), false),
            (Function::Encode, "urlbase64") => text::encode_base64(units::written(&s).as_bytes(), true),
            (Function::Decode, "hex") => bytes(decode_hex(&s))?,
            (Function::Decode, "base64") => {
                let valid = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
                let digits: String = s.chars().filter(valid).collect();
                bytes(text::decode_base64(&digits, false))?
            }
            (Function::Decode, "urlbase64") => bytes(text::decode_base64(&s, true))?,
            (Function::Escape, "html") => text::escape_xml(&s),
            (Function::Escape, "json") => text::escape_json(&s),
            (Function::Escape, "url") => text::url_encode(&units::written(&s)),
            (Function::Escape, "md") => text::escape_markdown(&s),
            (Function::Unescape, "html") => text::unescape_xml(&s)?,
            (Function::Unescape, "json") => text::unescape_json(&s)?,
            (Function::Unescape, "url") => text::url_decode(&s)?,
            (Function::Unescape, "md") => text::unescape_markdown(&s),
            _ => return Ok(Items::new()),
        };
        if function != Function::Decode {
            self.check_length(id, utf16_len(&result))?;
        }
        Ok(one(result))
    }

    fn descendants(&mut self, focus: &[Item], id: Id) -> Result<Items> {
        let mut result = Items::new();
        let mut current = crate::budget::copy(focus);
        while !current.is_empty() {
            let mut added = Items::new();
            for item in &current {
                item.all_children(self.model, &mut added);
                self.check_limits(id, added.len(), 1)?;
            }
            crate::budget::extend(&mut result, added.iter().cloned());
            self.check_limits(id, result.len(), 1)?;
            current = added;
        }
        Ok(result)
    }

    fn member_of(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let url = self.parameter(env, id, 0)?;
        let ([url], [item]) = (url.as_slice(), focus) else { return Ok(Items::new()) };
        let url = url.text(self.model).unwrap_or_default();
        if !self.host.has_value_set(&url)? {
            return Ok(Items::new());
        }
        let coded = ["code", "string", "uri", "Coding", "CodeableConcept"];
        if !coded.contains(&item.type_name(self.model).as_ref()) {
            return Ok(Items::new());
        }
        Ok(maybe(self.membership(item, &url)?))
    }

    fn resolve(&mut self, focus: &[Item], id: Id) -> Result<Items> {
        let model = self.model;
        let mut result = Items::new();
        for item in focus {
            self.check_limits(id, 0, 1)?;
            let mut url = None;
            let mut identifier = None;
            if item.type_name(model) == "Reference" {
                if let Some(reference) = item.child(model, "reference") {
                    url = self.text(&reference)?;
                }
                identifier = item.child(model, "identifier").map(|i| Identifier {
                    system: i.child_text(model, "system"),
                    value: i.child_text(model, "value"),
                });
            } else if item.is_primitive(model) {
                url = item.text(model).map(Cow::into_owned);
            }
            if url.is_none() && identifier.is_none() {
                continue;
            }
            if let Some(wanted) = url.as_deref().and_then(|u| u.strip_prefix('#')) {
                crate::budget::extend(&mut result, self.contained(item, wanted)?);
            } else {
                // Java also takes a failure to resolve as finding nothing.
                let found = self.host.resolve_reference(url.as_deref(), identifier.as_ref(), item);
                crate::budget::extend(&mut result, found.ok().flatten());
            }
        }
        Ok(result)
    }

    fn contained(&self, item: &Item, wanted: &str) -> Result<Option<Item>> {
        if !self.host.is_there() {
            // No text: the name of a method.
            let call = "org.hl7.fhir.services.fhirpath.IHostApplicationServices.findContainingResource(Object, org.hl7.fhir.model.Base)";
            return Err(Error::new(null_call(call, "\"this.hostServices\"")));
        }
        let holder = self.host.containing_resource(item).or_else(|| self.focus.root.clone());
        let holder = holder.ok_or_else(|| {
            let call = "org.hl7.fhir.model.Base.getChildByName(String)";
            Error::new(format!("Cannot invoke \"{call}\" because \"containingResource\" is null"))
        })?;
        let mut all = Items::new();
        holder.children(self.model, "contained", &mut all);
        Ok(all.into_iter().find(|c| c.id(self.model).as_deref() == Some(wanted)))
    }

    fn extension(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let url = self.parameter(env, id, 0)?;
        let url = self.first_text(&url)?;
        let mut result = Items::new();
        for item in focus {
            let mut all = Items::new();
            item.children(self.model, "extension", &mut all);
            item.children(self.model, "modifierExtension", &mut all);
            for extension in all {
                let mut own = Items::new();
                extension.children(self.model, "url", &mut own);
                if self.join(&own)? == url {
                    result.push(extension);
                }
            }
        }
        Ok(result)
    }

    /// The parsed XHTML of an item: `None` if it has none, and an inner error if it is not valid.
    fn html(&self, item: &Item, allow_text: bool) -> Option<std::result::Result<Arc<XhtmlNode>, String>> {
        if let Item::Element(e) = item {
            if let Some(parsed) = &e.tree[e.id].xhtml {
                return Some(Ok(parsed.clone()));
            }
        }
        let name = item.type_name(self.model);
        let source = item.text(self.model);
        match (name.as_ref(), source) {
            // XHTML that could not be parsed counts as absent.
            ("xhtml", Some(source)) if !matches!(item, Item::Element(_)) => {
                let (document, _) = xhtml::parse(&source, None, true).ok()?;
                document.children.into_iter().find(|n| n.kind == xhtml::Kind::Element).map(|n| Ok(Arc::new(n)))
            }
            ("string", source) if allow_text => {
                let source = source.as_deref().unwrap_or("null");
                let div = format!("<div xmlns=\"http://www.w3.org/1999/xhtml\">{source}</div>");
                Some(xhtml::parse_fragment(&div).map(Arc::new))
            }
            _ => None,
        }
    }

    fn html_names(&self, focus: &[Item]) -> Result<Option<bool>> {
        let [item] = focus else { return Ok(None) };
        Ok(match self.html(item, true) {
            None => None,
            Some(Err(_)) => Some(false),
            Some(Ok(html)) => {
                let r6 = self.model.context.version.starts_with("6.");
                Some(has_known_names(&html, true) && (!r6 || has_content(&html)))
            }
        })
    }

    fn html_content(&self, focus: &[Item]) -> Result<bool> {
        let [item] = focus else { return Ok(false) };
        Ok(matches!(self.html(item, false), Some(Ok(html)) if has_content(&html)))
    }

    fn comparable(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<bool> {
        let model = self.model;
        let [a] = focus else { return Ok(false) };
        if a.type_name(model) != "Quantity" {
            return Ok(false);
        }
        let other = self.parameter(env, id, 0)?;
        let [b] = other.as_slice() else { return Ok(false) };
        if b.type_name(model) != "Quantity" {
            return Ok(false);
        }
        let child = |item: &Item, name: &str| item.only_child_text(model, name);
        let system = child(a, "system");
        if system.is_none() || system != child(b, "system") {
            return Ok(false);
        }
        let (Some(a), Some(b)) = (child(a, "code"), child(b, "code")) else { return Ok(false) };
        if a == b {
            return Ok(true);
        }
        Ok(system.as_deref() == Some(UCUM) && ucum::is_comparable(&a, &b).unwrap_or(false))
    }

    fn to_integer(&self, focus: &[Item]) -> Result<Items> {
        let s = self.join(focus)?;
        Ok(match s.as_str() {
            "true" => one(1),
            "false" => one(0),
            s if is_integer(s) => maybe(s.parse_number::<i32>().ok()),
            _ => Items::new(),
        })
    }

    fn to_decimal(&self, focus: &[Item]) -> Result<Items> {
        let s = self.join(focus)?;
        Ok(match s.as_str() {
            "true" => one(BigDecimal::one()),
            "false" => one(BigDecimal::zero()),
            s if is_decimal(s, true, false) && is_normal_text(s) => {
                // JAVA-BUG(sign-that-is-no-number): a sign alone passes the check above and fails here. Right would be no
                // result.
                let d = BigDecimal::parse(s).ok_or_else(|| Error::new("No digits found."))?;
                one(Data::Decimal(d, s.into()))
            }
            _ => Items::new(),
        })
    }

    fn to_text(&self, focus: &[Item], id: Id) -> Result<Items> {
        let mut result = Items::new();
        for item in focus {
            if item.is_primitive(self.model) || item.type_name(self.model) == "Quantity" {
                crate::budget::extend(&mut result, self.text(item)?.map(Item::from));
            }
        }
        if result.len() > 1 {
            return Err(self.no_collection("toString", result.len(), id));
        }
        Ok(result)
    }

    fn to_boolean(&self, focus: &[Item]) -> Result<Items> {
        let [item] = focus else { return Ok(Items::new()) };
        let found = match item.class() {
            Class::Boolean => return Ok(crate::budget::copy(focus)),
            Class::Integer => match self.integer(item)? {
                0 => Some(false),
                1 => Some(true),
                _ => None,
            },
            Class::Decimal => {
                let d = self.decimal(item)?;
                let is = |other: BigDecimal| d.compare(&other) == Ordering::Equal;
                is(BigDecimal::one()).then_some(true).or(is(BigDecimal::zero()).then_some(false))
            }
            Class::String => match item.text(self.model) {
                // JAVA-BUG(strings-that-are-converted): only these two. Right would be also t, yes, y, 1 and 1.0, and
                // their opposites.
                Some(t) if t.eq_ignore_ascii_case("true") => Some(true),
                Some(t) if t.eq_ignore_ascii_case("false") => Some(false),
                _ => None,
            },
            _ => None,
        };
        Ok(maybe(found))
    }

    fn to_quantity(&self, focus: &[Item]) -> Result<Items> {
        let [item] = focus else { return Ok(Items::new()) };
        if let Some(q) = item.quantity(self.model)? {
            return Ok(vec![Item::Value(Value { data: Data::Quantity(q), system: item.is_system() })]);
        }
        Ok(match item.class() {
            Class::String => maybe(item.text(self.model).map_or(Ok(None), |t| parse_quantity(&t))?),
            Class::Integer | Class::Decimal => one(unitless(self.decimal(item)?)),
            _ => Items::new(),
        })
    }

    fn check_convertible(&self, focus: &[Item], name: &str, id: Id) -> Result<()> {
        if focus.len() > 1 { Err(self.no_collection(name, focus.len(), id)) } else { Ok(()) }
    }

    fn to_date_time(&self, focus: &[Item]) -> Result<Items> {
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        let zone = self.engine.settings.zone;
        let parse = |s: &str| DateTime::parse(temporal::Kind::DateTime, s, zone);
        Ok(match (item.class(), item.text(self.model)) {
            (Class::DateTime, _) => vec![item.clone()],
            (Class::Date, Some(s)) => one(parse(&s)?),
            // Text in the right form can still be a date that does not exist.
            (Class::String, Some(s)) if self.is_date_time_text(&s)? => maybe(parse(&s).ok()),
            _ => Items::new(),
        })
    }

    fn is_date_time_text(&self, s: &str) -> Result<bool> {
        const PATTERN: &str = concat!(
            r"([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)",
            r"(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1])",
            r"(T([01][0-9]|2[0-3])(:[0-5][0-9](:([0-5][0-9]|60))?)?(\.[0-9]+)?",
            r"(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))?)?)?)?",
        );
        Ok(self.engine.regexes.get(PATTERN)?.matches(s)?)
    }

    /// The item as the text of a date, without any time.
    fn date_text(&self, item: &Item) -> Option<String> {
        let found = item.text(self.model)?;
        let is_time = item.has_type(self.model, &["dateTime", "instant"]);
        let date = if is_time { found.split('T').next().unwrap_or("") } else { &found };
        let usable = is_time || item.has_type(self.model, &["date"]) || item.is_text(self.model);
        (usable && text::is_date(date)).then(|| date.to_string())
    }

    fn converts(&self, focus: &[Item], function: Function) -> Result<bool> {
        const TIME: &str = concat!(
            r"(T)?([01][0-9]|2[0-3])(:[0-5][0-9](:([0-5][0-9]|60))?)?(\.[0-9]+)?",
            r"(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))?",
        );
        // JAVA-BUG(empty-input-of-single): nothing is false here. Right would be nothing.
        let [item] = focus else { return Ok(false) };
        let class = item.class();
        let string = item.text(self.model).filter(|_| class == Class::String);
        let number = matches!(class, Class::Integer | Class::Decimal);
        Ok(match function {
            Function::ConvertsToString => !matches!(class, Class::DateTime | Class::Time),
            Function::ConvertsToDate => self.date_text(item).is_some(),
            Function::ConvertsToInteger => {
                matches!(class, Class::Integer | Class::Boolean)
                    || string.is_some_and(|s| is_integer(&s))
            }
            Function::ConvertsToDecimal => {
                number
                    || class == Class::Boolean
                    || string.is_some_and(|s| is_decimal(&s, true, false) && is_normal_text(&s))
            }
            Function::ConvertsToBoolean => match string {
                Some(s) => matches!(s.to_lowercase().as_str(), "true" | "false"),
                None => class == Class::Boolean || number && !self.to_boolean(focus)?.is_empty(),
            },
            Function::ConvertsToQuantity => {
                number
                    || class == Class::Boolean
                    || item.quantity(self.model)?.is_some()
                    || string.map_or(Ok(None), |s| parse_quantity(&s))?.is_some()
            }
            Function::ConvertsToDateTime => {
                matches!(class, Class::DateTime | Class::Date)
                    || string.map_or(Ok(false), |s| self.is_date_time_text(&s))?
            }
            _ => {
                class == Class::Time
                    || string.map_or(Ok(false), |s| self.engine.regexes.get(TIME)?.matches(&s))?
            }
        })
    }

    /// The one number in the focus. Anything else gives nothing.
    fn one_number(&self, focus: &[Item], name: &str, id: Id) -> Result<Option<f64>> {
        self.check_singleton(focus, name, id)?;
        // JAVA-BUG(exception-that-is-not-thrown): the error for anything else is made and not thrown. Right would be to throw it.
        let Some(item) = focus.first().filter(|i| self.is_number(i)) else { return Ok(None) };
        self.to_real(item).map(Some)
    }

    fn to_real(&self, item: &Item) -> Result<f64> {
        let missing = "Cannot invoke \"String.trim()\" because \"in\" is null";
        let text = item.text(self.model).ok_or_else(|| Error::new(missing))?;
        text::parse_double(&text).ok_or_else(|| bad_double(&text))
    }

    fn real(&self, focus: &[Item], id: Id, name: &str, f: Real) -> Result<Items> {
        let number = self.one_number(focus, name, id)?;
        Ok(maybe(number.and_then(|n| BigDecimal::from_f64(f(n)))))
    }

    fn to_whole(&self, focus: &[Item], id: Id, name: &str, f: Real) -> Result<Items> {
        Ok(maybe(self.one_number(focus, name, id)?.map(|n| f(n) as i32)))
    }

    fn real_with(&mut self, env: &Env, focus: &[Item], id: Id, function: Function) -> Result<Items> {
        let name = function.code();
        let Some(number) = self.one_number(focus, name, id)? else { return Ok(Items::new()) };
        let other = self.parameter(env, id, 0)?;
        let other = match other.as_slice() {
            [] => return Ok(Items::new()),
            [only] => self.to_real(only)?,
            _ => return Err(self.many_values(name, "integer or decimal", id)),
        };
        let result = if function == Function::Log {
            number.ln() / other.ln()
        } else {
            number.powf(other)
        };
        Ok(maybe(BigDecimal::from_f64(result)))
    }

    fn abs(&self, focus: &[Item], id: Id) -> Result<Items> {
        self.check_singleton(focus, "abs", id)?;
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        if !self.is_number(item) && item.has_type(self.model, &["Quantity"]) {
            let missing = || Error::new(NO_ABSOLUTE_VALUE);
            let q = item.quantity(self.model)?.ok_or_else(missing)?;
            let value = q.value.as_ref().ok_or_else(missing)?;
            let data = Data::Quantity(Quantity { value: Some(value.abs()), ..(*q).clone() }.into());
            // Java's copy is not marked as a System value.
            return Ok(vec![Item::Value(Value { data, system: false })]);
        }
        // JAVA-BUG(integers-that-become-decimals): right would be an Integer for an Integer, here and for `power`.
        self.real(focus, id, "abs", f64::abs)
    }

    fn truncate(&self, focus: &[Item], id: Id) -> Result<Items> {
        self.check_singleton(focus, "truncate", id)?;
        let Some(item) = focus.first().filter(|i| self.is_number(i)) else {
            return Ok(Items::new());
        };
        let text = item.text(self.model).ok_or_else(|| Error::new("Cannot invoke \"String.contains(java.lang.CharSequence)\" because \"s\" is null"))?;
        // JAVA-BUG(minus-zero): of -0.5 this leaves "-0", which is not 0. Right would be 0.
        let whole = text.split('.').next().unwrap_or("");
        // Java makes an integer of the text, and the type wraps what the parser throws.
        let wrapped = || Error::new(format!("java.lang.NumberFormatException: {}", bad_number(whole).message));
        Ok(one(Data::integer(whole).ok_or_else(wrapped)?))
    }

    /// A parameter that is a number of digits.
    fn digits_parameter(&mut self, env: &Env, id: Id, name: &str) -> Result<Option<Items>> {
        if self.e[id].parameters().is_empty() {
            return Ok(None);
        }
        let found = self.parameter(env, id, 0)?;
        if found.len() != 1 {
            return Err(self.many_values(name, "integer", id));
        }
        Ok(Some(found))
    }

    fn round(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        self.check_singleton(focus, "round", id)?;
        let Some(item) = focus.first().filter(|i| self.is_number(i)) else {
            return Ok(Items::new());
        };
        let places = match self.digits_parameter(env, id, "round")? {
            Some(found) => self.integer(&found[0]).unwrap_or(-1),
            None => 0,
        };
        let number = self.decimal(item)?;
        let usable = (0..1000).contains(&places) && is_normal_size(&number);
        Ok(maybe(usable.then(|| number.round_to(i64::from(places)))))
    }

    fn boundary(&mut self, env: &Env, focus: &[Item], id: Id, function: Function) -> Result<Items> {
        let high = function == Function::HighBoundary;
        self.check_singleton(focus, function.code(), id)?;
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        let digits = match self.digits_parameter(env, id, "lowBoundary")? {
            Some(found) => Some(i64::from(self.integer(&found[0])?)),
            None => None,
        };
        let model = self.model;
        let of_number = |text: &str| {
            let Some(places) = usize::try_from(digits.unwrap_or(8)).ok().filter(|p| *p < 17) else { return Ok(None) };
            let boundary = text::decimal_boundary(text, places, high).map_err(bad_number)?;
            // Nothing is left of a number like `.5` without its decimal places, and that is no value.
            let number = match boundary.as_str() {
                "" => None,
                text => Some(BigDecimal::parse(text).ok_or_else(|| bad_decimal(text))?),
            };
            Ok::<_, Error>(Some((number, boundary)))
        };
        // Without a number, but only if the digits asked for are possible.
        let no_number = || match digits.unwrap_or(8) {
            0..17 => Err(Error::new(format!("Unable to calculate {} for a null decimal string", function.code()))),
            _ => Ok(()),
        };
        let name = item.type_name(model);
        if name.eq_ignore_ascii_case("Quantity") {
            let text = item.only_child_text(model, "value").filter(|t| !t.is_empty());
            let found = match text.as_deref() {
                Some(t) if is_normal_text(t) => of_number(t)?,
                Some(_) => None,
                None => no_number().map(|()| None)?,
            };
            if let Item::Element(e) = item {
                return Ok(maybe(found.map(|(_, text)| Item::Element(e.with_child_value("value", &text)))));
            }
            let quantity = item.quantity(model)?;
            return Ok(found.zip(quantity).map(|((value, _), q)| {
                let data = Data::Quantity(Quantity { value, ..(*q).clone() }.into());
                Item::Value(Value { data, system: false })
            }).into_iter().collect());
        }
        let is_number = matches!(name.as_ref(), "decimal" | "integer");
        let Some(value) = item.text(model).filter(|t| !(is_number && t.is_empty())) else {
            return match name.as_ref() {
                "decimal" | "integer" => no_number().map(|()| Items::new()),
                "date" | "dateTime" | "time" => Err(Error::new(NO_VALUE)),
                _ => Ok(Items::new()),
            };
        };
        let zone = self.engine.settings.zone;
        Ok(match name.as_ref() {
            "decimal" | "integer" if is_normal_text(&value) => {
                maybe(of_number(&value)?.map(|(number, text)| match number {
                    Some(number) => Data::Decimal(number, text.into()),
                    None => Data::NoValue("decimal"),
                }))
            }
            "date" | "dateTime" => {
                let default = if name == "date" { 10 } else { 17 };
                let text = temporal::date_boundary(&value, digits.unwrap_or(default), high)?;
                one(DateTime::parse(temporal::Kind::DateTime, &text, zone)?)
            }
            "time" => {
                let text = temporal::time_boundary(&value, digits.unwrap_or(9), high)?;
                one(Data::Time(text.into()))
            }
            _ => Items::new(),
        })
    }

    fn precision(&self, focus: &[Item], id: Id) -> Result<Items> {
        // The name in the message is Java's.
        self.check_singleton(focus, "highBoundary", id)?;
        let Some(item) = focus.first() else { return Ok(Items::new()) };
        let name = item.type_name(self.model);
        let Some(value) = item.text(self.model) else {
            let has_digits = ["decimal", "date", "dateTime", "time"].contains(&name.as_ref());
            return if has_digits { Err(Error::new(NO_VALUE)) } else { Ok(Items::new()) };
        };
        Ok(match name.as_ref() {
            "decimal" => one(text::decimal_places(&value) as i32),
            "date" | "dateTime" | "time" => one(temporal::digit_count(&value) as i32),
            _ => Items::new(),
        })
    }

    fn sort(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let mut items = crate::budget::copy(focus);
        timsort::sort(&mut items, &mut |a, b| self.sort_order(env, a, b, id))?;
        Ok(items)
    }

    fn sort_order(&mut self, env: &Env, a: &Item, b: &Item, id: Id) -> Result<Ordering> {
        self.check_limits(id, 0, 1)?;
        let e = self.e;
        let criteria = e[id].parameters();
        if criteria.is_empty() {
            return self.natural_order(Some(a), Some(b), None);
        }
        for p in criteria {
            // A sign in front of a criterion reverses it.
            let reversed = matches!(e[*p].kind, Kind::Unary);
            let key = if reversed { e[*p].next.unwrap_or(*p) } else { *p };
            let (x, y) = (self.sort_key(env, a, key)?, self.sort_key(env, b, key)?);
            let shown = e.text(key);
            let order = self.natural_order(x.as_ref(), y.as_ref(), Some(&shown))?;
            if order != Ordering::Equal {
                return Ok(if reversed { order.reverse() } else { order });
            }
        }
        Ok(Ordering::Equal)
    }

    fn sort_key(&mut self, env: &Env, item: &Item, key: Id) -> Result<Option<Item>> {
        let mut found = self.execute(&env.on(item), std::slice::from_ref(item), key, true)?;
        if found.len() > 1 {
            let id = "FHIRPATH_MUTIPLE_VALUES_IN_SORT";
            return Err(Error::new(msg!(id, self.e.text(key))));
        }
        Ok(found.pop())
    }

    fn natural_order(&self, a: Option<&Item>, b: Option<&Item>, key: Option<&str>) -> Result<Ordering> {
        let (a, b) = match (a, b) {
            (Some(a), Some(b)) => (a, b),
            // Missing values go last.
            (None, None) => return Ok(Ordering::Equal),
            (None, _) => return Ok(Ordering::Greater),
            (_, None) => return Ok(Ordering::Less),
        };
        let (x, y) = (a.type_name(self.model), b.type_name(self.model));
        let family = sort_family(&x).filter(|f| sort_family(&y) == Some(*f));
        let Some(family) = family else {
            let (x, y) = (x.as_ref(), y.as_ref());
            return Err(Error::new(match key {
                Some(key) => msg!("FHIRPATH_MUTIPLE_SORT_TYPE_PROBLEM", x, y, key),
                None => msg!("FHIRPATH_MUTIPLE_SORT_TYPE_PROBLEM_NATURAL", x, y),
            }));
        };
        // Java asks the first text to compare itself with the other.
        let texts = |a: &Item, b: &Item, first: &str| match (a.text(self.model), b.text(self.model)) {
            (Some(s), Some(t)) => Ok((s.into_owned(), t.into_owned())),
            (None, _) => Err(Error::new(format!("Cannot invoke \"String.compareTo(String)\" because \"{first}\" is null"))),
            (_, None) => Err(Error::new("Cannot read field \"value\" because \"anotherString\" is null")),
        };
        Ok(match family {
            "integer" => self.integer(a)?.cmp(&self.integer(b)?),
            "decimal" => self.to_real(a)?.total_cmp(&self.to_real(b)?),
            // True goes first.
            "boolean" => texts(b, a, "s2").map(|(t, s)| t.cmp(&s))?,
            _ => texts(a, b, "s1").map(|(s, t)| compare_text(&s, &t))?,
        })
    }

    fn has_template(&mut self, env: &Env, focus: &[Item], id: Id) -> Result<Items> {
        let url = self.parameter(env, id, 0)?;
        let url = self.join(&url)?;
        let (Some(sd), [item]) = (self.model.find_profile(&url, None), focus) else {
            return Ok(Items::new());
        };
        let mut found = false;
        for identifier in sd.source.list("identifier") {
            let value = identifier.str_at("value").unwrap_or("");
            if let Some(rest) = value.strip_prefix("urn:hl7ii:") {
                if let [root, extension] = rest.split(':').collect::<Vec<_>>().as_slice() {
                    found |= self.has_template_id(item, root, Some(extension));
                }
            } else if let Some(root) = value.strip_prefix("urn:oid:") {
                found |= self.has_template_id(item, root, None);
            }
        }
        Ok(one(found))
    }

    fn has_template_id(&self, item: &Item, root: &str, extension: Option<&str>) -> bool {
        let mut all = Items::new();
        item.children(self.model, "templateId", &mut all);
        all.iter().any(|t| {
            t.child_text(self.model, "root").as_deref() == Some(root)
                && t.child_text(self.model, "extension").as_deref() == extension
        })
    }
}

fn timeout(e: super::regex::Error, pattern: &str) -> Error {
    match e {
        super::regex::Error::Timeout => {
            Error::new(format!("Timeout evaluating regex: {pattern}"))
        }
        e => e.into(),
    }
}

/// Which types sort with which.
fn sort_family(name: &str) -> Option<&'static str> {
    Some(match name {
        "integer" | "unsignedInt" | "positiveInt" | "integer64" => "integer",
        "decimal" => "decimal",
        "boolean" => "boolean",
        "time" => "time",
        "date" | "dateTime" | "instant" => "date",
        "string" | "code" | "url" | "uri" | "uuid" | "oid" | "canonical" => "string",
        _ => return None,
    })
}

/// A number without exponent or trailing zeros, if the text is a number that can be written so.
fn canonical_number(text: &str) -> Option<String> {
    let number = BigDecimal::parse(text).filter(is_normal_size)?;
    Some(number.strip_trailing_zeros().to_plain_string())
}

fn decode_hex(s: &str) -> std::result::Result<Vec<u8>, String> {
    let units: Vec<u16> = units::units(s).collect();
    let length = units.len();
    // Java does not check the digits, and says it in two ways if the last one is missing.
    let digit = |u: u16| match char::from_u32(u.into()).unwrap_or_default() {
        c @ ('A'..='F' | 'a'..='f') => c.to_digit(16).unwrap_or_default() as i32,
        c @ '\u{ff21}'..='\u{ff26}' => c as i32 - 0xff21 + 10,
        c @ '\u{ff41}'..='\u{ff46}' => c as i32 - 0xff41 + 10,
        c => text::digit(c).map_or(-1, |d| d as i32),
    };
    if length % 2 == 1 {
        return Err(match units.iter().all(|u| *u < 256) {
            true => format!("String index out of range: {length}"),
            false => format!("index {length}, length {length}"),
        });
    }
    Ok(units.chunks(2).map(|p| ((digit(p[0]) << 4) + digit(p[1])) as u8).collect())
}

fn unitless(value: BigDecimal) -> Quantity {
    Quantity {
        value: Some(value),
        comparator: None,
        unit: Some("1".into()),
        system: Some(UCUM.into()),
        code: Some("1".into()),
    }
}

/// Reads a number that may be followed by a quoted UCUM unit or a calendar unit. Java takes a text such as `-` for a
/// number, and then fails to read it.
pub fn parse_quantity(text: &str) -> Result<Option<Quantity>> {
    let text = text.trim_matches(|c| c <= ' ');
    let is_number = |s: &str, exponent| is_decimal(s, exponent, false) && is_normal_text(s);
    let number = |s: &str| BigDecimal::parse(s).ok_or_else(|| Error::new(decimal_error(s)));
    let Some((value, unit)) = text.split_once(' ') else {
        return is_number(text, true).then(|| number(text).map(unitless)).transpose();
    };
    let (value, unit) = (value.java_trim(), unit.java_trim());
    if !is_number(value, false) {
        return Ok(None);
    }
    let (code, unit) = match unit {
        // Java prints a calendar year or month from a string as the UCUM unit.
        "year" | "years" => ("a", "a"),
        "month" | "months" => ("mo", "mo"),
        "week" | "weeks" => ("wk", unit),
        "day" | "days" => ("d", unit),
        "hour" | "hours" => ("h", unit),
        "minute" | "minutes" => ("min", unit),
        "second" | "seconds" => ("s", unit),
        "millisecond" | "milliseconds" => ("ms", unit),
        _ => {
            let Some(quoted) = unit.strip_prefix('\'').and_then(|u| u.strip_suffix('\'')) else { return Ok(None) };
            (quoted, quoted)
        }
    };
    let set = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
    let (code, unit) = (set(code), set(unit));
    Ok(Some(Quantity { value: Some(number(value)?), comparator: None, unit, system: Some(UCUM.into()), code }))
}

fn has_content(html: &XhtmlNode) -> bool {
    let text = html.content.as_deref().filter(|_| html.kind == xhtml::Kind::Text);
    text.is_some_and(|t| !t.trim_matches(|c| c <= ' ').is_empty())
        || html.is_element("img")
        || html.children.iter().any(has_content)
}

/// Whether a narrative only has the elements and attributes that FHIR allows. A `p` can only hold
/// inline content.
fn has_known_names(html: &XhtmlNode, block: bool) -> bool {
    const INLINE: [&str; 25] = [
        "a", "span", "b", "em", "i", "strong", "small", "big", "q", "var", "abbr", "acronym",
        "cite", "kbd", "sub", "sup", "code", "samp", "img", "map", "area", "br", "tt", "dfn", "bdo",
    ];
    const BLOCK: [&str; 28] = [
        "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "hr", "address", "ul", "ol",
        "li", "dl", "dt", "dd", "pre", "table", "caption", "colgroup", "col", "thead", "tr", "tfoot",
        "tbody", "th", "td",
    ];
    const ATTRIBUTES: [&str; 22] = [
        "title", "style", "class", "id", "lang", "xml:lang", "xml:space", "dir", "accesskey",
        "tabindex", "span", "width", "align", "valign", "char", "charoff", "abbr", "axis", "headers",
        "scope", "rowspan", "colspan",
    ];
    const OWN_ATTRIBUTES: [&str; 35] = [
        "a.href", "a.name", "img.src", "img.border", "div.xmlns", "blockquote.cite", "q.cite",
        "a.charset", "a.type", "a.hreflang", "a.rel", "a.rev", "a.shape", "a.coords", "img.alt",
        "img.longdesc", "img.height", "img.width", "img.usemap", "img.ismap", "map.name",
        "area.shape", "area.coords", "area.href", "area.nohref", "area.alt", "table.summary",
        "table.width", "table.border", "table.frame", "table.rules", "table.cellspacing",
        "table.cellpadding", "pre.space", "td.nowrap",
    ];
    match html.kind {
        xhtml::Kind::Comment => !html.content.as_deref().unwrap_or("").starts_with("DOCTYPE"),
        xhtml::Kind::Element => {
            let name = html.name.as_str();
            let known = INLINE.contains(&name) || block && BLOCK.contains(&name);
            let allowed = |a: &str| {
                a.starts_with("xmlns")
                    || ATTRIBUTES.contains(&a)
                    || OWN_ATTRIBUTES.contains(&format!("{name}.{a}").as_str())
            };
            known
                && html.attributes.java_order().iter().all(|(a, _)| allowed(a))
                && html.children.iter().all(|c| has_known_names(c, block && name != "p"))
        }
        _ => true,
    }
}
