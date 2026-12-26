//! `ProfileUtilities.sortDifferential`: puts the elements of a differential in the order of the
//! base, going into the definitions of types where the differential does.

use super::element::*;
use super::{Found, Session};
use crate::chain::try_chain;
use crate::definitions::{is_absolute_url, type_url, unclear_code, working_code, ElementDefinition, StructureDefinition, TypeRef, NULL};
use crate::msg;
use std::sync::Arc;

type Elements = Arc<Vec<Arc<ElementDefinition>>>;

/// An element with those inside it. Elements that the differential skips have no definition.
struct Item {
    path: String,
    definition: Option<Arc<ElementDefinition>>,
    children: Vec<Item>,
    base_index: usize,
}

/// Where to look up the order of an element's children.
struct Order {
    sd: Arc<StructureDefinition>,
    elements: Elements,
    /// Replaces the first `prefix` characters of a path to give one in `elements`.
    base: String,
    prefix: usize,
}

pub fn sort_differential(
    session: &Session,
    base: &Arc<StructureDefinition>,
    derived: &StructureDefinition,
    report_changes: bool,
    errors: &mut Vec<String>,
) -> Result<Vec<Arc<ElementDefinition>>, String> {
    let elements = &derived.differential;
    let Some(first) = elements.first() else { return Ok(Vec::new()) };
    if !first.has_path() {
        return Err(no_path("contains(java.lang.CharSequence)"));
    }
    let is_nested = first.path.contains('.');
    let mut root = Item {
        path: first.path.split('.').next().unwrap_or_default().to_string(),
        definition: (!is_nested).then(|| first.clone()),
        children: Vec::new(),
        base_index: 0,
    };
    build(&mut root, usize::from(!is_nested), elements)?;
    let order = Order {
        sd: base.clone(),
        elements: base.elements_or_none().clone(),
        base: String::new(),
        prefix: 0,
    };
    sort(session, &mut root, &order)?;
    let mut sorted = Vec::with_capacity(elements.len());
    write(&root, &mut sorted);
    if report_changes {
        report(elements, &sorted, errors);
    }
    // JAVA-BUG(empty-path-in-r6): an element whose path is empty text finds no place, and is left out of the
    // differential. The snapshot is made without it, and nobody is told. Right would be an error that the element has no
    // path.
    if sorted.len() != elements.len() {
        errors.push("Sort failed: counts differ; at least one of the paths in the differential is illegal".into());
    }
    Ok(sorted)
}

fn report(old: &[Arc<ElementDefinition>], new: &[Arc<ElementDefinition>], errors: &mut Vec<String>) {
    if old.len() != new.len() {
        let print = |l: &[Arc<ElementDefinition>]| {
            l.iter().map(|e| e.id_or_path().to_string()).collect::<Vec<_>>().join(", ")
        };
        let (was, now) = (old.len(), new.len());
        errors.push(format!(
            "The diff list size changed when sorting - was {was} is now {now} [{}]/[{}]",
            print(old),
            print(new)
        ));
        return;
    }
    let moved = old.iter().zip(new).position(|(o, n)| o.path != n.path);
    if let Some(i) = moved {
        let id = old[i].id_or_path();
        errors.push(format!("The element {id} @diff[{i}] is out of order (and maybe others after it)"));
    }
}

fn build(parent: &mut Item, mut at: usize, elements: &[Arc<ElementDefinition>]) -> Result<usize, String> {
    let prefix = format!("{}.", parent.path);
    while let Some(e) = elements.get(at) {
        crate::budget::look();
        if !e.has_path() {
            return Err(no_path("startsWith(String)"));
        }
        let Some(rest) = e.path.strip_prefix(&prefix) else { break };
        if rest.is_empty() {
            let length = prefix.encode_utf16().count();
            return Err(format!("begin {}, end {length}, length {length}", length + 1));
        }
        let is_deeper = rest.get(1..).is_some_and(|r| r.contains('.'));
        let path = match is_deeper {
            true => format!("{prefix}{}", rest.split('.').next().unwrap_or_default()),
            false => e.path.clone(),
        };
        let definition = (!is_deeper).then(|| e.clone());
        let mut child = Item { path, definition, children: Vec::new(), base_index: 0 };
        at = build(&mut child, at + usize::from(!is_deeper), elements)?;
        parent.children.push(child);
    }
    Ok(at)
}

/// What Java says about an element without a path, which it meets here before it checks them.
pub(super) fn no_path(called: &str) -> String {
    let path = "org.hl7.fhir.model.core.ElementDefinition.getPath()";
    format!("Cannot invoke \"String.{called}\" because the return value of \"{path}\" is null")
}

fn write(item: &Item, out: &mut Vec<Arc<ElementDefinition>>) {
    out.extend(item.definition.clone());
    item.children.iter().for_each(|c| write(c, out));
}

fn sort(session: &Session, item: &mut Item, order: &Order) -> Result<(), String> {
    // The first comparison of Java's sort asks for the place of the second one first: it is the one that Java names if both fail.
    let n = item.children.len();
    for i in [1, 0].into_iter().chain(2..n).filter(|i| *i < n) {
        item.children[i].base_index = order.find(&item.children[i].path)?;
    }
    item.children.sort_by_key(|c| c.base_index);
    for child in &mut item.children {
        if !child.children.is_empty() {
            if let Some(order) = order.inside(session, child)? {
                sort(session, child, &order)?;
            }
        }
    }
    Ok(())
}

impl Order {
    /// The index of an element in the base; 0 if it is not there.
    fn find(&self, path: &str) -> Result<usize, String> {
        const LIMIT: usize = 10;
        let place = |p: &str| format!("{}{}", self.base, p.get(self.prefix..).unwrap_or_default());
        let mut path = path.to_string();
        let mut actual = place(&path);
        let mut redirects = 0;
        let mut i = 0;
        while let Some(e) = self.elements.get(i) {
            crate::budget::look();
            let p = &e.path;
            if !e.has_path() {
                return Err("Cannot invoke \"String.equals(Object)\" because \"p\" is null".into());
            }
            let named = |choice: &str, name: &str| {
                let rest = stem(choice).and_then(|s| name.strip_prefix(s));
                rest.is_some_and(|r| !r.contains('.'))
            };
            if *p == actual || (stem(&actual).is_none() && named(p, &actual)) || named(&actual, p) {
                return Ok(i);
            }
            if let (Some(rest), Some(reference)) = (path.strip_prefix(&format!("{p}.")), &e.content_reference) {
                let Some(second) = reference.chars().nth(1) else {
                    return Err(format!("begin 1, end 2, length {}", reference.encode_utf16().count()));
                };
                let id = reference.rsplit('#').next().unwrap_or(reference);
                let has_type = reference.starts_with("http:") || !second.is_lowercase();
                let target = match has_type {
                    true => format!("{id}.{rest}"),
                    // Early versions leave the type out of references.
                    false => format!("{}.{id}.{rest}", path.split('.').next().unwrap_or_default()),
                };
                actual = place(&target);
                redirects += 1;
                if redirects > LIMIT {
                    return Err(format!("Internal recursion detection: find() loop path recursion > {LIMIT} - check paths are valid (for path {actual}/{path})"));
                }
                path = actual.clone();
                i = 0;
            }
            i += 1;
        }
        Ok(0)
    }

    fn of(found: Found, base: &str, item: &Item) -> Order {
        let base = if is_absolute_url(base) { url_tail(base) } else { base };
        Order {
            elements: found.sd.elements_or_none().clone(),
            base: base.to_string(),
            prefix: item.path.len(),
            sd: found.sd,
        }
    }

    /// The order of what is inside an element. `None` if a profile that gives it is not known.
    fn inside(&self, session: &Session, item: &Item) -> Result<Option<Order>, String> {
        // Java fails on a profile that has no snapshot.
        let missing = || format!("Index {} out of bounds for length {}", item.base_index, self.elements.len());
        let ed = self.elements.get(item.base_index).ok_or_else(missing)?;
        let package = self.sd.package.as_deref();
        let find = |url: &str| session.find_profile(url, package);
        let stated = item.definition.as_ref().map(|d| d.types.as_slice()).unwrap_or_default();
        let code_of = |t: &TypeRef| match unclear_code(&t.source) {
            Some((text, true)) => Err(session.fatal(text)),
            Some((text, false)) => Err(text),
            None => Ok(working_code(&t.source).map(str::to_string)),
        };
        let is_nothing = |what: &str| format!("Cannot invoke \"String.equals(Object)\" because {what} is null");
        let known_code = |t: &TypeRef| {
            let of = "org.hl7.fhir.model.core.ElementDefinition$TypeRefComponent.getWorkingCode()";
            code_of(t)?.ok_or_else(|| is_nothing(&format!("the return value of \"{of}\"")))
        };
        let first = match ed.types.first() {
            Some(t) => code_of(t)?.ok_or_else(|| is_nothing("\"code\""))?,
            None => String::new(),
        };
        let first = first.as_str();
        let find_type = |code: &str| -> Result<Found, String> {
            let id = "Unable_to_resolve_profile__in_element_";
            // Java names the first type of the base, also if it looks for the one that the element states.
            find(&type_url(code))?.ok_or_else(|| msg!(id, type_url(first), &ed.path))
        };
        let is_abstract = matches!(first, "Element" | "BackboneElement" | "Resource" | "DomainResource");
        if ed.types.is_empty() || is_abstract || first == ed.path {
            let profiles = stated.first().map(|t| t.profiles.as_slice()).unwrap_or_default();
            if first != "Resource" || profiles.is_empty() {
                return Ok(Some(Order {
                    sd: self.sd.clone(),
                    elements: self.elements.clone(),
                    base: self.base.clone(),
                    prefix: self.prefix,
                }));
            }
            if profiles.len() > 1 {
                let id = "Unhandled_situation_resource_is_profiled_to_more_than_one_option__cannot_sort_profile";
                return Err(msg!(id));
            }
            let first = stated[0].source_in_snapshot(&profiles[0], &self.sd)?.and_then(|sd| sd.package.as_deref());
            for f in try_chain(session.find_profile(&profiles[0], first)?, |f| session.find_base(&f.sd)) {
                let f = f?;
                if !f.sd.constraint {
                    let base = f.sd.type_name.clone();
                    return Ok(Some(Order::of(f, &base, item)));
                }
            }
            return Ok(None);
        }
        let resolve = |code: &str| -> Result<String, String> {
            let found = if is_absolute_url(code) { find(code)? } else { None };
            Ok(found.map_or_else(|| code.to_string(), |f| f.sd.type_name.clone()))
        };
        if let ("Extension", [only]) = (first, stated) {
            if let Some(url) = only.profiles.first() {
                let base = resolve(first)?;
                return Ok(find(url)?.map(|f| Order::of(f, &base, item)));
            }
        }
        if ed.types.len() == 1 && first != "*" {
            let base = resolve(first)?;
            return Ok(Some(Order::of(find_type(first)?, &base, item)));
        }
        if let [only] = stated {
            let code = code_of(only)?.unwrap_or_else(|| NULL.into());
            return Ok(Some(Order::of(find_type(&code)?, &code, item)));
        }
        if stem(&ed.path).is_some() && stem(&item.path).is_none() {
            let name = tail(&ed.path);
            let suffix = tail(&item.path).get(name.len() - 3..).unwrap_or_default();
            let lower = uncapitalize(suffix);
            let type_name = if session.context.is_primitive(&lower) { &lower } else { suffix };
            let found = find(&type_url(type_name))?;
            let found = found.ok_or_else(|| session.fatal(msg!("Unable_to_find_profile__at_", type_name, &ed.id)))?;
            return Ok(Some(Order::of(found, type_name, item)));
        }
        // Whether all are references, if the first one is.
        let all_references = |types: &[TypeRef]| -> Result<Option<bool>, String> {
            for (i, t) in types.iter().enumerate() {
                if known_code(t)? != "Reference" {
                    return Ok((i > 0).then_some(false));
                }
            }
            Ok((!types.is_empty()).then_some(true))
        };
        let on_reference = match (all_references(stated)?, stated.is_empty()) {
            (Some(all), _) => {
                let id = "Cant_have_children_on_an_element_with_a_polymorphic_type__you_must_slice_and_constrain_the_types_first_sortElements_";
                Some((all, id))
            }
            (None, true) => all_references(&ed.types)?.map(|all| (all, "Not_handled_yet_sortElements_")),
            _ => None,
        };
        match on_reference {
            Some((true, _)) => Ok(Some(Order::of(find_type(first)?, first, item))),
            Some((false, id)) => Err(session.fatal(msg!(id, &ed.path, type_code(ed.source.list("type"))))),
            // Only extensions can be constrained here.
            None => Ok(Some(Order::of(find_type("Element")?, "Element", item))),
        }
    }
}
