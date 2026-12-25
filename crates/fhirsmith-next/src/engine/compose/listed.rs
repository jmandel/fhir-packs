//! Exact ValueSet evidence is independent of CodeSystem existence. Never infer
//! an all-codes definition from a clause whose explicit concepts were omitted.
use crate::{
    TxError, View,
    engine::wire::{arg, field, list, string},
    package_store::listed::{Hit, Listed},
};
use serde_json::{Value, json};

fn gap(reason: &str) -> TxError {
    TxError::new(422, "not-supported", reason.to_owned())
}

pub(super) fn point(
    set: &Listed,
    sys: &str,
    pin: Option<&str>,
    code: &str,
) -> Result<(Vec<Hit>, String), TxError> {
    let mut hits = vec![];
    let mut excluded = false;
    let mut version = None;
    let mut add = |v: &str, rows: Vec<Hit>| -> Result<(), TxError> {
        if rows.len() > 64 {
            return Err(gap("too many duplicate listed rows"));
        }
        if !v.is_empty() {
            if pin.is_some_and(|p| p != v) || version.as_deref().is_some_and(|p| p != v) {
                return Err(gap("listed version conflict"));
            }
            version = Some(v.to_owned());
        }
        hits.extend(rows);
        Ok(())
    };
    let has_exclusions = set.paths.iter().any(|p| p.starts_with("compose.exclude"))
        || set.clauses.iter().any(|c| c.origin == 1);
    if let Some(c) = set.clauses.iter().find(|c| c.origin == 2)
        && !has_exclusions
        && !set.clauses.iter().any(|c| c.origin == 0)
    {
        let e = &set.expansion;
        if c.count == 0
            || e["total"].as_u64() != Some(c.count)
            || e["offset"].as_u64().unwrap_or(0) != 0
            || set.domains.is_empty()
            || list(e, "parameter").iter().any(|p| {
                matches!(
                    field(p, "name"),
                    Some("filter" | "offset" | "count" | "limitedExpansion" | "incomplete")
                )
            })
        {
            return Err(gap("incomplete listed expansion"));
        }
        for (s, v) in &set.domains {
            if s == sys {
                add(v, set.probe(c, sys, v, code)?)?
            }
        }
    } else {
        if !set.clauses.iter().any(|c| c.origin == 0) {
            return Err(gap("unresolved listed inclusion"));
        }
        for p in &set.paths {
            if !set.clauses.iter().any(|c| {
                c.origin < 2
                    && *p
                        == format!(
                            "compose.{}[{}].system",
                            if c.origin == 0 { "include" } else { "exclude" },
                            c.clause
                        )
            }) {
                return Err(gap("unresolved inclusion or exclusion"));
            }
        }
        for c in &set.clauses {
            if c.origin == 2 {
                continue;
            }
            let s = &c.skeleton;
            if c.count == 0
                || field(s, "system").is_none()
                || !list(s, "filter").is_empty()
                || !list(s, "valueSet").is_empty()
                || s.get("modifierExtension").is_some()
            {
                return Err(gap("unsupported listed clause"));
            }
            if s["system"] != sys {
                continue;
            }
            let v = field(s, "version").unwrap_or("");
            let rows = set.probe(c, sys, v, code)?;
            if c.origin == 1 && !rows.is_empty() {
                if !v.is_empty() && pin != Some(v) {
                    return Err(gap("versioned exclusion unresolved"));
                }
                excluded = true;
            }
            if c.origin == 0 {
                add(v, rows)?;
            } else if !v.is_empty() && pin.is_some_and(|p| p != v) {
                return Err(gap("listed exclusion version conflict"));
            }
        }
    }
    if excluded {
        hits.clear()
    }
    Ok((
        hits,
        version.unwrap_or_else(|| pin.unwrap_or_default().into()),
    ))
}

pub(crate) fn validate(view: &View, p: &Value) -> Result<Option<Value>, TxError> {
    let Some(url) = string(p, "url") else {
        return Ok(None);
    };
    if arg(p, "valueSet").is_some() {
        return Ok(None);
    }
    let Some(vs) = view.listed_value_set(url, string(p, "valueSetVersion")) else {
        return Ok(None);
    };
    let Some(set) = vs.listed.as_deref() else {
        return Ok(None);
    };
    if [
        "system-version",
        "force-system-version",
        "check-system-version",
        "useSupplement",
    ]
    .iter()
    .any(|n| arg(p, n).is_some())
    {
        return Err(gap("listed operation override unresolved"));
    }
    let cc = arg(p, "codeableConcept").map(|cc| list(cc, "coding"));
    let single = arg(p, "coding").unwrap_or(&Value::Null);
    let codings = cc.unwrap_or_else(|| std::slice::from_ref(single));
    let mut negative = None;
    let mut unresolved = None;
    for coding in codings {
        let sys = field(coding, "system")
            .or_else(|| string(p, "system"))
            .ok_or_else(|| gap("listed system required"))?;
        let code = field(coding, "code")
            .or_else(|| string(p, "code"))
            .ok_or_else(|| gap("listed code required"))?;
        let pin = field(coding, "version").or_else(|| string(p, "systemVersion"));
        let display = field(coding, "display").or_else(|| string(p, "display"));
        let (hits, version) = match point(set, sys, pin, code) {
            Ok(x) => x,
            Err(e) => {
                unresolved = Some(e);
                continue;
            }
        };
        let found = !hits.is_empty();
        let hit = hits
            .iter()
            .find(|h| display.is_none_or(|d| h.display.as_deref() == Some(d)))
            .or(hits.first());
        let mut ok = found;
        let mut message = format!("Code {sys}#{code} is not in {url}");
        if let Some(h) = hit {
            if let Some(d) = display
                && h.display.as_deref() != Some(d)
            {
                if h.detail.is_some()
                    || h.display.is_none()
                    || string(p, "displayLanguage").is_some()
                {
                    return Err(gap("listed designation unresolved"));
                }
                ok = false;
                message = format!("Display does not match listed code {sys}#{code}");
            }
            if h.flags & 2 != 0 && arg(p, "abstract") == Some(&Value::Bool(false)) {
                ok = false;
                message = "Abstract listed concept".into()
            }
        }
        let mut params = vec![
            json!({"name":"result","valueBoolean":ok}),
            json!({"name":"system","valueUri":sys}),
            json!({"name":"code","valueCode":code}),
            json!({"name":"listedMembership","valueBoolean":found}),
        ];
        if !version.is_empty() {
            params.push(json!({"name":"version","valueString":version}))
        }
        if let Some(h) = hit {
            if let Some(d) = &h.display {
                params.push(json!({"name":"display","valueString":d}))
            }
            params.push(json!({"name":"inactive","valueBoolean":h.flags&1!=0}));
        }
        if !ok {
            params.push(json!({"name":"message","valueString":message}))
        }
        let answer = json!({"resourceType":"Parameters","parameter":params});
        if ok {
            return Ok(Some(answer));
        }
        negative = Some(answer)
    }
    if let Some(e) = unresolved {
        return Err(e);
    }
    negative
        .map(Some)
        .ok_or_else(|| gap("listed coding required"))
}
