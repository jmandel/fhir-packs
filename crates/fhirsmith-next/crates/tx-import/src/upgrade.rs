//! `tx-import upgrade SRC DEST`: write a file of the fhir-reading revision of
//! `tx-terminology/1` (docs/format-round4-spec.md section 9) from a round-3 file: format
//! `tx-terminology/1`, `user_version` 1, meta `requires` naming `identifier-text`. The source is
//! opened read-only and copied; the copy gets the FHIR reading of its system
//! (`reading::apply`, the importers' shared path), every derived table rebuilt from the new
//! catalog, the contracts checked, `ANALYZE`, meta `integrity`, meta `complete`, `VACUUM`, and is opened by the
//! reader before it is renamed into place.
//!
//! A file of the revision written before messages were named by id (its `compatibility`
//! carries a message's text: `unknownCodeMessage`, `filterUnknownCodeMessage`,
//! `filterRejectMessage`, `wholeSystemRefusalMessage`) is upgraded too: each text becomes the
//! `*MessageId` reference of the one message of the server's translations whose English
//! template reads as it (`{code}`, `{system}`, `{version}` filling its places), and
//! `wholeSystemRefusalMessage` is dropped (a whole-system refusal is the typed
//! `CODESYSTEM_TOO_LARGE_TO_ITERATE` issue). Nothing else in such a file changes but meta
//! `provenance.upgrade`, `integrity` and `complete`.
//!
//! A current file missing only `complete` is copied and verified against its existing
//! integrity facts before the marker is written. An unverifiable file needs re-import.
//!
//! Refused: a file already in the revision (9.2: `tx-import rebuild` re-derives one after an
//! edit), and anything older than round 3 (no `identifier-text`, another format or
//! `user_version`): such a file is re-imported with `tx-import convert`. Every round-3 file
//! has the tables, columns and catalog rows the reading starts from (each `identifier-text`
//! file was written by the round-3 importers or upgraded to their output), so the upgrade
//! changes nothing else.
use crate::writer::{
    FORMAT, Result, USER_VERSION, check_dest_overwrite, check_meta_keys, finalize_sqlite,
    open_readonly, verify_opens,
};
use chrono::Utc;
use fhirsmith_next::edition::file_facts::IDENTIFIER_TEXT;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use std::path::Path;

/// What `upgrade` does to a source (module doc).
enum Upgrade {
    /// a round-3 file: the FHIR reading applied
    Round3,
    /// a file of the revision whose `compatibility` (this value) carries message texts
    MessageTexts(Value),
    /// A finished legacy file whose integrity facts can be verified.
    Complete,
}

/// The members of a file's `compatibility` that carried a message's text, and the members that
/// name the message instead (None: dropped).
const MESSAGE_TEXTS: [(&str, Option<&str>); 4] = [
    ("unknownCodeMessage", Some("unknownCodeMessageId")),
    (
        "filterUnknownCodeMessage",
        Some("filterUnknownCodeMessageId"),
    ),
    ("filterRejectMessage", Some("filterRejectMessageId")),
    ("wholeSystemRefusalMessage", None),
];

/// `compatibility` with each message text replaced by the message it is (module doc), the
/// members kept in their order.
pub fn name_messages(compatibility: &Value) -> Result<Value> {
    let o = compatibility
        .as_object()
        .ok_or_else(|| format!("meta compatibility = {compatibility}: not a JSON object"))?;
    let mut out = serde_json::Map::new();
    for (k, v) in o {
        let Some((_, named)) = MESSAGE_TEXTS.iter().find(|(old, _)| old == k) else {
            out.insert(k.clone(), v.clone());
            continue;
        };
        let Some(named) = named else { continue };
        let text = v
            .as_str()
            .ok_or_else(|| format!("meta compatibility.{k} = {v}: not a text"))?;
        let found = fhirsmith_next::engine::messages_reading(text, &["code", "system", "version"]);
        let (id, params) = match found.as_slice() {
            [one] => one,
            [] => {
                return Err(format!(
                    "meta compatibility.{k} = {text:?}: no message of the server's translations reads as it; re-import the file"
                ));
            }
            many => {
                return Err(format!(
                    "meta compatibility.{k} = {text:?}: reads as several messages ({}); re-import the file",
                    many.iter()
                        .map(|(id, _)| id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        };
        out.insert((*named).to_owned(), json!({"id": id, "params": params}));
    }
    Ok(Value::Object(out))
}

/// Whether `src` is a file `upgrade` reads (module doc), and what it does to it; Err: why not,
/// and what to do.
fn check_source(src: &Path) -> Result<Upgrade> {
    const OLDER: &str = "older than the oldest revision tx-import upgrade reads (round 3: meta \
        requires [\"identifier-text\"]); re-import it from its source with tx-import convert";
    let db = open_readonly(src)?;
    let e = |e: rusqlite::Error| format!("{}: {e}", src.display());
    let uv: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(e)?;
    let has_meta: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta')",
            [],
            |r| r.get(0),
        )
        .map_err(e)?;
    let meta = |key: &str| -> Result<Option<String>> {
        if !has_meta {
            return Ok(None);
        }
        db.query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
            .optional()
            .map_err(e)
    };
    let format = meta("format")?;
    if uv != USER_VERSION || format.as_deref() != Some(FORMAT) {
        return Err(format!(
            "{}: not a {FORMAT} file with user_version {USER_VERSION} (format {}, user_version {uv}): {OLDER}",
            src.display(),
            format.as_deref().unwrap_or("absent"),
        ));
    }
    let requires: Vec<String> = match meta("requires")? {
        None => vec![],
        Some(raw) => serde_json::from_str(&raw)
            .map_err(|err| format!("{}: meta requires = {raw}: {err}", src.display()))?,
    };
    if requires.iter().any(|f| f == crate::reading::FHIR_READING) {
        if let Some(raw) = meta("compatibility")? {
            let v: Value = serde_json::from_str(&raw)
                .map_err(|err| format!("{}: meta compatibility = {raw}: {err}", src.display()))?;
            if MESSAGE_TEXTS.iter().any(|(m, _)| v.get(*m).is_some()) {
                return Ok(Upgrade::MessageTexts(v));
            }
        }
        if meta("complete")?.is_none() {
            if meta("integrity")?.is_none() {
                return Err(format!(
                    "{}: missing both complete and integrity, re-import it",
                    src.display()
                ));
            }
            return Ok(Upgrade::Complete);
        }
        return Err(format!(
            "{}: already in the fhir-reading revision; tx-import rebuild re-derives such a file after an edit",
            src.display()
        ));
    }
    if !requires.iter().any(|f| f == IDENTIFIER_TEXT) {
        return Err(format!(
            "{}: meta requires does not name {IDENTIFIER_TEXT}, so the file is {OLDER}",
            src.display()
        ));
    }
    Ok(Upgrade::Round3)
}

pub fn upgrade(src: &Path, dest: &Path) -> Result<Value> {
    check_dest_overwrite(dest)?;
    if let (Ok(s), Ok(d)) = (src.canonicalize(), dest.canonicalize())
        && s == d
    {
        return Err("upgrade writes a new file: give another destination".into());
    }
    let kind = check_source(src)?;
    let mut tmp_name = dest
        .file_name()
        .ok_or_else(|| format!("invalid dest path: {}", dest.display()))?
        .to_os_string();
    tmp_name.push(".upgrade.tmp");
    let tmp = dest.with_file_name(tmp_name);
    let cleanup = |tmp: &Path| {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", tmp.display()));
        }
    };
    cleanup(&tmp);
    let res = (|| -> Result<Value> {
        // (the source file is only read)
        std::fs::copy(src, &tmp)
            .map_err(|e| format!("copy {} -> {}: {e}", src.display(), tmp.display()))?;
        // The old digest already excludes completion. Check the actual copy
        // before marking it, without rewriting facts or rebuilding indexes.
        if matches!(kind, Upgrade::Complete) {
            crate::verify::verify_legacy(&tmp)?;
            let db = Connection::open(&tmp).map_err(|e| e.to_string())?;
            crate::writer::mark_complete(&db)?;
            drop(db);
            verify_opens(&tmp)?;
            std::fs::rename(&tmp, dest).map_err(|e| e.to_string())?;
            return Ok(json!({"complete": true}));
        }
        let db = Connection::open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
            .map_err(|e| e.to_string())?;
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES ('provenance.upgrade', ?1)",
            [json!({
                "by": "tx-import upgrade",
                "at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "from": src.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            })
            .to_string()],
        )
        .map_err(|e| e.to_string())?;
        if let Upgrade::MessageTexts(compatibility) = &kind {
            let named = name_messages(compatibility)?;
            db.execute(
                "UPDATE meta SET value=?1 WHERE key='compatibility'",
                [named.to_string()],
            )
            .map_err(|e| e.to_string())?;
            check_meta_keys(&db)?;
            crate::writer::check_contracts(&db)?;
            finalize_sqlite(&db, &tmp)?;
            drop(db);
            verify_opens(&tmp)?;
            std::fs::rename(&tmp, dest)
                .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), dest.display()))?;
            return Ok(json!({"compatibility": named}));
        }
        // (literal.seq, 3.4: the round-3 schema has none; its values stay NULL)
        let has_seq: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('literal') WHERE name='seq')",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if !has_seq {
            db.execute_batch("ALTER TABLE literal ADD COLUMN seq INTEGER")
                .map_err(|e| e.to_string())?;
        }
        let reading = crate::reading::apply(&db)?;
        let indexes = crate::writer::build_indexes(&db)?;
        check_meta_keys(&db)?;
        finalize_sqlite(&db, &tmp)?;
        drop(db);
        verify_opens(&tmp)?;
        std::fs::rename(&tmp, dest)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), dest.display()))?;
        Ok(json!({"reading": reading, "indexes": indexes}))
    })();
    if res.is_err() {
        cleanup(&tmp);
    }
    res
}

/// `tx-import rebuild SRC DEST` (docs/format-round4-spec.md 9.3): a file of the fhir-reading
/// revision re-derived after an edit of `conceptStatus` or `compatibility.statusReadingsIgnored`:
/// `concept.active` by the status reading (5.1) and the concepts renumbered active first
/// (`reading::renumber_active_first`) when the reading gives `inactive`, then every derived
/// table rebuilt, the contracts checked and the file finished. The source is only read.
pub fn rebuild(src: &Path, dest: &Path) -> Result<Value> {
    check_dest_overwrite(dest)?;
    if let (Ok(s), Ok(d)) = (src.canonicalize(), dest.canonicalize())
        && s == d
    {
        return Err("rebuild writes a new file: give another destination".into());
    }
    // Validate `src` read-only before copying potentially gigabytes to `.rebuild.tmp`.
    {
        let ro = open_readonly(src)?;
        if !crate::reading::is_final(&ro)? {
            return Err(format!(
                "{}: not a file of the fhir-reading revision (tx-import upgrade writes one)",
                src.display()
            ));
        }
    }
    let mut tmp_name = dest
        .file_name()
        .ok_or_else(|| format!("invalid dest path: {}", dest.display()))?
        .to_os_string();
    tmp_name.push(".rebuild.tmp");
    let tmp = dest.with_file_name(tmp_name);
    let cleanup = |tmp: &Path| {
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", tmp.display()));
        }
    };
    cleanup(&tmp);
    let res = (|| -> Result<Value> {
        std::fs::copy(src, &tmp)
            .map_err(|e| format!("copy {} -> {}: {e}", src.display(), tmp.display()))?;
        let db = Connection::open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF;")
            .map_err(|e| e.to_string())?;
        if !crate::reading::is_final(&db)? {
            return Err(format!(
                "{}: not a file of the fhir-reading revision (tx-import upgrade writes one)",
                src.display()
            ));
        }
        let disagreed = crate::reading::status_disagreements(&db)?;
        let moved = match disagreed {
            Some(k) if k > 0 => crate::reading::renumber_active_first(&db)?,
            _ => 0,
        };
        let indexes = crate::writer::build_indexes(&db)?;
        db.execute(
            "INSERT OR REPLACE INTO meta VALUES ('provenance.rebuild', ?1)",
            [json!({
                "by": "tx-import rebuild",
                "at": Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "from": src.file_name().and_then(|s| s.to_str()).unwrap_or(""),
            })
            .to_string()],
        )
        .map_err(|e| e.to_string())?;
        check_meta_keys(&db)?;
        finalize_sqlite(&db, &tmp)?;
        drop(db);
        verify_opens(&tmp)?;
        std::fs::rename(&tmp, dest)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), dest.display()))?;
        Ok(json!({"statusDisagreed": disagreed, "conceptsMoved": moved, "indexes": indexes}))
    })();
    if res.is_err() {
        cleanup(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::{PropertySpec, Writer, sha256_file};

    /// A round-3 file, as the round-3 importers wrote it: requires `identifier-text`, the
    /// round-3 catalog columns and keys.
    fn round3_file(path: &Path) {
        let mut w = Writer::create(path).unwrap();
        w.db.execute(
            "INSERT INTO code_system (cs_id,uri,version,name,content,default_language,served,concept_count,active_count) \
             VALUES (1,'http://example.org/old','1','Old','complete','en',1,2,2)",
            [],
        )
        .unwrap();
        let id = w.add_property(PropertySpec::new("alias", "identifier"));
        w.add_property(PropertySpec::new("STATUS", "literal").filterable(true));
        w.db.execute_batch(&format!(
            "INSERT INTO concept VALUES (1,1,'1-8',1,'Acyclovir'),(2,1,'2-6',1,'Albumin');
             INSERT INTO item VALUES (3,1,0,NULL,1,'en',NULL,'Acyclovir level',1,1,NULL);
             INSERT INTO identifier VALUES ({id},'12',1,0);"
        ))
        .unwrap();
        w.write_order("walk", &[1, 2], Some(2)).unwrap();
        w.set_meta("ix.ix_word.names", r#"{"items":{"designations":true}}"#);
        w.set_meta("searchTieBreak", "code");
        w.behaviour("versionAlgorithm", &json!("date"));
        w.finish_round3().unwrap();
    }

    fn meta(path: &Path, key: &str) -> Option<String> {
        open_readonly(path)
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
            .optional()
            .unwrap()
    }

    #[test]
    fn upgrade_writes_the_revision_and_leaves_the_source() {
        let dir = tempfile::tempdir().unwrap();
        let (src, dest) = (dir.path().join("old.db"), dir.path().join("new.db"));
        round3_file(&src);
        assert_eq!(
            meta(&src, "requires").as_deref(),
            Some(r#"["identifier-text"]"#)
        );
        let before = sha256_file(&src).unwrap();
        upgrade(&src, &dest).unwrap();
        assert_eq!(sha256_file(&src).unwrap(), before);
        assert_eq!(
            meta(&dest, "requires").as_deref(),
            Some(r#"["identifier-text","fhir-reading"]"#)
        );
        for gone in [
            "ix.ix_word.names",
            "searchTieBreak",
            "behaviour.versionAlgorithm",
        ] {
            assert_eq!(meta(&dest, gone), None, "{gone}");
        }
        assert!(meta(&dest, "provenance.upgrade").is_some());
        assert!(meta(&dest, "integrity").is_some());
        crate::verify::verify(&dest).unwrap();
        let ed = fhirsmith_next::edition::Edition::open(&dest).unwrap();
        assert_eq!(ed.system, "http://example.org/old");
        // the destination exists: refused without overwrite (as `tx-import upgrade` without -y)
        assert!(crate::writer::with_overwrite_policy(false, || upgrade(&src, &dest)).is_err());
        // a file of the revision: refused (9.2)
        let again = dir.path().join("again.db");
        let err = upgrade(&dest, &again).unwrap_err();
        assert!(
            err.contains("already in the fhir-reading revision"),
            "{err}"
        );
        assert!(err.contains("tx-import rebuild"), "{err}");
        assert!(!again.exists());
        // round-3 refused by rebuild before copying; upgraded file rebuilds idempotently
        let r3_rb = dir.path().join("r3_rb.db");
        assert!(rebuild(&src, &r3_rb).is_err());
        assert!(!r3_rb.exists());
        let rebuilt = dir.path().join("rebuilt.db");
        rebuild(&dest, &rebuilt).unwrap();
        crate::verify::verify(&rebuilt).unwrap();
        let cmp = crate::compare::compare_editions(&dest, &rebuilt).unwrap();
        assert!(cmp.content_equivalent, "{cmp:?}");
    }

    #[test]
    fn message_texts_become_the_messages_they_are() {
        let named = name_messages(&json!({
            "lookupNameIsTitle": true,
            "filterUnknownCodeMessage": "Code '{code}' is not in the value set",
            "filterRejectMessage": "Code '{code}' is not in the value set",
            "wholeSystemRefusalMessage": "getNextContext not supported by OMOP - too large to iterate",
            "unknownCodeMessage": "UNII Code '{code}' not found",
            "translationDisplayIsSourceDisplay": true
        }))
        .unwrap();
        assert_eq!(
            named.to_string(),
            json!({
                "lookupNameIsTitle": true,
                "filterUnknownCodeMessageId": {"id": "FILTER_CODE_NOT_IN_VALUE_SET", "params": ["code"]},
                "filterRejectMessageId": {"id": "FILTER_CODE_NOT_IN_VALUE_SET", "params": ["code"]},
                "unknownCodeMessageId": {"id": "UNII_CODE_NOT_FOUND", "params": ["code"]},
                "translationDisplayIsSourceDisplay": true
            })
            .to_string()
        );
        assert_eq!(
            name_messages(&json!({"filterUnknownCodeMessage": "Not a valid code: {code}"}))
                .unwrap(),
            json!({"filterUnknownCodeMessageId": {"id": "FILTER_CODE_NOT_VALID", "params": ["code"]}})
        );
        // a text no message reads as: re-import
        let err = name_messages(&json!({"unknownCodeMessage": "No code {code} here"})).unwrap_err();
        assert!(err.contains("re-import"), "{err}");
    }

    #[test]
    fn completion_requires_verified_legacy_facts_and_is_outside_the_digest() {
        let dir = tempfile::tempdir().unwrap();
        let r3 = dir.path().join("r3.db");
        let old = dir.path().join("old.db");
        let fixed = dir.path().join("fixed.db");
        round3_file(&r3);
        upgrade(&r3, &old).unwrap();
        let digest = meta(&old, "integrity");
        assert_eq!(meta(&old, "complete").as_deref(), Some("true"));
        for sql in [
            "UPDATE meta SET value='false' WHERE key='complete'",
            "DELETE FROM meta WHERE key='complete'",
        ] {
            Connection::open(&old).unwrap().execute(sql, []).unwrap();
            assert!(
                crate::verify::verify(&old)
                    .unwrap_err()
                    .contains("incomplete terminology file")
            );
            assert!(
                fhirsmith_next::edition::Edition::open(&old)
                    .err()
                    .unwrap()
                    .contains("re-import")
            );
        }
        upgrade(&old, &fixed).unwrap();
        assert!(meta(&old, "complete").is_none());
        assert_eq!(meta(&fixed, "integrity"), digest);
        crate::verify::verify(&fixed).unwrap();
        let bad = dir.path().join("bad.db");
        for sql in [
            "UPDATE code_system SET name='tampered'",
            "DELETE FROM meta WHERE key='integrity'",
        ] {
            Connection::open(&old).unwrap().execute(sql, []).unwrap();
            assert!(upgrade(&old, &bad).is_err());
            assert!(!bad.exists());
        }
    }

    #[test]
    fn upgrade_names_the_messages_of_a_file_of_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let (r3, cur) = (dir.path().join("r3.db"), dir.path().join("cur.db"));
        round3_file(&r3);
        upgrade(&r3, &cur).unwrap();
        // a file of the revision written before messages were named
        let old = dir.path().join("old.db");
        std::fs::copy(&cur, &old).unwrap();
        Connection::open(&old)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO meta VALUES ('compatibility', ?1)",
                [r#"{"unknownCodeMessage":"UNII Code '{code}' not found","wholeSystemRefusalMessage":"x"}"#],
            )
            .unwrap();
        let err = fhirsmith_next::edition::Edition::open(&old)
            .err()
            .expect("refused")
            .to_string();
        assert!(err.contains("re-import"), "{err}");
        let new = dir.path().join("new.db");
        upgrade(&old, &new).unwrap();
        assert_eq!(
            meta(&new, "compatibility").as_deref(),
            Some(r#"{"unknownCodeMessageId":{"id":"UNII_CODE_NOT_FOUND","params":["code"]}}"#)
        );
        crate::verify::verify(&new).unwrap();
        fhirsmith_next::edition::Edition::open(&new).unwrap();
        let cmp = crate::compare::compare_editions(&cur, &new).unwrap();
        assert!(cmp.content_equivalent, "{cmp:?}");
        // upgraded: a file of the revision, refused again
        let err = upgrade(&new, &dir.path().join("again.db")).unwrap_err();
        assert!(
            err.contains("already in the fhir-reading revision"),
            "{err}"
        );
    }

    #[test]
    fn upgrade_refuses_a_file_older_than_round_three() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("old.db");
        round3_file(&src);
        for (i, (stmt, says)) in [
            (
                "UPDATE meta SET value='[]' WHERE key='requires'",
                "does not name identifier-text",
            ),
            (
                "DELETE FROM meta WHERE key='requires'",
                "does not name identifier-text",
            ),
            ("PRAGMA user_version=0", "user_version 0"),
            (
                "UPDATE meta SET value='sqlite-v2' WHERE key='format'",
                "format sqlite-v2",
            ),
            ("DROP TABLE meta", "format absent"),
        ]
        .into_iter()
        .enumerate()
        {
            let copy = dir.path().join(format!("older{i}.db"));
            std::fs::copy(&src, &copy).unwrap();
            Connection::open(&copy)
                .unwrap()
                .execute_batch(stmt)
                .unwrap();
            let dest = dir.path().join(format!("new{i}.db"));
            let err = upgrade(&copy, &dest).unwrap_err();
            assert!(err.contains(says), "{stmt}: {err}");
            assert!(err.contains("re-import it"), "{stmt}: {err}");
            assert!(!dest.exists());
        }
    }
}
