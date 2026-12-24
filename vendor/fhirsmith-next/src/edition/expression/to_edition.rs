//! Translation of a SNOMED CT concept from this edition to an edition it depends on (a
//! national extension to the International Edition), from the definitions: the implicit
//! map `<edition version>?fhir_cm=edition/<module>`. A port of FHIRsmith
//! `SnomedServices.editionDependency` and `SnomedProvider.translateToEdition`
//! (tx/cs/cs-snomed.js).
use super::*;
use crate::edition::Translation;

const IS_A: &str = "116680003";
const ROOT: &str = "138875005";
const PRIMITIVE: &str = "900000000000074008";

/// The historical association reference sets an inactive concept is translated through,
/// with the relationship to the target: SAME AS, REPLACED BY, POSSIBLY EQUIVALENT TO,
/// ALTERNATIVE (translateToEdition).
const ASSOCIATIONS: &[(&str, &str)] = &[
    ("900000000000527005", "equivalent"),
    ("900000000000526001", "equivalent"),
    ("900000000000523009", "related-to"),
    ("900000000000530003", "related-to"),
];

/// An edition this one depends on: its module, the edition URI with the version this one
/// depends on, and the modules whose content belongs to it.
#[derive(Clone, Debug)]
pub(crate) struct EditionTarget {
    pub module: String,
    pub version: String,
    modules: HashSet<String>,
}

/// The edition a SNOMED CT module publishes, as FHIRsmith names it (tx/sct/editions.js).
pub(crate) fn snomed_edition_name(module: &str) -> Option<&'static str> {
    Some(match module {
        "900000000000207008" => "International Edition",
        "31000003106" => "Test Edition",
        "449081005" => "International Spanish Edition",
        "11000221109" => "Argentinian Edition",
        "32506021000036107" => "Australian Edition (with drug extension)",
        "11000234105" => "Austrian Edition",
        "11000172109" => "Belgian Edition",
        "20621000087109" => "Canadian English Edition",
        "20611000087101" => "Canadian Canadian French Edition",
        "554471000005108" => "Danish Edition",
        "11000279109" => "Czech Edition",
        "11000181102" => "Estonian Edition",
        "11000229106" => "Finnish Edition",
        "11000274103" => "German Edition",
        "1121000189102" => "Indian Edition",
        "827022005" => "IPS Terminology",
        "11000220105" => "Irish Edition",
        "11000146104" => "Netherlands Edition",
        "21000210109" => "New Zealand Edition",
        "51000202101" => "Norwegian Edition",
        "11000267109" => "Republic of Korea Edition (South Korea)",
        "900000001000122104" => "Spanish National Edition",
        "45991000052106" => "Swedish Edition",
        "2011000195101" => "Swiss Edition",
        "83821000000107" => "UK Edition",
        "999000021000000109" => "UK Clinical Edition",
        "5631000179106" => "Uruguay Edition",
        "731000124108" => "US Edition",
        "11000339101" => "Uzbekistan Edition",
        "21000325107" => "Chilean Edition",
        "5991000124107" => "US Edition (with ICD-10-CM maps)",
        "11010000107" => "LOINC Module",
        _ => return None,
    })
}

/// `http://snomed.info/[x]sct/<module>[/version/<date>]`: module and date.
fn edition_uri(uri: &str) -> Option<(&str, Option<&str>)> {
    let rest = uri
        .strip_prefix("http://snomed.info/sct/")
        .or_else(|| uri.strip_prefix("http://snomed.info/xsct/"))?;
    let (module, date) = match rest.split_once("/version/") {
        Some((module, date)) => (module, Some(date)),
        None => (rest, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(module) && date.is_none_or(|d| d.len() == 8 && digits(d))).then_some((module, date))
}

/// `(module, yyyymmdd)` of a SNOMED CT release URI (`http://snomed.info/[x]sct/<module>/version/<date>`),
/// matching FHIRsmith `releaseKey` (`tx/sct/editions.js`).
pub(crate) fn snomed_release_key(uri: &str) -> Option<(&str, &str)> {
    let (module, Some(date)) = edition_uri(uri)? else {
        return None;
    };
    Some((module, date))
}

/// The version URI a SNOMED CT cross-edition translation reports (FHIRsmith `heldReleaseVersion`,
/// `tx/sct/editions.js`): the depended-on release when this server holds it, otherwise the edition
/// URI alone.
pub(crate) fn held_release_version(
    module: &str,
    effective_time: Option<&str>,
    holds_release: impl Fn(&str, &str) -> bool,
) -> String {
    if let Some(time) = effective_time.filter(|t| !t.is_empty())
        && holds_release(module, time)
    {
        format!("http://snomed.info/sct/{module}/version/{time}")
    } else {
        format!("http://snomed.info/sct/{module}")
    }
}

impl Edition {
    /// The modules a module depends on, with the target effective time of each dependency.
    fn module_dependencies(&self, module: &str) -> impl Iterator<Item = (&str, &str)> {
        self.config
            .module_dependencies
            .iter()
            .filter(move |[m, ..]| m == module)
            .map(|[_, target, _, time]| (target.as_str(), time.as_str()))
    }

    /// The edition `target` (an edition URI, with or without a version) when this edition
    /// depends on it, on that version if one is given (FHIRsmith `editionDependency`). Its
    /// modules are its own module and, transitively, everything that depends on
    /// (`editionModules`). `holds_release` reports whether this server holds the target
    /// SNOMED CT release `(module, yyyymmdd)`.
    pub(crate) fn edition_dependency(
        &self,
        target: &str,
        holds_release: impl Fn(&str, &str) -> bool,
    ) -> Result<Option<EditionTarget>> {
        // (only asked of SNOMED CT editions: `View::edition_translation_map`)
        let (Some((module, date)), Some((mine, _))) =
            (edition_uri(target), edition_uri(&self.version))
        else {
            return Ok(None);
        };
        if self.id(module)?.is_none() {
            return Ok(None);
        }
        let Some((_, time)) = self
            .module_dependencies(mine)
            .find(|(m, time)| *m == module && date.is_none_or(|d| d == *time))
        else {
            return Ok(None);
        };
        let version =
            held_release_version(module, (!time.is_empty()).then_some(time), holds_release);
        let mut modules = HashSet::new();
        let mut todo = vec![module.to_owned()];
        while let Some(m) = todo.pop() {
            if modules.insert(m.clone()) {
                todo.extend(self.module_dependencies(&m).map(|(d, _)| d.to_owned()));
            }
        }
        Ok(Some(EditionTarget {
            module: module.to_owned(),
            version,
            modules,
        }))
    }

    fn concept_module(&self, id: Id) -> Result<Option<String>> {
        let Some((property, _)) = self.props.get("moduleId") else {
            return Ok(None);
        };
        self.db
            .prepare_cached(self.sql(
                "SELECT t.code FROM link l JOIN concept t ON t.id=l.target_id
                  WHERE l.subject_id=+?1 AND l.property_id=+?2 ORDER BY l.active DESC LIMIT 1",
            ))
            .map_err(err)?
            .query_row(params![id, property], |r| r.get(0))
            .optional()
            .map_err(err)
    }

    /// The concept's active is-a parents.
    fn concept_parents(&self, id: Id) -> Result<Vec<Id>> {
        let Some((property, _)) = self.props.get(IS_A) else {
            return Ok(vec![]);
        };
        self.db
            .prepare_cached(self.sql(
                "SELECT target_id FROM link WHERE subject_id=+?1 AND property_id=+?2 AND active=1",
            ))
            .map_err(err)?
            .query_map(params![id, property], |r| r.get(0))
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }

    fn concept_row(&self, id: Id) -> Result<(String, bool, String)> {
        self.db
            .prepare_cached(
                self.sql("SELECT code, active, COALESCE(display,'') FROM concept WHERE id=?"),
            )
            .map_err(err)?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(err)
    }

    fn primitive(&self, id: Id) -> Result<bool> {
        self.db
            .prepare_cached(self.sql(
                "SELECT EXISTS(SELECT 1 FROM link l
                  JOIN property p ON p.id=l.property_id
                  JOIN concept c ON c.id=l.target_id
                 WHERE l.subject_id=+? AND l.active=1 AND p.code='definitionStatusId'
                   AND c.code=?)",
            ))
            .map_err(err)?
            .query_row(params![id, PRIMITIVE], |r| r.get(0))
            .map_err(err)
    }

    /// The concepts an expression uses: focus concepts, attribute names and values.
    fn expression_codes<'a>(expr: &'a Expr, into: &mut Vec<&'a str>) {
        into.extend(
            expr.focus
                .iter()
                .map(String::as_str)
                .filter(|c| !c.starts_with('#') && !c.starts_with('"')),
        );
        for (name, value) in expr.groups.iter().flatten() {
            into.push(name);
            Self::expression_codes(value, into);
        }
    }

    /// FHIRsmith `ungroupNeverGroupedRefinements` (tx/sct/expressions.js): a group of one
    /// attribute that every applicable MRCM domain rule says is never grouped is written
    /// ungrouped. The stored normal form groups every attribute. Ungrouped attributes are
    /// rendered first, as FHIRsmith keeps them apart from the groups.
    fn ungroup_never_grouped(&self, expr: &Expr) -> Result<Expr> {
        let mut ungrouped = vec![];
        let mut groups = vec![];
        for group in &expr.groups {
            let never = match group.as_slice() {
                [(name, _)] => {
                    let rules = self.applicable_domain_rules(&expr.focus, name)?;
                    !rules.is_empty() && rules.iter().all(|r| r.get(1).is_some_and(|g| g != "1"))
                }
                _ => false,
            };
            if never {
                ungrouped.push(group.clone());
            } else {
                groups.push(group.clone());
            }
        }
        let mut out = Expr {
            focus: expr.focus.clone(),
            explicit_groups: vec![false; ungrouped.len()],
            groups: ungrouped,
        };
        out.explicit_groups.extend(vec![true; groups.len()]);
        out.groups.extend(groups);
        Ok(out)
    }

    /// FHIRsmith `translateToEdition`: a concept in one of the target's modules is its own
    /// translation; an inactive concept translates through its historical associations; a
    /// fully defined concept whose normal form uses only target concepts translates to the
    /// target concept with the same normal form, or else to the normal form itself; any
    /// other concept to its proximal ancestors in the target, unless those are only
    /// top-level concepts, which is reported as a message (a row with no code).
    pub(crate) fn edition_translations(
        &self,
        target: &EditionTarget,
        code: &str,
    ) -> Result<Vec<Translation>> {
        self.check_control()?;
        let Some(src) = self.id(code)? else {
            return Ok(vec![]);
        };
        let in_target = |id: Id| -> Result<bool> {
            Ok(self
                .concept_module(id)?
                .is_some_and(|m| target.modules.contains(&m)))
        };
        let mk = |code: String, display: String, relationship: &'static str| Translation {
            system: SCT.to_owned(),
            version: Some(target.version.clone()),
            code,
            display: (!display.is_empty()).then_some(display),
            relationship,
            message: None,
        };
        let (source_code, active, source_display) = self.concept_row(src)?;
        if in_target(src)? {
            return Ok(vec![mk(source_code, source_display, "equivalent")]);
        }
        if !active {
            let mut out = vec![];
            for (refset, relationship) in ASSOCIATIONS {
                for (to, display) in self.association_codes(refset, &source_code, false)? {
                    if let Some(id) = self.id(&to)?
                        && in_target(id)?
                    {
                        out.push(mk(to, display.unwrap_or_default(), relationship));
                    }
                }
            }
            return Ok(out);
        }
        if !self.primitive(src)? {
            let stored: Option<String> = self
                .db
                .prepare_cached(
                    self.sql("SELECT key FROM ix_key WHERE name='normalForm' AND id=+?"),
                )
                .map_err(err)?
                .query_row([src], |r| r.get(0))
                .optional()
                .map_err(err)?;
            // The stored form is FHIRsmith's minimal rendering of the normal form, so it is
            // the key FHIRsmith compares (`conceptWithNormalForm`).
            let normal = stored.unwrap_or_else(|| source_code.clone());
            let expr =
                Parser::parse(&normal).ok_or_else(|| EditionError::unsupported(INDETERMINATE))?;
            let mut used = vec![];
            Self::expression_codes(&expr, &mut used);
            let mut all = true;
            for c in used {
                if !self.id(c)?.map(in_target).transpose()?.unwrap_or(false) {
                    all = false;
                    break;
                }
            }
            if all {
                // the first active concept with this normal form, in concept order
                let same = self
                    .db
                    .prepare_cached(self.sql(
                        "SELECT c.id, c.code FROM ix_key n JOIN concept c ON c.id=n.id
                          WHERE n.name='normalForm' AND n.key=? AND c.active=1",
                    ))
                    .map_err(err)?
                    .query_map([&normal], |r| {
                        Ok((r.get::<_, Id>(0)?, r.get::<_, String>(1)?))
                    })
                    .map_err(err)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(err)?
                    .into_iter()
                    .min_by_key(|(_, c)| c.parse::<u64>().unwrap_or(u64::MAX));
                if let Some((id, _)) = same
                    && id != src
                    && in_target(id)?
                {
                    let (code, _, display) = self.concept_row(id)?;
                    return Ok(vec![mk(code, display, "equivalent")]);
                }
                let out = self.ungroup_never_grouped(&expr)?;
                if let Some((code, display, _)) =
                    self.render_expression(&out, 0, &HashMap::new())?
                {
                    return Ok(vec![mk(code, display, "equivalent")]);
                }
            }
        }
        // the nearest ancestors in the target: a parent there is taken and not looked beyond
        let mut ancestors = vec![];
        let mut seen = HashSet::new();
        let mut todo: std::collections::VecDeque<Id> = self.concept_parents(src)?.into();
        while let Some(p) = todo.pop_front() {
            self.check_control()?;
            if !seen.insert(p) {
                continue;
            }
            if in_target(p)? {
                ancestors.push(p);
            } else {
                todo.extend(self.concept_parents(p)?);
            }
        }
        let mut proximal = vec![];
        for &a in &ancestors {
            let (a_code, _, _) = self.concept_row(a)?;
            let mut covers = false;
            for &b in &ancestors {
                if b != a && self.subsumption(&a_code, &self.concept_row(b)?.0)? == "subsumes" {
                    covers = true;
                    break;
                }
            }
            if !covers {
                proximal.push(a);
            }
        }
        if proximal.is_empty() {
            return Ok(vec![]);
        }
        let root = self.id(ROOT)?;
        let mut useful = vec![];
        let mut named = vec![];
        for &a in &proximal {
            let (code, _, display) = self.concept_row(a)?;
            // the root or a top-level hierarchy concept (FHIRsmith: depth below 2)
            let top = match root {
                Some(r) => a == r || self.concept_parents(a)?.contains(&r),
                None => false,
            };
            named.push(format!("{code} |{display}|"));
            if !top {
                useful.push(mk(code, display, "source-is-narrower-than-target"));
            }
        }
        if useful.is_empty() {
            let edition = snomed_edition_name(&target.module).unwrap_or("Unknown Edition");
            let source = format!("{source_code} |{source_display}|");
            // TRANSLATE_SCT_EDITION_TOP_LEVEL_ONE / _MANY (translations/Messages.properties)
            let message = if named.len() == 1 {
                format!(
                    "No translation: the only {edition} ancestor of {source} is the top-level hierarchy concept {}",
                    named[0]
                )
            } else {
                format!(
                    "No translation: the only {edition} ancestors of {source} are the top-level hierarchy concepts {}",
                    named.join(", ")
                )
            };
            return Ok(vec![Translation {
                system: SCT.to_owned(),
                version: None,
                code: String::new(),
                display: None,
                relationship: "related-to",
                message: Some(message),
            }]);
        }
        Ok(useful)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Port of FHIRsmith `tests/tx/sct-held-release.test.js` (`e5d675fe`).
    #[test]
    fn held_release_version_reports_only_loaded_releases() {
        const INTL: &str = "900000000000207008";
        let mut loaded: HashSet<(String, String)> = HashSet::new();
        let note = |loaded: &mut HashSet<(String, String)>, uri: &str| {
            if let Some((m, d)) = snomed_release_key(uri) {
                loaded.insert((m.to_owned(), d.to_owned()));
            }
        };
        let check = |loaded: &HashSet<(String, String)>, module: &str, time: Option<&str>| {
            held_release_version(module, time, |m, d| {
                loaded.contains(&(m.to_owned(), d.to_owned()))
            })
        };

        // Unloaded release -> edition URI only
        assert_eq!(
            check(&loaded, INTL, Some("19990131")),
            format!("http://snomed.info/sct/{INTL}")
        );

        // Loaded release -> full release URI; another release of same edition -> edition only
        note(
            &mut loaded,
            &format!("http://snomed.info/sct/{INTL}/version/19990731"),
        );
        assert_eq!(
            check(&loaded, INTL, Some("19990731")),
            format!("http://snomed.info/sct/{INTL}/version/19990731")
        );
        assert_eq!(
            check(&loaded, INTL, Some("19990131")),
            format!("http://snomed.info/sct/{INTL}")
        );

        // Test edition (`xsct`) is noted by module and date too
        note(
            &mut loaded,
            "http://snomed.info/xsct/31000003106/version/20250909",
        );
        assert_eq!(
            check(&loaded, "31000003106", Some("20250909")),
            "http://snomed.info/sct/31000003106/version/20250909"
        );

        // No release stated, or a version URI that is not a release -> edition URI only
        note(&mut loaded, &format!("http://snomed.info/sct/{INTL}"));
        note(&mut loaded, "");
        assert_eq!(
            check(&loaded, INTL, None),
            format!("http://snomed.info/sct/{INTL}")
        );
        assert_eq!(
            check(&loaded, INTL, Some("")),
            format!("http://snomed.info/sct/{INTL}")
        );
    }

    /// The official `snomed-translate-edition-*` cases: the test edition to the
    /// International Edition it depends on.
    #[test]
    #[ignore = "requires the pinned imported SNOMED test edition"]
    fn test_edition_translates_to_the_international_edition() {
        let dir = crate::edition::test_fixtures_dir();
        let ed = Edition::open(&dir.join("sct-test-20250909-lo.db")).unwrap();
        let intl = "http://snomed.info/sct/900000000000207008";
        assert!(
            ed.edition_dependency(&format!("{intl}/version/20250201"), |_, _| false)
                .unwrap()
                .is_none()
        );
        assert!(
            ed.edition_dependency("http://snomed.info/sct/731000124108", |_, _| false)
                .unwrap()
                .is_none()
        );
        let unheld = ed.edition_dependency(intl, |_, _| false).unwrap().unwrap();
        assert_eq!(unheld.version, intl);
        let target = ed
            .edition_dependency(intl, |m, d| m == "900000000000207008" && d == "20250801")
            .unwrap()
            .unwrap();
        assert_eq!(target.version, format!("{intl}/version/20250801"));
        let one = |code: &str| {
            ed.edition_translations(&target, code)
                .unwrap()
                .into_iter()
                .map(|t| {
                    (
                        t.code,
                        t.display.unwrap_or_default(),
                        t.relationship,
                        t.message,
                    )
                })
                .collect::<Vec<_>>()
        };
        let row = |code: &str, display: &str, rel: &'static str| {
            vec![(code.to_owned(), display.to_owned(), rel, None)]
        };
        // in the International Edition already
        assert_eq!(
            one("86259008"),
            row("86259008", "Biopsy of liver", "equivalent")
        );
        // a fully defined extension concept: its normal form, laterality ungrouped
        assert_eq!(
            one("1000011000003104"),
            row(
                "64033007:272741003=24028007",
                "64033007|Kidney structure|:272741003|Laterality|=24028007|Right|",
                "equivalent"
            )
        );
        // ... and one whose normal form is that of an International concept
        assert_eq!(
            one("1000161000003101"),
            row(
                "438300009",
                "Biopsy of liver using ultrasound guidance",
                "equivalent"
            )
        );
        // primitive: the nearest International ancestor
        assert_eq!(
            one("1000261000003107"),
            row(
                "300338006",
                "Liver problem",
                "source-is-narrower-than-target"
            )
        );
        // inactive: through REPLACED BY, or nothing
        assert_eq!(
            one("1000381000003107"),
            row("4896000", "Acute toxic hepatitis", "equivalent")
        );
        assert!(one("1000351000003102").is_empty());
        // the module concept has no is-a parent
        assert!(one("31000003106").is_empty());
        // only a top-level ancestor: a message, no code
        let top = one("1000311000003101");
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].0, "");
        assert_eq!(
            top[0].3.as_deref(),
            Some(
                "No translation: the only International Edition ancestor of 1000311000003101 \
                 |Vaguely unwell about the liver| is the top-level hierarchy concept 404684003 |Clinical finding|"
            )
        );
    }
}
