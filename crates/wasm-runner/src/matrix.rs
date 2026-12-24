// Exercise the real Parameters boundary with a one-code local edition.
use super::*;
use pack_trust::compact::{Descriptor, LOINC, Projection, encode_keys, key};
fn compact() -> Arc<crate::compact::Compact> {
    use std::io::Write;
    let mut data = b"compact-codes/v1\0".to_vec();
    let keys = encode_keys(&[key(LOINC, "718-7").unwrap()]);
    data.extend(1u32.to_le_bytes());
    data.extend((keys.len() as u32).to_le_bytes());
    data.extend(keys);
    let mut writer = flate2::write::DeflateEncoder::new(data, flate2::Compression::fast());
    writer.write_all(&[1, 0, 1]).unwrap();
    let data = writer.finish().unwrap();
    let desc:Descriptor=serde_json::from_value(json!({"schema":"compact-edition/v1","system":LOINC,"version":"1","editionId":"tiny","sourceFileSha":"test","compact":{"codesSha":pack_trust::sha256_hex(&data),"codesBytes":data.len(),"coveredRoots":[],"defaultLanguage":"en"}})).unwrap();
    let mut c = crate::compact::Compact::default();
    c.editions.insert(
        LOINC.into(),
        Arc::new(Projection::open(desc, &data, None).unwrap()),
    );
    Arc::new(c)
}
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
    let compact = compact();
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
        .extend([LOINC.into(), "urn:external-cs".into()]);
    for content in ["complete", "fragment", "not-present", "supplement"] {
        let mut previous = HashMap::new();
        for tier in ["Full", "Compact", "Sparse", "Guides"] {
            let mut resources = defs.clone();
            tx.compact = Arc::default();
            let projected = content == "complete" && matches!(tier, "Compact" | "Sparse");
            if projected {
                tx.compact = compact.clone();
                resources.push(crate::compact::Compact::stub(&compact.editions[LOINC]));
            } else if tier != "Guides" {
                let mut cs = json!({"resourceType":"CodeSystem","url":LOINC,"version":"1","status":"active","content":content});
                if matches!(content, "complete" | "fragment") {
                    cs["concept"] = json!([{"code":"718-7","display":"Alpha"}])
                }
                if content == "supplement" {
                    cs["supplements"] = json!("urn:other")
                }
                resources.push(cs);
            }
            tx.catalog = Arc::new(
                base.bind_resources(resources.iter().map(|r| base.index(r)).collect())
                    .with_point_provider(tx.compact.clone()),
            );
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
                    if projected && case == "display" && sys == LOINC {
                        assert_eq!(tx.coverage()["complete"], false, "{label}");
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
                    if projected
                        && matches!(url, "urn:unsupported" | "urn:unresolved-exclude")
                        && case == "valid"
                    {
                        assert_eq!(result, None, "{label}")
                    }
                    if projected && url == "urn:mixed" && case == "valid" {
                        assert_eq!(result, Some(true), "{label}")
                    }
                    if matches!(content, "not-present" | "supplement") && url == "urn:simple" {
                        assert_ne!(result, Some(true), "{label}")
                    }
                }
            }
            if projected {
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
