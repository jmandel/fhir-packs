use super::answer::{Answer, Param, Params};
use super::*;

pub(super) fn run(view: &View, p: &Value) -> Tx<Answer> {
    // tx/workers/subsumes.js handleTypeLevelSubsumes: codingA and codingB (the system and
    // version of codingA), else codeA and codeB with the system and version parameters
    let no_system = |name: &str| {
        invalid(format!(
            "No code system is provided for {name}, so subsumption cannot be tested"
        ))
        .with_terminology("invalid-data", "SUBSUMPTION_NO_SYSTEM")
        .with_expression(name.to_owned())
    };
    let (names, s, stated, codes) = match (
        arg(p, "codingA"),
        arg(p, "codingB"),
        arg(p, "codeA").and_then(Value::as_str),
        arg(p, "codeB").and_then(Value::as_str),
    ) {
        (Some(a), Some(b), ..) => {
            let (sa, sb) = (
                field(a, "system").unwrap_or_default(),
                field(b, "system").unwrap_or_default(),
            );
            if sa.is_empty() {
                return Err(no_system("codingA"));
            }
            if sb.is_empty() {
                return Err(no_system("codingB"));
            }
            if sa != sb {
                return Err(invalid(format!("Subsumption can only be tested between two codes in the same code system, but the code systems are '{sa}' and '{sb}'"))
                    .with_terminology("invalid-data", "SUBSUMPTION_SYSTEM_MISMATCH")
                    .with_expression("codingB".into()));
            }
            let version = field(a, "version").filter(|v| !v.is_empty());
            (
                ["codingA", "codingB"],
                sa,
                version,
                [
                    field(a, "code").unwrap_or_default(),
                    field(b, "code").unwrap_or_default(),
                ],
            )
        }
        (.., Some(a), Some(b)) => {
            let s = string(p, "system").ok_or_else(|| no_system("codeA"))?;
            (["codeA", "codeB"], s, string(p, "version"), [a, b])
        }
        _ => {
            return Err(invalid(
                "Must provide either codingA and codingB, or codeA and codeB with system",
            )
            .with_terminology("invalid-data", ""));
        }
    };
    // tx/provider.js getCodeSystemProvider: `system|version` names a version, and any other
    // version given with it (the version parameter, or none: '') is inconsistent
    let (s, stated) = match s.split_once('|') {
        Some((url, inner)) => {
            let other = stated.unwrap_or("");
            if other != inner {
                return Err(TxError::new(
                    422,
                    "processing",
                    format!("Version inconsistent in {s}: {inner} vs {other}"),
                )
                .with_terminology("invalid-data", ""));
            }
            (url, Some(inner))
        }
        None => (s, stated),
    };
    // tx/workers/subsumes.js passes checkVer = false to findCodeSystem (same as lookup.js),
    // so check-system-version does not reject an explicit version on $subsumes.
    let view = &view.without_version_checks();
    view.version_rule_conflict(s, stated)?;
    let version = view.version(s, stated).map_err(|e| {
        if e.status == 404 {
            unknown_expansion_system(view, s, stated)
        } else {
            e
        }
    })?;
    let v = ver(&version);
    if let Some(err) = view.virtual_not_supported(s, v, "subsumesTest") {
        return Err(err);
    }
    // UPSTREAM-BUG-005: tx/workers/subsumes.js passes kinds=['complete'] to findCodeSystem,
    // rejecting fragment CodeSystems with the leaked $expand message UNKNOWN_CODESYSTEM_EXP.
    // Built-in procedural/internal providers (e.g. BCP-47, UCUM, MIME, URI, ISO-3166, ISO-4217,
    // USPS, M49) resolve before package CodeSystem stubs (such as R3's `not-present` stub for
    // `urn:ietf:bcp:47`), so never reject them via package metadata.
    let is_builtin = view.has_native_edition(s, &version)
        || matches!(
            s,
            crate::procedural::UCUM
                | crate::procedural::LANG
                | crate::procedural::MIME
                | crate::procedural::URI
                | "urn:iso:std:iso:3166"
                | "urn:iso:std:iso:4217"
                | "https://www.usps.com/"
                | "http://unstats.un.org/unsd/methods/m49/m49.htm"
        );
    if view
        .parity()
        .reproduces(crate::parity::Bug::SubsumesNeedsComplete)
        && !is_builtin
        && view
            .release_metadata("CodeSystem", s, v)
            .is_some_and(|meta| meta["content"] != "complete")
    {
        return Err(unknown_expansion_system(view, s, stated));
    }
    // a hierarchy that is not is-a (part-of, grouped-by, classified-with) does not describe
    // subsumption, so it cannot be tested (FHIRsmith main subsumes.js doSubsumes, 66b25c2e)
    if let Some(meaning) = view.hierarchy_meaning(s, v).filter(|m| m != "is-a") {
        let vurl = match v {
            Some(v) => format!("{s}|{v}"),
            None => s.to_owned(),
        };
        return Err(TxError::new(
            422,
            "not-supported",
            format!(
                "The CodeSystem '{vurl}' has hierarchyMeaning = {meaning}, so its hierarchy does not describe subsumption, and subsumption cannot be tested"
            ),
        )
        .with_terminology("not-supported", "SUBSUMPTION_CS_HIERARCHY_MEANING"));
    }
    if s == crate::hgvs::HGVS {
        return Err(unsupported("Subsumption is not supported for HGVS"));
    }
    // a code the code system does not have, with its reason as diagnostics (subsumes.js
    // unknownCodeIssue); codeA is located first
    let unknown = |i: usize| {
        let c = codes[i];
        let (message, id) = unknown_code_message(c, s, &version);
        let reason = if c.is_empty() {
            Some(view.empty_code_reason(s, &version).to_owned())
        } else {
            view.invalid_code_reason(s, v, c)
        };
        let e = TxError::new(404, "code-invalid", message)
            .with_terminology("invalid-code", id)
            .with_expression(names[i].into());
        match reason {
            Some(reason) => e.with_diagnostics_text(reason),
            None => e,
        }
    };
    if view.snomed_grammar(s) && codes.iter().any(|c| crate::edition::expression_syntax(c)) {
        // Validate codeA completely before codeB (tx/workers/subsumes.js doSubsumes locates
        // codingA first, running parse + checkExpression, before locating codingB).
        for (i, &code) in codes.iter().enumerate() {
            if code.is_empty() {
                return Err(unknown(i));
            }
            if crate::edition::expression_syntax(code) {
                if crate::edition::fhirsmith_grammar_error(code).is_some()
                    || view.invalid_code_reason(s, v, code).is_some()
                {
                    return Err(unknown(i));
                }
            } else if view.probe_codes(s, v, &[code.to_owned()])?.is_empty() {
                return Err(unknown(i));
            }
        }
        let outcome = view.expression_relation(v, codes[0], codes[1])?;
        return Ok(outcome_answer(outcome));
    }
    let found = view.probe_codes(s, v, &codes.map(str::to_owned))?;
    let check_postcoord = view
        .edition_config(s, &version)
        .is_some_and(|c| c.postcoordination);
    let resolve = |i: usize| -> Tx<&str> {
        if let Some(canon) = found.get(codes[i]) {
            return Ok(canon.as_str());
        }
        // For editions with postcoordination (e.g. ICD-11 MMS), `probe_codes` skips invalid
        // expressions; call `fact_once` so typed 400 `ICD11_PC_*` errors propagate in
        // `codeA`-then-`codeB` order (matching tx/workers/subsumes.js `locate()`).
        if check_postcoord {
            let _ = view.fact_once(s, v, codes[i])?;
        }
        Err(unknown(i))
    };
    let testing = crate::trace::span(crate::trace::Kind::Set, Some(s), || {
        "subsumption test".into()
    });
    let outcome = match view.subsumption_relation(s, v, resolve(0)?, resolve(1)?)? {
        crate::catalog::Subsumption::Outcome(outcome) => outcome,
        // tx/cs/cs-cs.js subsumesTest checks isDescendantOf(codeB, codeA) before
        // isDescendantOf(codeA, codeB) using a visited set; in a cyclic parent DAG
        // where both directions reach each other, JS returns "subsumes" instead of 422.
        crate::catalog::Subsumption::Cyclic(_) => "subsumes",
    };
    drop(testing);
    Ok(outcome_answer(outcome))
}

/// `{"resourceType":"Parameters","parameter":[{"name":"outcome","valueCode":...}]}`
fn outcome_answer(outcome: &str) -> Answer {
    Answer::Text(Params::new(vec![Param::value("outcome", "valueCode", outcome)]).text())
}
