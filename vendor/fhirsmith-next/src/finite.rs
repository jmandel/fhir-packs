//! Finite provider tables extracted by tools/import_currency_states.py.
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Tables<'a> {
    #[serde(borrow)]
    currency: Vec<(&'a str, i32, &'a str, &'a str)>,
    /// the withdrawn codes (ISO 4217 list three), kept and reported as retired
    #[serde(borrow)]
    withdrawn: Vec<&'a str>,
    #[serde(borrow)]
    states: Vec<(&'a str, &'a str)>,
}

/// The display as FHIRsmith's internal providers give it: English, `preferredForLanguage`
/// (tx/cs/cs-currency.js, cs-usstates.js `designations`).
pub(crate) fn concept(code: &str, display: &str) -> Value {
    json!({"code":code,"display":display,
           "designation":[{"language":"en","use":{
               "system":"http://terminology.hl7.org/CodeSystem/hl7TermMaintInfra",
               "code":"preferredForLanguage","display":"Preferred For Language"},"value":display}]})
}

/// ISO 4217, as FHIRsmith serves it.
pub(crate) const CURRENCIES: &str = "urn:iso:std:iso:4217";

/// The bundled tables FHIRsmith's internal providers serve in place of a package's
/// CodeSystem of the same URL and version (tx/library.js registers `internal:currency`,
/// `internal:areacode` and `internal:usstates` as code system factories, which answer before
/// the code system resources of `fhir.tx.support`).
pub(crate) fn provider_wins(system: &str) -> bool {
    matches!(
        system,
        CURRENCIES | crate::procedural::M49 | "https://www.usps.com/"
    )
}

fn system(id: &str, url: &str, title: &str, concepts: Vec<Value>) -> Value {
    json!({"resourceType":"CodeSystem","id":id,"url":url,"title":title,
           "description":title,"status":"active","language":"en","caseSensitive":true,
           "content":"complete","count":concepts.len(),"concept":concepts})
}

pub(crate) fn currency_and_states() -> [Value; 2] {
    let data: Tables = serde_json::from_str(include_str!("../data/currency-states.json"))
        .expect("checked-in finite provider data");
    let concepts = data
        .currency
        .iter()
        .copied()
        .map(|(code, decimals, symbol, display)| {
            let mut fact = concept(code, display);
            // filter data only: cs-currency.js reports neither (it has no extendLookup)
            let mut properties =
                vec![json!({"code":"decimals","valueInteger":decimals,"_filterOnly":true})];
            if !symbol.is_empty() {
                properties.push(json!({"code":"symbol","valueString":symbol,"_filterOnly":true}));
            }
            // a withdrawn code is inactive with status `retired` (cs-currency.js isInactive,
            // getStatus); `inactive` is what `$lookup` lists of it
            if data.withdrawn.contains(&code) {
                properties.push(json!({"code":"status","valueCode":"retired","_filterOnly":true}));
            }
            fact["property"] = Value::Array(properties);
            fact
        })
        .collect();
    let mut currencies = system("currencies", CURRENCIES, "Currencies", concepts);
    currencies["name"] = json!("Currencies");
    currencies["property"] = json!([
        {"code":"decimals","type":"integer","description":"Number of decimal places, or -1 when not applicable"},
        {"code":"symbol","type":"string","description":"Currency symbol"}
    ]);
    // cs-currency.js doesFilter: `decimals = <n>`, nothing else
    currencies["filter"] = json!([{"code":"decimals","description":"Match decimal places","operator":["="],"value":"An integer"}]);
    let states = data
        .states
        .into_iter()
        .map(|(code, display)| concept(code, display))
        .collect();
    [
        currencies,
        system(
            "us-states",
            "https://www.usps.com/",
            "US State Codes",
            states,
        ),
    ]
}
