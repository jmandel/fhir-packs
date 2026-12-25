use super::{Edition, EditionError, Result, err};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

impl Edition {
    pub(crate) fn stored_value_set_urls(&self) -> Result<Vec<String>> {
        if self.config.postcoordination {
            return self.scale_value_set_urls();
        }
        self.db
            // resources the release defines (none of SNOMED CT, LOINC, RxNorm has one)
            .prepare("SELECT DISTINCT url FROM resource WHERE type='ValueSet' AND url IS NOT NULL")
            .map_err(err)?
            .query_map([], |row| row.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)
    }
    pub fn stored_value_set(&self, url: &str, version: Option<&str>) -> Result<Option<Value>> {
        if self.config.postcoordination {
            return self.scale_value_set(url, version);
        }
        // a stored resource is whole (no row tables)
        let raw: Option<String> = self.db.query_row("SELECT json FROM resource WHERE type='ValueSet' AND url=?1 AND (?2 IS NULL OR version=?2) ORDER BY version DESC,id DESC LIMIT 1",params![url,version],|r|r.get(0)).optional().map_err(err)?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(EditionError::storage))
            .transpose()
    }
}

/// ICD-11 scale ValueSets (meta grammar "icd11"), derived from the post-coordination
/// records as upstream `buildKnownValueSet` and the converter's earlier stored copies: one per
/// axis of a stem (relation postcoordinationAxis, field valueSet the canonical URL), including
/// `is-a` each of the axis's roots (relation postcoordinationRoot, field axisSeq).
impl Edition {
    fn axis_relation(&self, code: &str) -> Result<i64> {
        self.catalog()
            .get(code)
            .map(|p| p.id)
            .ok_or_else(|| EditionError::Storage(format!("{}: no {code} relation", self.system)))
    }
    fn scale_value_set_urls(&self) -> Result<Vec<String>> {
        let rel = self.axis_relation("postcoordinationAxis")?;
        self.db
            .prepare("SELECT DISTINCT json_extract(fields,'$[4]') FROM record WHERE relation_id=? AND active=1 AND json_extract(fields,'$[4]') IS NOT NULL")
            .map_err(err)?
            .query_map([rel], |row| row.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)
    }
    fn scale_value_set(&self, url: &str, version: Option<&str>) -> Result<Option<Value>> {
        if version.is_some_and(|v| v != self.version) {
            return Ok(None);
        }
        let rel = self.axis_relation("postcoordinationAxis")?;
        let roots = self.axis_relation("postcoordinationRoot")?;
        // the stem is the path segment before /postcoordinationScale/ when the URL is
        // {system}/{stem code}/postcoordinationScale/{axis}; else every axis row is read
        let stem = url
            .strip_prefix(&format!("{}/", self.system))
            .and_then(|rest| rest.split_once("/postcoordinationScale/"))
            .map(|(code, _)| code.to_owned());
        let stem_id = match &stem {
            Some(code) => self.id(code)?,
            None => None,
        };
        let sql = if stem_id.is_some() {
            "SELECT r.subject_id,r.seq,json_extract(r.fields,'$[1]'),c.code FROM record r JOIN concept c ON c.id=r.subject_id WHERE r.relation_id=?1 AND r.subject_id=?3 AND r.active=1 AND json_extract(r.fields,'$[4]')=?2 ORDER BY r.seq LIMIT 1"
        } else {
            "SELECT r.subject_id,r.seq,json_extract(r.fields,'$[1]'),c.code FROM record r JOIN concept c ON c.id=r.subject_id WHERE r.relation_id=?1 AND ?3 IS NULL AND r.active=1 AND json_extract(r.fields,'$[4]')=?2 ORDER BY r.subject_id,r.seq LIMIT 1"
        };
        let row: Option<(super::Id, i64, String, String)> = self
            .db
            .query_row(sql, params![rel, url, stem_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(err)?;
        let Some((stem, seq, axis_name, entity)) = row else {
            return Ok(None);
        };
        let short: Option<String> = self
            .db
            .query_row(
                "SELECT min(CAST(a.value AS TEXT)) FROM ix_by_subject a JOIN identifier i ON i.property_id=a.property_id AND i.value=a.value AND i.subject_id=a.subject_id WHERE a.subject_id=? AND i.resolves=1",
                [stem],
                |r| r.get(0),
            )
            .map_err(err)?;
        let mut stmt = self
            .db
            .prepare_cached("SELECT coalesce(c.code,json_extract(r.fields,'$[1]')) FROM record r LEFT JOIN concept c ON c.id=r.target_id WHERE r.relation_id=?1 AND r.subject_id=?2 AND r.active=1 AND json_extract(r.fields,'$[0]')=?3 ORDER BY r.seq")
            .map_err(err)?;
        let values = stmt
            .query_map(params![roots, stem, seq], |r| r.get::<_, String>(0))
            .map_err(err)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(err)?;
        let system_code = self.system.rsplit('/').next().unwrap_or("");
        let slug = format!("{system_code}-{entity}-{axis_name}").replace('/', "-");
        let id: String = format!("icd11-{slug}").chars().take(64).collect();
        let name: String = slug
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '_' {
                    ch
                } else {
                    '_'
                }
            })
            .collect();
        let label = short.as_deref().unwrap_or(&entity);
        let include: Vec<Value> = values
            .iter()
            .map(|v| json!({"system":self.system,"version":self.version,"filter":[{"property":"concept","op":"is-a","value":v}]}))
            .collect();
        Ok(Some(json!({
            "resourceType":"ValueSet","id":id,"url":url,"version":self.version,
            "name":format!("ICD11_{name}"),
            "title":format!("{axis_name} for {label}"),"status":"active","experimental":false,
            "date":self.version,"publisher":"World Health Organization",
            "description":format!("The values WHO permits on the {axis_name} postcoordination axis of {label}."),
            "compose":{"include":include},
        })))
    }
}
