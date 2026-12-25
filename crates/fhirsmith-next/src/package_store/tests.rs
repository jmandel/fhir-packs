use super::{
    code_systems::{Facts, trim_facts_slice},
    *,
};
use crate::indexed::str_value;
use serde_json::json;
use std::sync::Arc;

/// Every reading the resource-provider rules make of a code system resource, the same
/// from the resource in memory (as an installed resource has it) and from its store.
pub(crate) fn assert_equivalent(resource: &Value, dir: &Path) {
    let memory = Indexed::new(resource.clone()).with_facts();
    let store = PackageStore::open(dir, resource).unwrap();
    let stored = Indexed::from_package_store(store).unwrap();
    assert_index_equivalent(resource, &memory, &stored);
}

fn assert_index_equivalent(resource: &Value, memory: &Indexed, stored: &Indexed) {
    let label = field(resource, "url");
    // Exercise point reads before order() creates the whole hierarchy.
    for code in memory.order().iter().take(10) {
        for spelling in [code.to_owned(), code.to_lowercase(), code.to_uppercase()] {
            assert_eq!(
                memory.fact(&spelling),
                stored.fact(&spelling),
                "{label}: {spelling}"
            );
        }
    }
    assert_eq!(memory.order(), stored.order(), "{label}: order");
    assert_eq!(
        memory.fhirsmith_walk(),
        stored.fhirsmith_walk(),
        "{label}: walk"
    );
    assert_eq!(memory.declared(), stored.declared(), "{label}: declared");
    assert_eq!(
        memory.text_languages(),
        stored.text_languages(),
        "{label}: languages"
    );
    assert_eq!(
        *memory.resource_with_concepts(),
        *stored.resource_with_concepts(),
        "{label}: source"
    );
    // a search's listing of it, written from the stored text (`View::listed_hit_text`)
    let mut listed = stored.resource_with_concepts().into_owned();
    listed["id"] = "listed-id".into();
    assert_eq!(
        stored
            .stored_source_text()
            .and_then(|text| crate::json_text::compact_with_id(&text, "listed-id")),
        Some(listed.to_string()),
        "{label}: listed text"
    );
    let mut metadata = resource.clone();
    metadata.as_object_mut().unwrap().shift_remove("concept");
    assert_eq!(stored.resource, metadata, "{label}: metadata");
    let order = memory.order().to_vec();
    for (o, code) in order.iter().enumerate() {
        assert_eq!(memory.fact_at(o), stored.fact_at(o), "{label}: fact {code}");
        for probe in [code.clone(), code.to_lowercase(), code.to_uppercase()] {
            assert_eq!(
                memory.fact(&probe).is_some(),
                stored.fact(&probe).is_some(),
                "{label}: {probe}"
            );
            assert_eq!(
                memory.code_as_written(&probe),
                stored.code_as_written(&probe)
            );
            assert_eq!(
                memory.traversal_position(&probe),
                stored.traversal_position(&probe)
            );
        }
        assert_eq!(
            memory.active_as_written(code),
            stored.active_as_written(code)
        );
        assert_eq!(memory.parents_of(code), stored.parents_of(code));
        assert_eq!(memory.first_parent(code), stored.first_parent(code));
        assert_eq!(memory.walk_parent(code), stored.walk_parent(code));
    }
    // hierarchy selections from a sample of anchors, both orders
    let step = (order.len() / 40).max(1);
    for anchor in order
        .iter()
        .step_by(step)
        .chain(["no-such-code".to_owned()].iter())
    {
        for inclusive in [true, false] {
            for walk in [true, false] {
                let from = if walk {
                    memory.fhirsmith_walk().to_vec()
                } else {
                    order.clone()
                };
                assert_eq!(
                    memory.hierarchy_selection(&from, anchor, inclusive, walk),
                    stored.hierarchy_selection(&from, anchor, inclusive, walk),
                    "{label}: is-a {anchor}"
                );
            }
        }
        for other in order.iter().step_by(step * 7 + 1) {
            assert_eq!(
                memory.descendants_test(other, anchor),
                stored.descendants_test(other, anchor)
            );
        }
    }
    // property values: each code with up to three of its values, exists, regex
    let mut keys: Vec<&String> = memory.declared().iter().collect();
    keys.sort();
    for key in keys {
        let mut seen: Vec<String> = vec![];
        for o in (0..order.len()).step_by(step) {
            let fact = memory.fact_at(o).unwrap();
            for v in crate::indexed::values(&fact, key).map(str_value) {
                if seen.len() < 3 && !seen.contains(&v) {
                    seen.push(v);
                }
            }
        }
        let joined = seen.join(",");
        for (op, operand) in [
            ("exists", "true"),
            ("exists", "false"),
            ("in", joined.as_str()),
            ("=", seen.first().map_or("x", String::as_str)),
            ("is-a", "x"),
        ] {
            assert_eq!(
                memory.try_property_ordinals(key, op, operand).unwrap(),
                stored.try_property_ordinals(key, op, operand).unwrap(),
                "{label}: {key} {op} {operand}"
            );
        }
        for pattern in [".*", "[A-M].*", "1.*", ".*[0-9]"] {
            assert_eq!(
                memory.positive_ordinals(key, "regex", pattern).unwrap(),
                stored.positive_ordinals(key, "regex", pattern).unwrap(),
                "{label}: {key} regex {pattern}"
            );
        }
    }
    // the known properties, read without facts from the store
    for key in ["notSelectable", "status", "inactive", "deprecated"] {
        let probe = json!({"property": key, "op": "=", "value": "true"});
        if !stored.decides_without_facts(std::slice::from_ref(&probe)) {
            continue;
        }
        for (op, operand) in [
            ("=", "true"),
            ("=", "false"),
            ("=", "retired"),
            ("in", "active,retired,deprecated"),
            ("not-in", "true,inactive"),
            ("=", "active"),
        ] {
            let f = json!({"property": key, "op": op, "value": operand});
            for (o, code) in order.iter().enumerate() {
                let fact = memory.fact_at(o).unwrap();
                assert_eq!(
                    memory.matches(&fact, &f, false).ok(),
                    stored.matches_without_fact(code, &f, false).ok(),
                    "{label}: {code} {key} {op} {operand}"
                );
            }
        }
    }
    // text: words of displays, code prefixes, languages
    let mut queries: Vec<String> = vec!["a".into(), "zzzz".into()];
    for o in (0..order.len()).step_by(step * 3) {
        let fact = memory.fact_at(o).unwrap();
        let display = field(&fact, "display");
        let words: Vec<&str> = display.split_whitespace().collect();
        if let Some(w) = words.first() {
            queries.push((*w).to_owned());
        }
        if words.len() > 2 {
            queries.push(words[..2].join(" "));
            queries.push(words[1].chars().take(3).collect());
        }
        queries.push(order[o].chars().take(2).collect());
    }
    for q in &queries {
        for language in [None, Some("en"), Some("de"), Some("*")] {
            assert_eq!(
                memory.search_ranked(q, language),
                stored.search_ranked(q, language),
                "{label}: search {q} {language:?}"
            );
            assert_eq!(
                memory.supplement_search(q, language),
                stored.supplement_search(q, language),
                "{label}: supplement search {q} {language:?}"
            );
        }
    }
}

#[test]
fn a_stored_code_system_reads_as_the_resource_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    // nesting, a code repeated under a second parent, parents by property and by a
    // declared parent uri, own children, abstract and inactive concepts, designations
    // with and without a language, Coding and typed values, a parent that is no concept
    let nested = json!({"resourceType":"CodeSystem","url":"urn:t:nested","version":"1",
    "content":"complete","caseSensitive":true,"language":"fr",
    "property":[{"code":"sb","uri":"http://hl7.org/fhir/concept-properties#parent","type":"code"},
        {"code":"notSelectable","uri":"http://hl7.org/fhir/concept-properties#notSelectable","type":"boolean"},
        {"code":"kind","type":"Coding"},{"code":"n","type":"integer"},{"code":"status","type":"code"}],
    "concept":[
      {"code":"A","display":"Alpha root","designation":[{"value":"Racine"},{"language":"en","use":{"system":"urn:u","code":"syn"},"value":"Alpha"}],
       "property":[{"code":"notSelectable","valueBoolean":true},{"code":"kind","valueCoding":{"system":"urn:k","code":"k1","display":"K"}}],
       "concept":[
         {"code":"A1","display":"Alpha one","definition":"The first","property":[{"code":"n","valueInteger":3}],
          "concept":[{"code":"A1a","display":"Alpha one a","property":[{"code":"status","valueCode":"retired"}]}]},
         {"code":"A2","display":"Alpha two","property":[{"code":"child","valueCode":"B"}]}]},
      {"code":"B","display":"Beta","property":[{"code":"sb","valueCode":"A1"},{"code":"parent","valueCode":"ghost"}],
       "concept":[{"code":"A1a","display":"Alpha one a again"}]},
      {"code":"C","display":"Gamma","extension":[{"url":"http://hl7.org/fhir/StructureDefinition/structuredefinition-standards-status","valueCode":"withdrawn"}]},
      {"code":"","display":"no code","concept":[{"code":"lost"}]}
    ]});
    assert_equivalent(&nested, dir.path());
    // a code system that ignores case, with the hierarchy only in properties (a walk
    // that differs from the written order and reaches a code twice)
    let flat = json!({"resourceType":"CodeSystem","url":"urn:t:flat","content":"fragment",
        "property":[{"code":"subsumedBy","type":"code"}],
        "concept":[
          {"code":"x","display":"Ex"},{"code":"Y","display":"Why","property":[{"code":"subsumedBy","valueCode":"z"}]},
          {"code":"z","display":"Zed","property":[{"code":"subsumedBy","valueCode":"x"}]},
          {"code":"w","display":"Double you","property":[{"code":"subsumedBy","valueCode":"x"},{"code":"subsumedBy","valueCode":"z"}]},
          {"code":"y","display":"lower why"}]});
    assert_equivalent(&flat, dir.path());
    // a second open finds the file built by the first
    let before = counts().1;
    let _ = PackageStore::open(dir.path(), &flat).unwrap();
    assert_eq!(counts().1, before);
    // the built file is a tx-terminology/1 file the edition reader opens
    let path = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .find(|p| p.extension().is_some_and(|e| e == "db"))
        .unwrap();
    let edition = crate::edition::Edition::open(&path).unwrap();
    assert!(edition.system.starts_with("urn:t:"));
    // The same local ordinals occur in two CodeSystems in one file. All provider
    // queries must apply cs_idx, including word postings and hierarchy joins.
    let digest = "0".repeat(64);
    let first = CodeSystems::open_or_build(dir.path(), &digest, |writer| {
        writer.add("Bundle-example.json", 0, nested.clone())?;
        writer.add("Bundle-example.json", 2, flat.clone())?;
        Ok(())
    })
    .unwrap();
    let reload =
        CodeSystems::open_or_build(dir.path(), &digest, |_| panic!("store rebuilt")).unwrap();
    let first = &first["Bundle-example.json"];
    let reloaded = &reload["Bundle-example.json"];
    assert!(!reloaded.complete);
    let pool = |index: &Indexed| Arc::clone(&index.stored.as_ref().unwrap().store().db);
    assert!(Arc::ptr_eq(
        &pool(&first.indexes[0].1),
        &pool(&reloaded.indexes[1].1)
    ));
    for ((slot, actual), (expected_slot, expected)) in
        reloaded.indexes.iter().zip([(0, nested), (2, flat)])
    {
        assert_eq!(*slot, expected_slot);
        let memory = Indexed::new(expected.clone()).with_facts();
        assert_index_equivalent(&expected, &memory, actual);
    }
}

/// The code system files named by FHIRSMITH_X_EQUIVALENCE_FILES (paths separated by
/// `:`), when set: real package code systems (ICD-10-CM, MDC...) compared as above.
#[test]
#[ignore]
fn listed_package_code_systems_read_as_in_memory() {
    let Ok(files) = std::env::var("FHIRSMITH_X_EQUIVALENCE_FILES") else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    for file in files.split(':').filter(|f| !f.is_empty()) {
        let resource: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let started = crate::clock::Instant::now();
        assert_equivalent(&resource, dir.path());
        eprintln!(
            "{file}: equivalent ({:.1} s)",
            started.elapsed().as_secs_f64()
        );
    }
}

#[test]
fn a_value_set_from_its_store_reads_as_the_one_loaded() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ValueSet-x.json");
    let vs = json!({"resourceType":"ValueSet","id":"x-é","url":"urn:t:vs","version":"2","status":"active",
        "name":"Searchable", "title":"Find this value set", "description":"A description", "publisher":"Us", "date":"2020",
        "identifier":[{"system":"urn:identifier","value":"42"}], "experimental":false,
        "jurisdiction":[{"coding":[{"system":"urn:countries","code":"IE"}]}],
        "extension":[{"url":"urn:e","valueString":"x"}],
        "compose":{"include":[{"system":"urn:t:cs","concept":[{"code":"a","display":"A"}]},
            {"valueSet":["urn:t:other|1"]}]},
        "expansion":{"identifier":"urn:x","contains":[{"system":"urn:t:cs","code":"a"}],"total":1}});
    std::fs::write(&file, vs.to_string()).unwrap();
    let source = crate::SourceFile::of(&file).unwrap();
    let loaded = Indexed::installed_from_file(vs.clone(), None, None, Some(&source)).unwrap();
    let row = loaded.value_set_row().unwrap();
    let mut rows = Some(vec![("ValueSet-x.json".to_owned(), row)]);
    let (store, mut rows) =
        ValueSets::open_or_build(dir.path(), "digest", || Ok(rows.take())).unwrap();
    let (id, name, row) = rows.remove(0);
    assert_eq!((id, name.as_str()), (1, "ValueSet-x.json"));
    let stored = Indexed::stored_value_set_row(row, &store, id, &file, None).unwrap();
    // in memory: the summary (no extension); the whole metadata from the store
    assert_eq!(
        stored.resource.as_object().cloned(),
        value_set_summary(&loaded.resource)
    );
    assert!(stored.resource["extension"].is_null());
    assert_eq!(stored.resource["version"], "2");
    assert_eq!(*stored.metadata(), loaded.resource);
    assert!(stored.resource["compose"].is_null());
    assert_eq!(stored.definition_text(), loaded.definition_text());
    assert_eq!(*stored.whole_resource(), *loaded.whole_resource());
    assert_eq!(*stored.whole_resource(), vs);
    assert_eq!(stored.compose_imports, loaded.compose_imports);
    assert_eq!(stored.costly_compose, loaded.costly_compose);
    assert_eq!(stored.include_systems, loaded.include_systems);
}

/// Pruning removes the store files no recorded complete build names, of any version,
/// once old enough; it keeps another manifest's files and stops at a marker that names
/// none; the same manifest's other markers go.
#[test]
fn pruning_keeps_what_a_recorded_build_uses() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let digest = |c: char| std::iter::repeat_n(c, 64).collect::<String>();
    let names = [
        format!("cs2-{}.db", digest('a')),
        format!("cs2-{}.db", digest('b')),
        format!("cs1-{}.db", digest('c')),
        format!("cs2-file-{}.link", digest('d')),
        format!("vs2-{}.db", digest('e')),
        format!("vs1-{}.db", digest('f')),
        format!("vs1-{}.db-journal", digest('f')),
        "digests-1.db".to_owned(),
        "notes.txt".to_owned(),
    ];
    for n in &names {
        std::fs::write(d.join(n), "x").unwrap();
    }
    let mine = d.join("complete-1");
    std::fs::write(
        &mine,
        Marker::text("/m/a.json", Some(&[names[0].clone(), names[3].clone()])),
    )
    .unwrap();
    let other = d.join("complete-2");
    std::fs::write(&other, Marker::text("/m/b.json", Some(&[names[4].clone()]))).unwrap();
    let stale = d.join("complete-3");
    std::fs::write(&stale, "/m/a.json").unwrap();
    // nothing is old enough yet
    let none = prune(d, &mine, "/m/a.json", std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!(none.0, 0);
    let (removed, _) = prune(d, &mine, "/m/a.json", std::time::Duration::ZERO).unwrap();
    assert_eq!(removed, 4);
    let left: BTreeSet<String> = std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    for kept in [&names[0], &names[3], &names[4], &names[7], &names[8]] {
        assert!(left.contains(kept), "{kept}");
    }
    assert!(!left.contains("complete-3") && left.contains("complete-2"));
    // a marker of another manifest that names no files: nothing is removed
    std::fs::write(d.join(format!("cs2-{}.db", digest('9'))), "x").unwrap();
    std::fs::write(d.join("complete-4"), "/m/c.json").unwrap();
    assert_eq!(
        prune(d, &mine, "/m/a.json", std::time::Duration::ZERO)
            .unwrap()
            .0,
        0
    );
    assert!(store_file_base("cs2-file-xyz.link").is_none());
    assert_eq!(
        store_file_base(&format!("csp1-{}.db", digest('a'))),
        Some(format!("csp1-{}.db", digest('a')).as_str())
    );
    assert_eq!(
        store_file_base(&format!("cs12-{}.db-wal", digest('a'))),
        Some(format!("cs12-{}.db", digest('a')).as_str())
    );
    assert_eq!(
        store_file_base(&format!("cs12-{}.db.lock", digest('a'))),
        Some(format!("cs12-{}.db", digest('a')).as_str())
    );
}

#[test]
fn open_or_build_file_preserves_lock_until_prune() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let digest: String = std::iter::repeat_n('a', 64).collect();
    let db_name = format!("cs{IMPORTER_VERSION}-{digest}.db");
    let db_path = d.join(&db_name);
    let lock_path = d.join(format!("{db_name}.lock"));

    let opened = open_or_build_file(
        &db_path,
        |p| std::fs::read_to_string(p).map_err(error),
        |pending| std::fs::write(pending, "ok").map_err(error),
    )
    .unwrap();
    assert_eq!(opened, "ok");
    assert!(
        lock_path.is_file(),
        ".lock file must NOT be unlinked while holding the flock"
    );

    let mine = d.join("complete-1");
    std::fs::write(
        &mine,
        Marker::text("/m/a.json", Some(std::slice::from_ref(&db_name))),
    )
    .unwrap();
    // Within grace period, `.lock` is preserved.
    let (removed, _) = prune(d, &mine, "/m/a.json", std::time::Duration::from_secs(3600)).unwrap();
    assert_eq!(removed, 0);
    assert!(lock_path.is_file());

    // Past grace period, `prune()` cleans up stale `.lock` while keeping the `.db`.
    let (removed, _) = prune(d, &mine, "/m/a.json", std::time::Duration::ZERO).unwrap();
    assert_eq!(removed, 1);
    assert!(!lock_path.is_file());
    assert!(db_path.is_file());
}

#[test]
fn facts_is_true_lru_and_global_trim_avoids_thrashing_new_store() {
    // 1. True LRU: reading an older entry promotes it so the unused entry is evicted.
    let mut facts = Facts::with_limits(200, 50);
    let v1 = Arc::new(serde_json::json!({"code": "1"}));
    let v2 = Arc::new(serde_json::json!({"code": "2"}));
    let v3 = Arc::new(serde_json::json!({"code": "3"}));
    facts.insert(1, v1, 100);
    facts.insert(2, v2, 100);
    // Touch 1 so 2 becomes least recently used.
    assert!(facts.get(1).is_some());
    facts.insert(3, v3, 100);
    assert!(facts.contains(1), "MRU entry 1 must survive eviction");
    assert!(facts.contains(3), "newly inserted entry 3 must be present");
    assert!(!facts.contains(2), "LRU entry 2 must be evicted");

    // 2. Global fair-share trimming trims the over-share store without thrashing the small store.
    let big = Arc::new(Mutex::new(Facts::with_limits(1000, 100)));
    let small = Arc::new(Mutex::new(Facts::with_limits(1000, 100)));
    for ord in 0..8 {
        big.lock()
            .unwrap()
            .insert(ord, Arc::new(serde_json::json!({"code": ord})), 100);
    }
    small
        .lock()
        .unwrap()
        .insert(0, Arc::new(serde_json::json!({"code": "s0"})), 100);
    small
        .lock()
        .unwrap()
        .insert(1, Arc::new(serde_json::json!({"code": "s1"})), 100);
    // Global cap 500 with 2 live stores (total 1000B, excess 500B) => big (800B) should be
    // trimmed while small (200B) keeps its entries, isolated from other concurrent tests.
    trim_facts_slice(&[Arc::clone(&small), Arc::clone(&big)], 500, 500);
    assert!(
        small.lock().unwrap().kept.len() == 2,
        "small store must not be thrashed while big store exceeds fair share"
    );
    assert!(
        big.lock().unwrap().bytes < 800,
        "over-share big store must be trimmed"
    );
}

#[test]
fn try_definition_and_reader_pool_propagate_errors_and_pool_readers() {
    let dir = tempfile::tempdir().unwrap();
    let vs = serde_json::json!({
        "resourceType": "ValueSet",
        "id": "vs-1",
        "url": "http://example.org/vs/1",
        "status": "active",
        "compose": {"include": [{"system": "http://example.org/cs", "concept": [{"code": "a"}]}]}
    });
    let row = Indexed::installed(vs, None)
        .unwrap()
        .value_set_row()
        .unwrap();
    let mut yielded = false;
    let (store, rows) = ValueSets::open_or_build(dir.path(), "testdigest", || {
        if yielded {
            Ok(None)
        } else {
            yielded = true;
            Ok(Some(vec![("vs1.json".into(), row.clone())]))
        }
    })
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(store.try_definition(rows[0].0).is_ok());
    // Missing row propagates an explicit Err instead of fabricating "{}".
    assert!(store.try_definition(999_999).is_err());

    // ValueSets reader pool allows >1 concurrent readers simultaneously.
    let r1 = store.db.take().unwrap();
    let r2 = store.db.take().unwrap();
    drop(r1);
    drop(r2);
}

#[test]
fn validation_projects_only_stored_systems_and_preserves_full_resolution() {
    let dir = tempfile::tempdir().unwrap();
    let system = "urn:test:declaration";
    let resource = json!({
        "resourceType":"CodeSystem", "url":system, "version":"1",
        "content":"complete", "caseSensitive":true, "status":"active",
        "concept":[{"code":"A","display":"Alpha"}]
    });
    let store = PackageStore::open(dir.path(), &resource).unwrap();
    let stored = Indexed::from_package_store(store).unwrap();
    let base = crate::catalog::Catalog::load(vec![], vec![]).unwrap();
    let catalog = Arc::new(base.bind_resources(vec![Arc::new(stored)]));
    let view = catalog.view(vec![], &Value::Null);
    let header = view.code_system_for_validation(system, Some("1")).unwrap();
    assert_eq!(header["content"], "not-present");
    assert_eq!(header["caseSensitive"], true);
    assert!(header.get("concept").is_none());
    assert_eq!(
        view.resolve("CodeSystem", system, Some("1")).unwrap(),
        resource
    );
    let memory = Arc::new(base.bind_resources(vec![base.index(&resource)]));
    let view = memory.view(vec![], &Value::Null);
    assert_eq!(
        view.code_system_for_validation(system, Some("1")).unwrap(),
        resource
    );
}
