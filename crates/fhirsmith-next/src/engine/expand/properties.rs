//! Property selection and declaration order for expansion rows.
use super::*;

fn conflicting_uri(code: &str, old: &str, new: &str) -> TxError {
    let id = "VS_EXP_PROPERTY_URI_MISMATCH";
    TxError::new(
        422,
        "invalid",
        crate::engine::translate_message(None, id, &[code, old, new]).unwrap(),
    )
    .with_terminology("invalid-data", id)
}

pub(super) type Ranks<'a> = HashMap<&'a str, usize>;

pub(super) fn ranks(names: &[String]) -> Ranks<'_> {
    let mut order = HashMap::with_capacity(names.len());
    for (i, name) in names.iter().enumerate() {
        order.entry(name.as_str()).or_insert(i);
    }
    order
}

fn selector_rank(requested: &Ranks<'_>, uris: &HashMap<String, String>, code: &str) -> usize {
    let rank = |name: &str| requested.get(name).copied().unwrap_or(usize::MAX);
    let mut first = rank(code);
    if let Some(uri) = uris.get(code) {
        first = first.min(rank(uri));
    }
    if code == "definition" {
        first = first.min(rank("http://hl7.org/fhir/concept-properties#definition"));
    }
    first
}

/// Only edition metadata is shared across rows. Stored declarations and
/// extension-provided URIs are specific to a member, even in the same group.
#[derive(Default)]
pub(super) struct Projection<'a> {
    group: Option<(&'a View, &'a str, &'a str)>,
    edition: Option<&'a crate::edition::Config>,
    listed: Option<Ranks<'a>>,
    uris: HashMap<String, Option<String>>,
}

impl<'a> Projection<'a> {
    fn bind(&mut self, view: &'a View, key: &'a Key) {
        if self.group.is_some_and(|(old, system, version)| {
            std::ptr::eq(old, view) && system == key.system && version == key.version
        }) {
            return;
        }
        self.group = Some((view, &key.system, &key.version));
        self.edition = view.edition_config(&key.system, &key.version);
        self.listed = self
            .edition
            .and_then(|c| c.expansion_listed.as_deref())
            .map(ranks);
        self.uris.clear();
    }
}

pub(super) fn project<'a>(
    cfg: &HydrateConfig<'a>,
    state: &mut HydrateState<'a>,
    m: &'a Member,
    f: &Fact,
    native: bool,
    sct_normal_forms: &HashMap<Key, (Option<String>, Option<String>)>,
) -> Tx<(Vec<Value>, Vec<WireProp>)> {
    let HydrateConfig {
        node,
        sort_prop,
        want_definition,
        need_normal_form,
        need_normal_form_terse,
        ..
    } = *cfg;
    let HydrateState {
        declarations,
        declared,
        used_properties,
        sort_props,
        projection,
        ..
    } = state;
    let requested = &cfg.requested;
    let props_all = requested.contains_key("*");
    let a = m.annotation.as_deref().unwrap_or(&Value::Null);
    let is_stored = m.is_stored();
    let bound = m.source.as_deref().unwrap_or(&node.view);
    let member_declarations = m
        .stored_declarations
        .as_deref()
        .unwrap_or(&node.declarations);
    projection.bind(bound, &m.key);
    let edition = projection.edition;
    let listed = &projection.listed;
    let mut property_uri = |code: &str| {
        if let Some(uri) = projection.uris.get(code) {
            return uri.clone();
        }
        let uri = bound
            .property_uri(&m.key.system, ver(&m.key.version), code)
            .or_else(|| edition.and_then(|c| c.property_uris.get(code).cloned()));
        projection.uris.insert(code.to_owned(), uri.clone());
        uri
    };
    let mut resolve_uri = |code: &str| {
        property_uri(code)
            .or_else(|| {
                member_declarations
                    .get(code)
                    .and_then(|p| field(p, "uri"))
                    .map(str::to_owned)
            })
            .or_else(|| {
                let name = match code {
                    "weight" => "itemWeight",
                    "order" | "label"
                        if bound.property_declared(&m.key.system, ver(&m.key.version), code) =>
                    {
                        return None;
                    }
                    "status" | "definition" | "order" | "label" => code,
                    _ => return None,
                };
                if code == "weight"
                    && bound.property_declared(&m.key.system, ver(&m.key.version), code)
                {
                    return None;
                }
                Some(format!("http://hl7.org/fhir/concept-properties#{name}"))
            })
    };
    let mut selected_uris: HashMap<String, String> = HashMap::new();
    let (exts, stored_ext_properties, ext_properties) = concept_extensions(f, a, is_stored);
    let mut properties: Vec<WireProp> = stored_ext_properties
        .into_iter()
        .map(WireProp::Value)
        .collect();
    properties.extend(
        list(a, "property")
            .iter()
            .filter_map(crate::release::native_property)
            .map(WireProp::Value),
    );
    if is_stored {
        for property in &properties {
            if let Some(code) = property.code()
                && let Some(uri) = member_declarations.get(code).and_then(|d| field(d, "uri"))
            {
                selected_uris.insert(code.to_owned(), uri.to_owned());
            }
        }
    }
    // Emit concept status before extension-derived label/order/weight properties,
    // matching upstream JS `tx/workers/expand.js` `#addDetails`.
    let known = f.status.as_ref().map(|status| {
        status
            .as_deref()
            .filter(|s| !s.eq_ignore_ascii_case("active"))
            .or_else(|| (f.deprecated == Some(true)).then_some("deprecated"))
    });
    // (5.1: the value of the concept's `role = 'status'` literal unless `active`; a
    // status literal never reported is read for an inactive concept; else `inactive`)
    let status_name = native
        .then_some(edition)
        .flatten()
        .and_then(|c| c.status_property());
    let status = if let Some(known) = known {
        known
    } else {
        f.properties()
            .iter()
            .find(|p| {
                !p.from_supplement()
                    && (p.code() == Some("status")
                        || (status_name.is_some() && p.code() == status_name))
            })
            .and_then(Property::value_str)
            .filter(|s| !s.eq_ignore_ascii_case("active"))
            .or(f.unreported_status.as_deref())
            .or_else(|| f.is_inactive().then_some("inactive"))
    };
    if let Some(value) = status
        && !properties.iter().any(|p| p.code() == Some("status"))
    {
        if known.is_some() {
            selected_uris.insert(
                "status".into(),
                "http://hl7.org/fhir/concept-properties#status".into(),
            );
        }
        properties.push(WireProp::Simple {
            code: Text::Static("status"),
            value: PropValue::Code(Text::copy(value)),
        });
    }
    for (code, uri, prop) in ext_properties {
        selected_uris.insert(code.to_owned(), uri.to_owned());
        let wire = WireProp::Value(prop);
        if let Some(existing) = properties.iter_mut().find(|p| p.code() == Some(code)) {
            *existing = wire;
        } else {
            properties.push(wire);
        }
    }
    let requested_from = properties.len();
    if want_definition && let Some(definition) = &f.definition {
        properties.push(WireProp::Simple {
            code: Text::Static("definition"),
            value: PropValue::String(definition.clone()),
        });
    }
    // (an expression kept as an expression has no properties to list: sqlite-v2
    // snomed.js _nativeAnswer `properties`)
    let own = if f.lookup_only_properties == Some(true) {
        &[][..]
    } else {
        f.properties()
    };
    for property in own {
        let Some(code) = property.code() else {
            continue;
        };
        if property.filter_only() || property.shadow() || property.hierarchy() || property.derived()
        {
            continue;
        }
        let source_uri = property.expansion_uri();
        // (meta propertyUris: only the properties with a URI are listed, as cs-icd11.js
        // `properties()` reports code, classKind, classificationCode, notSelectable)
        if source_uri.is_none() && listed.as_ref().is_some_and(|l| !l.contains_key(code)) {
            continue;
        }
        let by_code = props_all || requested.contains_key(code);
        let always =
            native && edition.is_some_and(|c| c.expansion_properties.iter().any(|p| p == code));
        if !(by_code || always) {
            continue;
        }
        let uri = source_uri.map(str::to_owned).or_else(|| resolve_uri(code));
        let wire_prop = if let Some((c, v)) = property.simple_expansion() {
            Some(WireProp::Simple {
                code: c.clone(),
                value: v.clone(),
            })
        } else {
            crate::release::native_property(&property.to_value()).map(WireProp::Value)
        };
        if let Some(e) = wire_prop {
            if let Some(uri) = uri
                && let Some(old) = selected_uris.insert(code.to_owned(), uri.clone())
                && old != uri
            {
                return Err(conflicting_uri(code, &old, &uri));
            }
            push_new(&mut properties, e);
        }
    }
    // SNOMED CT normal forms, batched per chunk
    if (need_normal_form || need_normal_form_terse)
        && let Some((full, terse)) = sct_normal_forms.get(&m.key)
    {
        if need_normal_form
            && let Some(form) = full
            && !properties.iter().any(|p| p.code() == Some("normalForm"))
        {
            properties.push(WireProp::Simple {
                code: Text::Static("normalForm"),
                value: PropValue::String(Text::copy(form)),
            });
        }
        if need_normal_form_terse
            && let Some(form) = terse
            && !properties
                .iter()
                .any(|p| p.code() == Some("normalFormTerse"))
        {
            properties.push(WireProp::Simple {
                code: Text::Static("normalFormTerse"),
                value: PropValue::String(Text::copy(form)),
            });
        }
    }
    // Preserve provider order for ties. A code and its URI can both be
    // selectors, in which case the first matching selector wins.
    if properties.len() > requested_from + 1 {
        let tail = &mut properties[requested_from..];
        if !props_all {
            tail.sort_by_key(|p| {
                selector_rank(requested, &selected_uris, p.code().unwrap_or_default())
            });
        } else if let Some(listed) = listed {
            tail.sort_by_key(|p| {
                listed
                    .get(p.code().unwrap_or_default())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }
    }
    for property in &properties {
        let Some(code) = property.code() else {
            continue;
        };
        if !used_properties.contains(code) {
            used_properties.insert(code.to_owned());
        }
        if let Some(old) = declared.get(code) {
            if old.is_some() {
                let uri = selected_uris
                    .get(code)
                    .cloned()
                    .or_else(|| resolve_uri(code));
                if let (Some(old), Some(uri)) = (old, uri)
                    && old != &uri
                {
                    return Err(conflicting_uri(code, old, &uri));
                }
            }
        } else {
            let uri = selected_uris
                .get(code)
                .cloned()
                .or_else(|| resolve_uri(code));
            let mut declaration = member_declarations
                .get(code)
                .cloned()
                .unwrap_or_else(|| json!({"code":code}));
            if let Some(uri) = &uri {
                declaration["uri"] = uri.as_str().into();
            }
            declarations.push(declaration);
            declared.insert(code.to_owned(), uri);
        }
    }
    if let Some(keys) = sort_props {
        let prop_values: Vec<Value> = properties.iter().map(WireProp::to_value).collect();
        keys.push(sort::prop_key(&prop_values, sort_prop.unwrap_or_default()));
    }
    Ok((exts, properties))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earliest_selector_wins_for_both_code_and_uri() {
        let names = [
            "urn:a",
            "b",
            "a",
            "urn:b",
            "b",
            "http://hl7.org/fhir/concept-properties#definition",
        ]
        .map(str::to_owned);
        let order = ranks(&names);
        let uris = HashMap::from([("a".into(), "urn:a".into()), ("b".into(), "urn:b".into())]);
        assert_eq!(selector_rank(&order, &uris, "a"), 0);
        assert_eq!(selector_rank(&order, &uris, "b"), 1);
        assert_eq!(selector_rank(&order, &uris, "definition"), 5);
        assert_eq!(selector_rank(&order, &uris, "unknown"), usize::MAX);
    }
}
