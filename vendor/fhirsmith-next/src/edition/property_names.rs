//! An edition's property names, decided once at open (task 191): what a requested name reads,
//! the name a stored property is reported under, and which properties every row reads, which
//! are listed only when named and which none lists. The fact read (masked and whole),
//! `$lookup` and the `child-of` filter read this one table (docs/design/property-names.md).

use super::format1::{Catalog, Expansion, Lookup, Prop, Shape};
use std::collections::{HashMap, HashSet};

/// A property the read computes instead of reading a link or literal row: `child` (the
/// inverse of the hierarchy), LOINC `AnswerList` (of `Answer`), SNOMED CT `loinc` (an
/// identifier scheme) and `semanticTag` (of the FSN), LOINC `RELATEDNAMES2` (terms), map
/// properties (`mapping` rows), the status readings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Computed {
    Child,
    AnswerList,
    SchemeCodes,
    RelatedNames,
    Maps,
    /// a FHIR status property computed from `conceptStatus` (`shape = 'reading'`)
    Readings,
}

/// What a requested name reads: stored codes and computed properties.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reads {
    pub stored: Vec<String>,
    pub computed: Vec<Computed>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PropertyNames {
    /// Requested names read otherwise than as the stored property of that name.
    reads: HashMap<String, Reads>,
    /// Stored codes reported under another name: catalog `reported_as` (SNOMED CT
    /// `116680003` as `parent`, `definitionStatusId` as `sufficientlyDefined`).
    reported: Vec<(String, String)>,
    /// Stored codes reported as a boolean, true for this value: catalog `true_value`.
    true_values: Vec<(String, String)>,
    /// Further names a request asks for a reported name by: catalog `also_asked_as` (SNOMED CT
    /// `module` for `moduleId`, cs-snomed.js extendLookup). `$expand` lists a property by its
    /// reported name only (expand.js).
    pub lookup_aliases: Vec<(String, String)>,
    /// Names every row reads: `status`, the status literal, `notSelectable`, the properties
    /// the file reports always.
    pub always: Vec<String>,
    /// Reported names `$lookup` lists only when named: the file's `report = named` (RxNorm's
    /// links, ICD-11 `child`, ...), SNOMED CT `semanticTag` and `sufficientlyDefined`.
    pub named_only: HashSet<String>,
    /// Properties no lookup or expansion row lists, which filters still read
    /// (`_filterOnly`): the file's `report = never` (NDC `kind`, ICD-11 `residual`, CPT
    /// `modifier`, RxNorm `SUPPRESS` and its qualified `@` links).
    pub filter_only: Vec<String>,
    /// The literal every row reports its status in (LOINC `STATUS`): property id, value kind.
    pub status: Option<(i64, String)>,
    /// The catalog row each reported name is (`fhir_code`, else `code`).
    rows: HashMap<String, Prop>,
    /// The `role = 'status'` literal is never reported (its values are read for an inactive
    /// concept's status only: RxNorm).
    pub status_row_never_reported: bool,
}

impl PropertyNames {
    /// `props`: the edition's link and literal properties (code -> id, value kind); `config`:
    /// the file's `expansion = always` properties, its map and item-use properties.
    pub(super) fn new(
        catalog: &Catalog,
        props: &HashMap<String, (i64, String)>,
        config: &super::Config,
    ) -> Self {
        let mut t = Self::default();
        let mut by_id: Vec<_> = catalog.by_id.values().collect();
        by_id.sort_by_key(|p| p.id);
        // (the inverse links of the catalog, computed from the links they reverse: the
        // hierarchy's `child`, LOINC `AnswerList`)
        for p in &by_id {
            let Some(reversed) = p.inverse_of.and_then(|r| catalog.by_id.get(&r)) else {
                continue;
            };
            let computed = if reversed.subsumption {
                Computed::Child
            } else {
                Computed::AnswerList
            };
            let r = t.reads.entry(p.name().to_owned()).or_default();
            // (an inverse of another link: its name is also read as stored)
            if !reversed.subsumption {
                r.stored.push(p.code.clone());
            }
            r.computed.push(computed);
        }
        // identifier schemes whose values are codes of a system (SNOMED CT's LOINC scheme,
        // `fhir_code` `loinc`)
        for p in &by_id {
            if p.shape == Shape::Identifier && p.value_system.is_some() && !p.internal {
                let r = t.reads.entry(p.name().to_owned()).or_default();
                r.computed.push(Computed::SchemeCodes);
            }
        }
        for p in &by_id {
            if p.shape == Shape::Reading {
                let r = t.reads.entry(p.name().to_owned()).or_default();
                r.computed.push(Computed::Readings);
            }
        }
        for (_, name) in &config.map_properties {
            let r = t.reads.entry(name.clone()).or_insert_with(|| Reads {
                stored: vec![name.clone()],
                computed: vec![],
            });
            r.computed.push(Computed::Maps);
        }
        // the items of a use reported as a property (item_use.as_property)
        if let Some((_, property)) = &config.reported_use {
            let r = t.reads.entry(property.clone()).or_default();
            r.stored.push(property.clone());
            r.computed.push(Computed::RelatedNames);
        }
        t.always = ["status", "notSelectable"].map(String::from).to_vec();
        t.always.extend(config.expansion_properties.iter().cloned());
        // what the catalog says of each property's names (`fhir_code`, `also_asked_as`,
        // `true_value`) and reporting (`lookup`, `expansion`), and which literal is the status
        // (`role`)
        for p in &by_id {
            let name = p.name().to_owned();
            t.rows.insert(name.clone(), (*p).clone());
            if name != p.code {
                t.reported.push((p.code.clone(), name.clone()));
                let r = t.reads.entry(name.clone()).or_default();
                if !r.stored.contains(&p.code) && r.computed.is_empty() {
                    r.stored.push(p.code.clone());
                }
            }
            for alias in &p.also_asked_as {
                t.lookup_aliases.push((alias.clone(), name.clone()));
                let r = t.reads.entry(alias.clone()).or_default();
                r.stored.push(p.code.clone());
            }
            if let Some(v) = &p.true_value {
                t.true_values.push((p.code.clone(), v.clone()));
            }
            let never =
                p.internal || (p.lookup == Lookup::Never && p.expansion == Expansion::Never);
            if never {
                t.filter_only.push(p.code.clone());
            } else if p.lookup == Lookup::Named {
                t.named_only.insert(name);
            }
            // (a status never reported, RxNorm's, only gives an inactive concept's status:
            // `Edition::unreported_status`)
            if p.role.as_deref() == Some("status") && never {
                t.status_row_never_reported = true;
            }
            if p.role.as_deref() == Some("status") && !never && t.status.is_none() {
                t.always.push(p.code.clone());
                t.status = Some(
                    props
                        .get(&p.code)
                        .cloned()
                        .unwrap_or((p.id, "literal".to_owned())),
                );
            }
        }
        t.filter_only.sort();
        t
    }
    /// The reported name of the catalog row `pid`.
    pub fn name_of(&self, pid: i64) -> Option<&str> {
        self.rows
            .iter()
            .find(|(_, p)| p.id == pid)
            .map(|(name, _)| name.as_str())
    }
    /// The catalog row a reported name is.
    pub fn row(&self, name: &str) -> Option<&Prop> {
        self.rows.get(name)
    }
    /// What a requested name reads; None: the stored property of that name.
    pub fn reads(&self, name: &str) -> Option<&Reads> {
        self.reads.get(name)
    }
    /// The name a stored code is reported under.
    pub fn reported<'a>(&'a self, stored: &'a str) -> &'a str {
        let renamed = self.reported.iter().find(|(s, _)| s == stored);
        renamed.map_or(stored, |(_, name)| name.as_str())
    }
    /// The value a stored code reported as a boolean is true for (catalog `true_value`).
    pub fn true_value(&self, stored: &str) -> Option<&str> {
        let found = self.true_values.iter().find(|(s, _)| s == stored);
        found.map(|(_, v)| v.as_str())
    }
    /// Every name with an entry of its own, and what it reads.
    #[cfg(test)]
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Reads)> {
        self.reads
            .iter()
            .map(|(name, reads)| (name.as_str(), reads))
    }
    /// The reported name of the status literal (role `status`), where it is reported.
    pub fn status_name(&self) -> Option<&str> {
        self.name_of(self.status_pid()?)
    }
    pub fn status_pid(&self) -> Option<i64> {
        self.status.as_ref().map(|(pid, _)| *pid)
    }
}
