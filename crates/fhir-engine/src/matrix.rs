// Exercise the real Parameters boundary with a one-code local edition.
use super::*;
const LOINC: &str = "http://loinc.org";
fn ask(tx: &TxServer, url: &str, codings: Value) -> Option<bool> {
    tx.reset();
    let p=node(&json!({"resourceType":"Parameters","parameter":[{"name":"url","valueUri":url},{"name":"codeableConcept","valueCodeableConcept":{"coding":codings}}]})).unwrap();
    let request = Request {
        server: "",
        operation: Operation::ValidateCodeInValueSet,
        parameters: &p,
        value_set: Some(url.into()),
        systems: &[LOINC.into()],
        token: None,
    };
    let reply = tx.ask_validation(&request).unwrap()?;
    let response: Value = serde_json::from_str(&reply.body.to_string()).unwrap();
    field(&response, "result").unwrap().as_bool()
}
#[test]
fn evidence_matrix() {
    let mut tx = server(vec![]);
    let base = tx.catalog.clone();
    let list = json!({"system":LOINC,"concept":[{"code":"718-7"}]});
    let filter =
        json!({"system":LOINC,"filter":[{"property":"concept","op":"descendent-of","value":"X"}]});
    let expansion = json!({"total":1,"contains":[{"system":LOINC,"code":"718-7"}]});
    let mut defs = vec![];
    for (id, mut vs) in [
        ("simple", json!({"compose":{"include":[{"system":LOINC}]}})),
        (
            "exclude",
            json!({"compose":{"include":[{"system":LOINC}],"exclude":[list]}}),
        ),
        (
            "nested",
            json!({"compose":{"include":[{"valueSet":["urn:simple"]}]}}),
        ),
        (
            "mixed",
            json!({"compose":{"include":[filter,list,{"system":"urn:other"}]}}),
        ),
        (
            "partial",
            json!({"compose":{"include":[list]},"expansion":{"total":2,"contains":[{"system":LOINC,"code":"x"}]}}),
        ),
        ("detached", json!({"expansion":expansion})),
        ("unsupported", json!({"compose":{"include":[filter]}})),
        (
            "unresolved-exclude",
            json!({"compose":{"include":[list],"exclude":[filter]}}),
        ),
        (
            "alternative",
            json!({"compose":{"include":[filter,{"system":"urn:other"}]}}),
        ),
        (
            "external-cs-vs",
            json!({"compose":{"include":[{"system":"urn:external-cs"}]}}),
        ),
        (
            "bogus-cs-vs",
            json!({"compose":{"include":[{"system":"urn:bogus-cs"}]}}),
        ),
    ] {
        vs["resourceType"] = json!("ValueSet");
        vs["url"] = json!(format!("urn:{id}"));
        vs["status"] = json!("active");
        defs.push(vs);
    }
    defs.push(json!({"resourceType":"CodeSystem","url":"urn:other","content":"complete","status":"active","concept":[{"code":"B"}]}));
    tx.known_systems
        .extend([LOINC.into(), "urn:external-cs".into(), "urn:other".into()]);
    for content in ["complete", "fragment", "not-present", "supplement"] {
        let mut previous = HashMap::new();
        for tier in ["Full", "Partial", "Guides"] {
            let mut resources = defs.clone();
            if tier != "Full" {
                resources.retain(|r| r["url"] != "urn:other");
            }
            if tier != "Guides" {
                let mut cs = json!({"resourceType":"CodeSystem","url":LOINC,"version":"1","status":"active","content":content});
                if matches!(content, "complete" | "fragment") {
                    cs["concept"] = json!([{"code":"718-7","display":"Alpha"}])
                }
                if content == "supplement" {
                    cs["supplements"] = json!("urn:other")
                }
                resources.push(cs);
            }
            tx.catalog =
                Arc::new(base.bind_resources(resources.iter().map(|r| base.index(r)).collect()));
            for (case, code) in [
                ("valid", "718-7"),
                ("invalid", "999-9"),
                ("display", "718-7"),
            ] {
                for vs in defs.iter().filter(|d| d["resourceType"] == "ValueSet") {
                    let url = vs["url"].as_str().unwrap();
                    let sys = match url {
                        "urn:external-cs-vs" => "urn:external-cs",
                        "urn:bogus-cs-vs" => "urn:bogus-cs",
                        _ => LOINC,
                    };
                    let mut coding = json!({"system":sys,"code":code});
                    if case == "display" {
                        coding["display"] = json!("Incorrect")
                    }
                    let answer = ask(&tx, url, json!([coding]));
                    let result = if tx.coverage()["complete"] == false && answer == Some(true) {
                        None
                    } else {
                        answer
                    };
                    let key = (case, url);
                    let label = format!("{content} {tier} {url} {case}");
                    if let Some(last) = previous.insert(key, result) {
                        assert!(
                            result.is_none() || last == result,
                            "{label}: {last:?} -> {result:?}"
                        );
                    }
                    if case == "invalid" && content == "complete" {
                        assert_ne!(result, Some(true), "{label}");
                    }
                    if url == "urn:external-cs-vs" {
                        assert_eq!(result, None, "{label}")
                    }
                    if url == "urn:bogus-cs-vs" {
                        assert_eq!(result, Some(false), "{label}")
                    }
                    if url == "urn:exclude" {
                        assert_ne!(result, Some(true), "{label}")
                    }
                    if url == "urn:simple"
                        && content == "complete"
                        && tier != "Guides"
                        && case != "display"
                    {
                        assert_eq!(result, Some(case == "valid"), "{label}")
                    }
                    if matches!(content, "not-present" | "supplement") && url == "urn:simple" {
                        assert_ne!(result, Some(true), "{label}")
                    }
                }
            }
            if tier == "Full" {
                assert_eq!(
                    ask(
                        &tx,
                        "urn:alternative",
                        json!([{"system":LOINC,"code":"718-7"},{"system":"urn:other","code":"B"}])
                    ),
                    Some(true)
                );
            }
        }
    }
}
