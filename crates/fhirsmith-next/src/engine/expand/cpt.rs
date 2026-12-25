//! CPT expansion cap enforcement (`expansionLimits.maxCodes`) and capped compose walking.
use super::super::*;
use super::{
    MissingListed, Selection, can_contain, can_repeat, check_walk, child_of_anchor, clause_keys,
    provider_selects, ucum_common_annotations, walks_unfiltered,
};

/// The most codes of an include's edition an expansion may list or walk: the edition's
/// `expansionLimits.maxCodes` (CPT 1,000, by agreement between the AMA and HL7: FHIRsmith
/// cs-cpt.js `expandLimitation`); 0: no limit.
pub(super) fn clause_limit(node: &Node, c: &Clause) -> usize {
    c.system
        .as_deref()
        .map_or(0, |s| node.view.expansion_limit(s, &c.version))
}

/// An include of an edition with an expansion limit.
pub(super) fn cpt_clause(node: &Node, c: &Clause) -> bool {
    clause_limit(node, c) > 0
}

/// Whether codes of an edition with an expansion limit can reach the expansion: an include
/// of one, or an import of a value set that has one.
pub(super) fn involves_cpt(node: &Node) -> bool {
    // (each value set once: an import graph can reach one by many paths)
    fn walk(node: &Node, visited: &mut HashSet<NodeId>) -> bool {
        visited.insert(node.id)
            && node.stored.is_none()
            && node
                .includes
                .iter()
                .any(|c| cpt_clause(node, c) || c.imports.iter().any(|child| walk(child, visited)))
    }
    walk(node, &mut HashSet::new())
}

/// The codes of a compose with CPT codes, walked as FHIRsmith walks it (tx/workers/expand.js
/// `includeCodes`, `includeCode`, `#overSystemCap`, `#capReached`, `#noteCapCut`): includes in
/// order, each code tested against the excludes, then against the cap, then for a repeat.
/// Every CPT code an include of the edition walks counts against the cap, a repeat too; once
/// 1,000 have been counted the rest are left out (a whole-system include stops there), and
/// `cut` says the cap did so before the page asked for (`page_end`; none: every code) was
/// full. An imported value set is expanded on its own (`expandValueSet`), so an include has
/// only the codes that walk lists (at most 1,000 CPT codes), and they do not count against
/// this expansion's cap. `total` adds, for each include, the codes it added; for a
/// whole-system include of CPT with no excludes, every code of the edition, and with
/// `count_only` (count = 0) that include is counted without a walk, so later includes do
/// not see its codes as repeats.
pub(super) struct CptWalk {
    pub(super) selection: Selection,
    pub(super) walked: usize,
    pub(super) total: usize,
    pub(super) cut: bool,
    pub(super) has_duplicate: bool,
    /// the system and limit of the last include walked with a limit
    pub(super) limited: Option<(String, usize)>,
}

pub(super) fn cpt_walk(
    node: &Node,
    text: Option<&str>,
    active: bool,
    missing: &MissingListed,
    page_end: Option<usize>,
    stop: Option<usize>,
    count_only: bool,
) -> Tx<CptWalk> {
    node.view.check()?;
    let filled = |n: usize| page_end.is_some_and(|end| n >= end);
    let reached_stop = |walked: usize, mem_len: usize| {
        stop.is_some_and(|st| walked >= st && filled(mem_len))
    };
    let mut seen = KeySet::default();
    let mut members = Vec::new();
    let mut ends = Vec::new();
    let mut touched_systems: Vec<(String, String)> = Vec::new();
    let mut record_touched = |sys: &str, ver: &str| {
        if !touched_systems.iter().any(|(s, v)| s == sys && v == ver) {
            touched_systems.push((sys.to_owned(), ver.to_owned()));
        }
    };
    let (mut closed, mut counted, mut walked, mut total, mut cut, mut has_duplicate) =
        (true, 0usize, 0usize, 0usize, false, false);
    let mut limited = None;
    let includes = node.ordered_includes();
    for (idx, c) in includes.iter().copied().enumerate() {
        if reached_stop(walked, members.len()) {
            break;
        }
        node.view.check()?;
        let limit = clause_limit(node, c);
        let cpt = limit > 0;
        if cpt {
            limited = c.system.clone().map(|s| (s, limit));
        }
        // (an include with no concepts or filters walks every code of the edition, testing
        // each against its imports after the cap)
        let walks_all = cpt && walks_unfiltered(c) && c.concepts.is_empty();
        let whole = walks_all && c.imports.is_empty();

        // Fast path for a non-CPT include during a paged walk (`stop.is_some()`): when no
        // exclude or earlier include can share codes with it, query only the remaining rows
        // needed for the page (0 rows once the page is already full!) and stop immediately
        // if its count reaches `stop` (or skip materializing it if no later include repeats it).
        if let Some(st) = stop
            && !cpt
            && let Some(s) = c.system.as_deref()
            && c.concepts.is_empty()
            && c.imports.is_empty()
            && let Some(fhir) = c.filters.fhir_only()
            && !node.excludes.iter().any(|e| can_contain(e, s))
            && !includes[..idx]
                .iter()
                .any(|e| can_repeat(node, e, s, &c.version))
            && !(!node.view.has_native_edition(s, &c.version) && child_of_anchor(fhir).is_some())
        {
            let remaining = page_end.map_or(0, |end| end.saturating_sub(members.len()));
            let usual = if fhir.is_empty() && text.is_none() && !provider_selects(node) {
                node.view.usual_whole_page(
                    s,
                    ver(&c.version),
                    active || node.active,
                    0,
                    remaining,
                )?
            } else {
                None
            };
            let p = match usual {
                Some(p) => p,
                None => node
                    .view
                    .page(
                        s,
                        ver(&c.version),
                        fhir,
                        active || node.active,
                        text,
                        0,
                        remaining,
                    )
                    .map_err(|e| c.locate(e))?,
            };
            let later_repeats = includes[idx + 1..]
                .iter()
                .any(|e| can_repeat(node, e, s, &c.version));
            let next_walked = walked.saturating_add(p.total);
            let will_stop = next_walked >= st && filled(members.len() + p.codes.len());
            if will_stop || !later_repeats {
                closed &= p.closed;
                if p.total > 0 {
                    record_touched(s, &c.version);
                }
                if remaining > 0 && !p.codes.is_empty() {
                    let source = Rc::new(node.view.clone());
                    let annotations = ucum_common_annotations(&node.view, s, fhir, true);
                    for code in p.codes {
                        let annotation = annotations.get(&code).cloned().map(Into::into);
                        members.push(Member {
                            key: Key {
                                system: s.to_owned(),
                                version: c.version.clone(),
                                code,
                            },
                            annotation,
                            stored_declarations: None,
                            source: Some(source.clone()),
                            with_version: node.doing_version,
                            stored_index: None,
                        });
                    }
                }
                walked = next_walked;
                total = total.saturating_add(p.total);
                ends.push((walked, closed));
                if will_stop {
                    break;
                }
                continue;
            }
        }

        let (selected, size) = if whole && node.excludes.is_empty() && c.filters.is_empty() {
            let s = c.system.as_deref().unwrap_or_default();
            let page_limit = if count_only {
                0
            } else {
                limit.saturating_sub(counted).saturating_add(1)
            };
            let usual = if text.is_none() && !provider_selects(node) {
                node.view.usual_whole_page(
                    s,
                    ver(&c.version),
                    active || node.active,
                    0,
                    page_limit,
                )?
            } else {
                None
            };
            let p = match usual {
                Some(p) => p,
                None => node
                    .view
                    .page(
                        s,
                        ver(&c.version),
                        &[],
                        active || node.active,
                        text,
                        0,
                        page_limit,
                    )
                    .map_err(|e| c.locate(e))?,
            };
            check_walk(p.total)?;
            let members = p
                .codes
                .into_iter()
                .map(|code| {
                    Member::plain(Key {
                        system: s.to_owned(),
                        version: c.version.clone(),
                        code,
                    })
                })
                .collect();
            (
                Selection {
                    members,
                    edition_rows: None,
                    closed: p.closed,
                    ends: vec![],
                    ..Default::default()
                },
                p.total,
            )
        } else {
            let mut selected = clause_keys(node, c, text, active, missing)?;
            // an imported value set with CPT codes has only the codes its own capped walk lists
            for child in c.imports.iter().filter(|child| involves_cpt(child)) {
                let listed: HashSet<(String, String)> =
                    cpt_walk(child, text, active, missing, None, None, false)?
                        .selection
                        .members
                        .into_iter()
                        .map(|m| (m.key.system, m.key.code))
                        .collect();
                selected
                    .members
                    .retain(|m| listed.contains(&(m.key.system.clone(), m.key.code.clone())));
            }
            let size = selected.members.len();
            (selected, size)
        };
        closed &= selected.closed;
        if whole && count_only && node.excludes.is_empty() {
            total += size;
            ends.push((walked, closed));
            continue;
        }
        let source = Rc::new(node.view.clone());
        let (mut added, mut stopped, mut last_counted) = (0, false, None);
        for (i, mut m) in selected.members.into_iter().enumerate() {
            if i % 256 == 0 {
                node.view.check()?
            }
            if walks_all && counted >= limit {
                cut |= !filled(members.len());
                stopped = true;
                break;
            }
            if node.excluded(&m.key)? {
                continue;
            }
            if cpt {
                if counted >= limit {
                    cut |= !filled(members.len());
                    continue;
                }
                counted += 1;
                last_counted = Some(m.key.code.clone());
            }
            if !seen.insert(node.identity(&m.key)) {
                has_duplicate = true;
                continue;
            }
            check_walk(seen.len())?;
            record_touched(&m.key.system, &m.key.version);
            if m.source.is_none() {
                m.source = Some(source.clone())
            }
            if node.doing_version {
                m.with_version = true;
            }
            members.push(m);
            walked += 1;
            added += 1;
            if reached_stop(walked, members.len()) {
                stopped = true;
                break;
            }
        }
        // the walk of every code goes on past the last one its imports have, and stops at
        // the cap if the edition has more codes
        if walks_all && !stopped && counted >= limit && last_counted.is_some() {
            let version = ver(&c.version);
            let system = c.system.as_deref().unwrap_or_default();
            let size = node
                .view
                .page(system, version, &[], false, None, 0, 0)?
                .total;
            let last = node
                .view
                .page(system, version, &[], false, None, size.saturating_sub(1), 1)?
                .codes
                .pop();
            if last != last_counted {
                cut |= !filled(members.len());
            }
        }
        total += if whole && node.excludes.is_empty() {
            size
        } else {
            added
        };
        ends.push((walked, closed));
        if reached_stop(walked, members.len()) {
            break;
        }
    }
    Ok(CptWalk {
        selection: Selection {
            members,
            edition_rows: None,
            closed,
            ends,
            touched_systems,
        },
        walked,
        total,
        cut,
        has_duplicate,
        limited,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Catalog;
    use crate::engine::expand::expand;
    use serde_json::json;
    use std::path::Path;
    use std::sync::Arc;

    fn make_capped_edition(path: &Path, uri: &str, version: &str, max_codes: usize, total: usize) {
        let _ = std::fs::remove_file(path);
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE code_system(cs_id INTEGER PRIMARY KEY,uri TEXT NOT NULL,version TEXT NOT NULL,
               name,title,description,release_date,content TEXT NOT NULL,case_sensitive,hierarchy_meaning,
               default_language,compositional,served INTEGER NOT NULL,concept_count INTEGER NOT NULL,
               active_count INTEGER NOT NULL,resource);
             CREATE TABLE meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) WITHOUT ROWID;
             CREATE TABLE concept(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,
               active INTEGER NOT NULL,display TEXT);
             CREATE UNIQUE INDEX concept_code ON concept(cs_id,code);
             CREATE TABLE item(id INTEGER PRIMARY KEY,concept_id INTEGER NOT NULL,kind INTEGER NOT NULL,
               external_id,cs_id INTEGER NOT NULL,language,use_id,text TEXT NOT NULL,active INTEGER NOT NULL,
               preferred INTEGER NOT NULL DEFAULT 0,rank INTEGER);
             CREATE INDEX item_concept ON item(concept_id);
             CREATE TABLE item_use(use_id INTEGER PRIMARY KEY,system,code TEXT NOT NULL,display,role,
               as_property,language_display_rank);
             CREATE TABLE property(id INTEGER PRIMARY KEY,cs_id INTEGER NOT NULL,code TEXT NOT NULL,fhir_code,
               also_asked_as,uri,display,concept_id,shape TEXT NOT NULL,role,fhir_type,subject_kind,
               subsumption INTEGER NOT NULL DEFAULT 0,closure_from,refinable INTEGER NOT NULL DEFAULT 0,
               wildcard INTEGER NOT NULL DEFAULT 0,inverse_of,by_target INTEGER NOT NULL DEFAULT 0,
               by_subject INTEGER NOT NULL DEFAULT 0,ordered INTEGER NOT NULL DEFAULT 0,
               lookup TEXT NOT NULL DEFAULT 'default',expansion TEXT NOT NULL DEFAULT 'asked',lookup_rank,
               expansion_rank,true_value,presentation,value_system,internal INTEGER NOT NULL DEFAULT 0,
               alias_parameter,alias_extension,alias_literals,fields,UNIQUE(cs_id,code));
             CREATE TABLE filter(id INTEGER PRIMARY KEY,code,code_pattern,code_any_case INTEGER NOT NULL DEFAULT 0,
               description,operators TEXT NOT NULL,reads TEXT NOT NULL,allowed_values,value_prefix,
               value_case TEXT NOT NULL DEFAULT 'any',value_as_display INTEGER NOT NULL DEFAULT 0,where_literal,
               then_link);
             CREATE TABLE property_member(parent_id,child_id,PRIMARY KEY(parent_id,child_id)) WITHOUT ROWID;
             CREATE TABLE link(subject_id,property_id,group_id,target_id,active,seq,
               PRIMARY KEY(subject_id,property_id,group_id,target_id,active)) WITHOUT ROWID;
             CREATE TABLE literal(subject_id,property_id,group_id,value NOT NULL,active,seq,
               PRIMARY KEY(subject_id,property_id,group_id,value,active)) WITHOUT ROWID;
             CREATE TABLE identifier(property_id,value TEXT NOT NULL,subject_id,resolves INTEGER NOT NULL DEFAULT 0,
               PRIMARY KEY(property_id,value,subject_id)) WITHOUT ROWID;
             CREATE INDEX identifier_code ON identifier(value) WHERE resolves>0;
             CREATE TABLE record(relation_id,subject_id,seq,target_id,active,fields,
               PRIMARY KEY(relation_id,subject_id,seq)) WITHOUT ROWID;
             CREATE TABLE value_label(property_id,value,display,PRIMARY KEY(property_id,value)) WITHOUT ROWID;
             CREATE TABLE mapping(concept_id,property_id,system,version,code,display,relationship,
               PRIMARY KEY(concept_id,system,code)) WITHOUT ROWID;
             CREATE TABLE resource(type,id,url,version,json,PRIMARY KEY(type,id)) WITHOUT ROWID;
             CREATE TABLE node_extra(id INTEGER PRIMARY KEY,json TEXT NOT NULL);
             CREATE TABLE ix_set(kind,property_id,value_kind,value,card,data BLOB,
               PRIMARY KEY(kind,property_id,value,value_kind)) WITHOUT ROWID;
             CREATE TABLE ix_in(target_id,property_id,active,group_id,seq,subject_id,
               PRIMARY KEY(target_id,property_id,active,group_id,seq,subject_id)) WITHOUT ROWID;
             CREATE TABLE ix_by_subject(subject_id,property_id,value,
               PRIMARY KEY(subject_id,property_id,value)) WITHOUT ROWID;
             CREATE TABLE ix_order(name,block,data BLOB,PRIMARY KEY(name,block)) WITHOUT ROWID;
             CREATE TABLE ix_key(name,key,id,PRIMARY KEY(name,key,id)) WITHOUT ROWID;
             CREATE TABLE ix_word(lang TEXT NOT NULL,word TEXT NOT NULL,stem TEXT NOT NULL,ids BLOB NOT NULL,
               PRIMARY KEY(lang,word)) WITHOUT ROWID;
             CREATE VIRTUAL TABLE ix_text_display USING fts5(text,tokenize='trigram',content='');
             CREATE VIRTUAL TABLE ix_text_item USING fts5(text,tokenize='trigram',content='');",
        )
        .unwrap();
        let n = total as u32;
        db.execute(
            "INSERT INTO code_system VALUES(1,?1,?2,'CappedTest',NULL,NULL,NULL,'complete',1,NULL,'en',1,1,?3,?3,?4)",
            rusqlite::params![
                uri,
                version,
                n,
                json!({"resourceType": "CodeSystem", "url": uri, "version": version}).to_string()
            ],
        )
        .unwrap();
        db.execute("INSERT INTO meta VALUES('format','tx-terminology/1')", [])
            .unwrap();
        db.execute(
            "INSERT INTO meta VALUES('complete','true'),('requires','[\"identifier-text\",\"fhir-reading\"]')",
            [],
        )
        .unwrap();
        if max_codes > 0 {
            db.execute(
                "INSERT INTO meta VALUES('expansionLimits', ?1)",
                [format!(r#"{{"maxCodes":{max_codes}}}"#)],
            )
            .unwrap();
        }
        for id in 1..=n {
            let code = format!("C{id:03}");
            let disp = format!("Capped code {id}");
            db.execute(
                "INSERT INTO concept VALUES(?1,1,?2,1,?3)",
                rusqlite::params![id, code, disp],
            )
            .unwrap();
            db.execute(
                "INSERT INTO item(id,concept_id,kind,cs_id,language,text,active,preferred) VALUES(?1,?2,0,1,'en',?3,1,0)",
                rusqlite::params![n + id, id, disp],
            )
            .unwrap();
        }
        let walk: Vec<u8> = (1..=n).flat_map(u32::to_le_bytes).collect();
        db.execute("INSERT INTO ix_order VALUES('walk',0,?1)", [walk])
            .unwrap();
        let mut blob = Vec::new();
        blob.extend(12346u32.to_le_bytes());
        blob.extend(1u32.to_le_bytes());
        blob.extend(0u16.to_le_bytes());
        blob.extend(((n - 1) as u16).to_le_bytes());
        blob.extend(16u32.to_le_bytes());
        for id in 1..=n {
            blob.extend((id as u16).to_le_bytes());
        }
        for kind in [1u32, 2, 3] {
            db.execute(
                "INSERT INTO ix_set VALUES(?1,0,0,0,?2,?3)",
                rusqlite::params![kind, n, blob],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO ix_text_display(rowid,text) SELECT id,display FROM concept",
            [],
        )
        .unwrap();
    }

    #[test]
    fn cpt_walk_records_ends_so_paged_expand_stops_before_deferred_unknown_system() {
        let dir =
            std::env::temp_dir().join(format!("fhirsmith-t268-cpt-ends-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("capped.db");
        let capped_uri = "http://example.org/CodeSystem/capped-cpt";
        make_capped_edition(&db_path, capped_uri, "2023", 3, 6);

        let second_uri = "http://example.org/CodeSystem/second";
        let trailing_uri = "http://example.org/CodeSystem/trailing";
        let unknown_uri = "http://example.org/CodeSystem/unknown-hcpcs";

        let second_concepts: Vec<Value> = (1..=10)
            .map(|i| json!({"code": format!("S{i:02}"), "display": format!("Second {i}")}))
            .collect();
        let resources = vec![
            json!({
                "resourceType": "CodeSystem",
                "url": second_uri,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": second_concepts
            }),
            json!({
                "resourceType": "CodeSystem",
                "url": trailing_uri,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "T1", "display": "Trailing 1"}]
            }),
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/ValueSet/us-core-proc-like",
                "version": "1.0",
                "status": "active",
                "compose": {
                    "include": [
                        {"system": capped_uri},
                        {"system": second_uri},
                        {"system": unknown_uri},
                        {"system": trailing_uri}
                    ]
                }
            }),
        ];

        let catalog = Arc::new(Catalog::load(vec![db_path.clone()], resources).unwrap());

        // 1. Paged expand where include[0] (3 codes) + include[1] (10 codes) = 13 >= limit (5):
        //    must stop at include[1], succeed with 200, emit 3 codes, omit `total`, and
        //    report `used-codesystem` only for include[0] & include[1] (not trailing_uri).
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part(
                    "url",
                    "valueUri",
                    "http://example.org/ValueSet/us-core-proc-like",
                ),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 5),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None)
                .expect("paged CPT walk should stop before unknown system");
            let exp = &expanded["expansion"];
            assert!(
                exp.get("total").is_none(),
                "expected total omitted when walk stops at limit"
            );
            let contains = list(exp, "contains");
            assert_eq!(contains.len(), 3);
            assert_eq!(contains[0]["code"], "C001");
            assert_eq!(contains[2]["code"], "C003");
            let used_cs: Vec<&str> = list(exp, "parameter")
                .iter()
                .filter(|p| p["name"] == "used-codesystem")
                .filter_map(|p| p["valueUri"].as_str())
                .collect();
            assert_eq!(
                used_cs,
                vec![format!("{capped_uri}|2023"), format!("{second_uri}|1.0")],
                "must not report trailing_uri past the stopped include"
            );
        }

        // 2. Paged expand where include[0] + include[1] (13) < limit (50):
        //    reaches include[2] (unknown_uri) and must fail with 422 UNKNOWN_CODESYSTEM_EXP.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part(
                    "url",
                    "valueUri",
                    "http://example.org/ValueSet/us-core-proc-like",
                ),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 50),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let err = expand(&view, &params, None).unwrap_err();
            assert_eq!(err.status, 422);
            assert!(
                err.message.contains(unknown_uri),
                "expected UNKNOWN_CODESYSTEM_EXP for {unknown_uri}, got: {}",
                err.message
            );
        }

        // 3. Unpaged expand must fail with 422 UNKNOWN_CODESYSTEM_EXP for unknown_uri.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![part(
                "url",
                "valueUri",
                "http://example.org/ValueSet/us-core-proc-like",
            )]);
            let view = catalog.view(vec![], &params).for_expansion();
            let err = expand(&view, &params, None).unwrap_err();
            assert_eq!(err.status, 422);
            assert!(
                err.message.contains(unknown_uri),
                "expected UNKNOWN_CODESYSTEM_EXP for {unknown_uri}, got: {}",
                err.message
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cpt_walk_early_stops_without_materializing_trailing_includes_and_supports_offset_into_second()
    {
        let dir = std::env::temp_dir().join(format!(
            "fhirsmith-perf22-cpt-early-stop-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cpt_path = dir.join("cpt.db");
        let second_path = dir.join("second.db");
        let cpt_uri = "http://example.org/CodeSystem/perf-cpt";
        let second_uri = "http://example.org/CodeSystem/perf-second";
        let third_uri = "http://example.org/CodeSystem/perf-third";
        let third_supp_uri = "http://example.org/CodeSystem/perf-third-supp";
        // CPT capped at 3 (total 6); second edition uncapped with 20 codes (max_codes = 0).
        make_capped_edition(&cpt_path, cpt_uri, "2024", 3, 6);
        make_capped_edition(&second_path, second_uri, "2024", 0, 20);

        let resources = vec![
            json!({
                "resourceType": "CodeSystem",
                "url": third_uri,
                "version": "1.0",
                "status": "active",
                "content": "complete",
                "concept": [{"code": "T1", "display": "Third 1"}]
            }),
            json!({
                "resourceType": "CodeSystem",
                "url": third_supp_uri,
                "version": "1.0",
                "status": "active",
                "content": "supplement",
                "supplements": third_uri,
                "concept": [{"code": "T1", "display": "Third 1 supp"}]
            }),
            json!({
                "resourceType": "ValueSet",
                "url": "http://example.org/ValueSet/perf-cpt-multi",
                "version": "1.0",
                "status": "active",
                "extension": [{
                    "url": "http://hl7.org/fhir/StructureDefinition/valueset-supplement",
                    "valueCanonical": third_supp_uri
                }],
                "compose": {
                    "include": [
                        {"system": cpt_uri},
                        {"system": second_uri},
                        {"system": third_uri}
                    ]
                }
            }),
        ];

        let catalog = Arc::new(Catalog::load(vec![cpt_path, second_path], resources).unwrap());

        // 1. Paged expand filled by CPT (count=3, offset=0, limit=5): stops at include[1]
        //    (3 + 20 = 23 >= 5), omits total, does not report third_uri or third_supp_uri,
        //    and does not emit VALUESET_EXPANSION_CODESYSTEM_LIMITED because page was filled.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part("url", "valueUri", "http://example.org/ValueSet/perf-cpt-multi"),
                part("count", "valueInteger", 3),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 5),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            let exp = &expanded["expansion"];
            assert!(exp.get("total").is_none());
            let contains = list(exp, "contains");
            assert_eq!(contains.len(), 3);
            assert_eq!(contains[0]["code"], "C001");
            assert_eq!(contains[2]["code"], "C003");
            let used_cs: Vec<&str> = list(exp, "parameter")
                .iter()
                .filter(|p| p["name"] == "used-codesystem")
                .filter_map(|p| p["valueUri"].as_str())
                .collect();
            assert_eq!(
                used_cs,
                vec![format!("{cpt_uri}|2024"), format!("{second_uri}|2024")]
            );
            assert!(
                !list(exp, "parameter")
                    .iter()
                    .any(|p| p["name"] == "used-supplement" && p["valueUri"].as_str().unwrap_or("").starts_with(third_supp_uri)),
                "must not report supplement of unreached include[2]"
            );
            assert!(expanded.get("contained").is_none());
        }

        // 2. Paged expand starting in include[1] (offset=3, count=2, limit=5): fetches only
        //    the 2 codes from include[1] and stops without reaching include[2].
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part("url", "valueUri", "http://example.org/ValueSet/perf-cpt-multi"),
                part("count", "valueInteger", 2),
                part("offset", "valueInteger", 3),
                part("limit", "valueInteger", 5),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            let exp = &expanded["expansion"];
            assert!(exp.get("total").is_none());
            let contains = list(exp, "contains");
            assert_eq!(contains.len(), 2);
            assert_eq!(contains[0]["system"], second_uri);
            assert_eq!(contains[0]["code"], "C001");
            assert_eq!(contains[1]["code"], "C002");
        }

        // 3. Paged expand where page is NOT filled by CPT alone (count=5, offset=0, limit=50):
        //    must still emit VALUESET_EXPANSION_CODESYSTEM_LIMITED warning and total = 6 + 20 + 1 = 27.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part("url", "valueUri", "http://example.org/ValueSet/perf-cpt-multi"),
                part("count", "valueInteger", 5),
                part("offset", "valueInteger", 0),
                part("limit", "valueInteger", 50),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            let exp = &expanded["expansion"];
            assert_eq!(exp["total"], 27);
            let contains = list(exp, "contains");
            assert_eq!(contains.len(), 5);
            assert_eq!(contains[0]["system"], cpt_uri);
            assert_eq!(contains[3]["system"], second_uri);
            assert!(
                expanded.to_string().contains("VALUESET_EXPANSION_CODESYSTEM_LIMITED"),
                "expected CPT limit warning when cap cut before page filled: {expanded}"
            );
        }

        // 4. count=0 (count-only): reports exact total = 27 without emitting rows.
        {
            let _scope = crate::edition::typed::RequestScope::start(false);
            let params = parameters(vec![
                part("url", "valueUri", "http://example.org/ValueSet/perf-cpt-multi"),
                part("count", "valueInteger", 0),
            ]);
            let view = catalog.view(vec![], &params).for_expansion();
            let expanded = expand(&view, &params, None).unwrap();
            assert_eq!(expanded["expansion"]["total"], 27);
            assert!(list(&expanded["expansion"], "contains").is_empty());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
