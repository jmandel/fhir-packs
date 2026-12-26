//! Profiles that apply to observations of vital signs because of their codes, as Java's
//! `BasePolicyAdvisorForFullValidation` has them.

use crate::definitions::FHIR_SD;
use crate::validator::node::El;
use crate::validator::path::Path;
use crate::validator::report::Messages;
use crate::validator::{Structure, Validator};

const LOINC: &str = "http://loinc.org";
const SNOMED: &str = "http://snomed.info/sct";

/// Code system, profile, its name, and the codes it applies to. The first that matches is used.
// JAVA-BUG(not-that-vital-sign): 19224-5, 97549-0, 8886-4 and four codes of SNOMED CT below are no codes of that vital
// sign.
const PROFILES: &[(&str, &str, &str, &[&str])] = &[
    (LOINC, "vitalspanel", "Vital Signs Panel", &[
        "85353-1",
    ]),
    (LOINC, "resprate", "Respiratory Rate", &[
        "9279-1", "76170-0", "76172-6", "76171-8", "19840-8", "33438-3", "76270-8", "11291-2",
    ]),
    (LOINC, "heartrate", "Heart rate", &[
        "60978-4", "73795-7", "73799-9", "76476-1", "76477-9", "8867-4", "8889-8", "8890-6",
        "8891-4", "8892-2", "8893-0", "40443-4", "55425-3", "68999-2", "11328-2", "69000-8",
        "8886-4",
    ]),
    (LOINC, "oxygensat", "Oxygen saturation", &[
        "2708-6", "19224-5", "20564-1", "2709-4", "2710-2", "2713-6", "51733-4", "59408-5",
        "59417-6", "89276-0", "97549-0",
    ]),
    (LOINC, "bodytemp", "Body temperature", &[
        "8310-5", "60834-9", "60835-6", "60836-4", "60838-0", "60955-2", "61009-7", "75539-7",
        "75987-8", "76010-8", "76011-6", "76278-1", "8309-7", "8328-7", "8329-5", "8330-3",
        "8331-1", "8332-9", "8333-7", "8334-5", "91371-5", "98657-0", "98663-8",
    ]),
    (LOINC, "bodyheight", "Body height", &[
        "8302-2", "3137-7", "3138-5", "8306-3", "8308-9",
    ]),
    (LOINC, "headcircum", "Head circumference", &[
        "9843-4", "8287-5",
    ]),
    (LOINC, "bodyweight", "Body weight", &[
        "29463-7", "3141-9", "3142-7", "75292-3", "79348-9", "8350-1", "8351-9",
    ]),
    (LOINC, "bmi", "Body mass index", &[
        "39156-5", "89270-3",
    ]),
    (LOINC, "bp", "Blood pressure systolic and diastolic", &[
        "85354-9", "35094-2", "8459-0", "76534-7", "55284-4", "8480-6",
    ]),
    (SNOMED, "vitalspanel", "Vital Signs Panel", &[
        "46680005",
    ]),
    (SNOMED, "resprate", "Respiratory Rate", &[
        "86290005", "271625008", "271306003",
    ]),
    (SNOMED, "heartrate", "Heart rate", &[
        "271306003", "249043002", "444981005", "399017001", "251670001", "429525003",
        "429614003",
    ]),
    (SNOMED, "oxygensat", "Oxygen saturation", &[
        "442476006", "431314004",
    ]),
    (SNOMED, "bodytemp", "Body temperature", &[
        "386725007", "276885007", "300076005", "1222808002", "364246006", "307047009",
        "708499008", "431598003", "698831002", "698832009", "415882003", "415974002",
        "415929009", "415945006",
    ]),
    (SNOMED, "bodyheight", "Body height", &[
        "1153637007", "1162419008", "50373000", "1162418000", "1230278008", "1162392001",
        "1162417005",
    ]),
    (SNOMED, "headcircum", "Head circumference", &[
        "363812007", "169876006", "1269262007", "363811000",
    ]),
    (SNOMED, "bodyweight", "Body weight", &[
        "735395000", "425024002", "424927000", "784399000", "1162416001", "1162415002",
    ]),
    (SNOMED, "bmi", "Body mass index", &[
        "60621009",
    ]),
    (SNOMED, "bp", "Blood pressure systolic and diastolic", &[
        "251076008", "163033001", "163035008", "386534000", "386536003", "271649006",
        "271650006", "407556006", "407554009", "716579001", "399304008",
    ]),
];

impl Validator {
    /// The profile that the codes of an observation imply.
    pub(super) fn implied_profile(&self, m: &mut Messages, el: &El, path: &Path) -> Option<Structure> {
        if !self.is_r4_plus() || el.fhir_type(&self.context) != "Observation" {
            return None;
        }
        let codings: Vec<(Option<String>, Option<String>)> =
            el.child("code")?.children_named("coding").iter().map(|c| (c.text("system"), c.text("code"))).collect();
        let (system, code, profile, name) = PROFILES.iter().find_map(|(system, profile, name, codes)| {
            let matches = |(s, c): &&(Option<String>, Option<String>)| {
                s.as_deref() == Some(system) && c.as_deref().is_some_and(|c| codes.contains(&c))
            };
            Some((system, codings.iter().find(matches)?.1.clone()?, profile, name))
        })?;
        let url = format!("{FHIR_SD}{profile}");
        let system = if *system == LOINC { "LOINC" } else { "SNOMED CT" };
        let args = [url.as_str().into(), (*name).into(), system.into(), code.as_str().into()];
        // Java gives this note whether or not notes about profiles were asked for.
        m.signpost((el, path.literal()).into(), "VALIDATION_VAL_PROFILE_SIGNPOST_OBS", &args);
        self.find_profile(&url, None)
    }
}
