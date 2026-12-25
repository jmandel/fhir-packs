//! Finite tables derived from the pinned BSD-3-Clause FHIRsmith providers.
//! Source, reproduction and license are documented alongside the data.
use crate::procedural::M49;
use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const COUNTRIES: &str = "urn:iso:std:iso:3166";

#[derive(Deserialize)]
struct Country {
    user_assigned: bool,
    code: String,
    display: String,
    french: Option<String>,
    inactive: Option<bool>,
    definition: Option<String>,
}

#[derive(Deserialize)]
struct Area {
    code: String,
    display: String,
    abbreviation: Option<String>,
    category: String,
}

pub(crate) fn countries_and_areas() -> [Value; 2] {
    let (countries, areas): (Vec<Country>, Vec<Area>) =
        serde_json::from_str(include_str!("data/geography.json"))
            .expect("checked-in geography provider tables are valid");
    [country_system(countries), area_system(areas)]
}

fn country_system(rows: Vec<Country>) -> Value {
    let mut concepts = Vec::with_capacity(rows.len());
    let preferred = json!({
        "system": "http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
        "code": "preferredForLanguage",
        "display": "Preferred For Language"
    });
    for row in rows {
        let mut designations = vec![json!({"language":"en","use":preferred,"value":row.display})];
        if let Some(french) = row.french.filter(|value| !value.is_empty()) {
            designations.push(json!({"language":"fr","use":preferred,"value":french}));
        }
        let mut concept = json!({
            "code":row.code, "display":row.display, "designation":designations
        });
        if let Some(definition) = row.definition.filter(|value| !value.is_empty()) {
            concept["definition"] = definition.into();
        }
        let mut properties = Vec::new();
        if row.inactive == Some(true) {
            properties.push(json!({"code":"inactive","valueBoolean":true,"_filterOnly":true}));
        }
        if row.user_assigned {
            properties.push(json!({"code":"user-assigned","valueBoolean":true,"_filterOnly":true}));
        }
        if !properties.is_empty() {
            concept["property"] = properties.into();
        }
        concepts.push(concept);
    }
    json!({
        "resourceType": "CodeSystem", "id": "countries", "url": COUNTRIES,
        "version": "2018", "name": "CountryCodes", "title": "Country Codes",
        "description": "ISO Country Codes", "language": "en", "status": "active",
        "content": "complete", "caseSensitive": true, "count": concepts.len(),
        "property": [
            {"code":"inactive","uri":"http://hl7.org/fhir/concept-properties#inactive","type":"boolean"},
            {"code":"user-assigned","description":"ISO 3166-1 user-assigned range","type":"boolean"}
        ],
        "filter": [{"code":"code","operator":["regex"],"value":"Full code regular expression"}],
        "concept": concepts
    })
}

fn area_system(rows: Vec<Area>) -> Value {
    let concepts: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let display = match row.abbreviation.filter(|value| !value.is_empty()) {
                Some(abbreviation) => format!("{} ({abbreviation})", row.display),
                None => row.display,
            };
            // (cs-areacode.js reports no property: `class` is filter data only)
            let mut concept = crate::finite::concept(&row.code, &display);
            concept["property"] =
                json!([{"code":"class","valueCode":row.category,"_filterOnly":true}]);
            concept
        })
        .collect();
    json!({
        "resourceType": "CodeSystem", "id": "areas", "url": M49,
        "name": "RegionCodes", "title": "Region Codes",
        "description": "International area/region Codes", "language": "en", "status": "active",
        "content": "complete", "caseSensitive": true, "count": concepts.len(),
        "property": [{"code":"class","type":"code"}],
        "filter": [
            {"code":"class","operator":["="],"value":"country or region"},
            {"code":"type","operator":["="],"value":"Alias of class"}
        ],
        "concept": concepts
    })
}
