//! Jurisdictions by the names that Java's command line has for them. `tools/cli/jurisdictions.py` makes the list.

use crate::console::Thrown;

const NAMES: &str = include_str!("jurisdictions.txt");
const COUNTRIES: &str = "urn:iso:std:iso:3166";
const PARTS: &str = "urn:iso:std:iso:3166:-2";
const REGIONS: &str = "http://unstats.un.org/unsd/methods/m49/m49.htm";

fn name(kind: &str, code: &str) -> Option<&'static str> {
    NAMES.lines().find_map(|l| l.strip_prefix(kind)?.strip_prefix('\t')?.strip_prefix(code)?.strip_prefix('\t'))
}

/// System and code, from those or from a country such as `au`, or `global`.
pub fn read(text: &str) -> Result<(String, String), Thrown> {
    if let Some((system, code)) = text.split_once('#').filter(|(s, _)| [COUNTRIES, PARTS, REGIONS].contains(s)) {
        return Ok((system.into(), code.into()));
    }
    let country = text.to_uppercase();
    match text {
        "uv" | "world" | "global" => Ok((REGIONS.into(), "001".into())),
        _ if country.len() == 2 && name("3166", &country).is_some() => Ok((COUNTRIES.into(), country)),
        _ => Err(Thrown::fhir(format!("Unable to understand Jurisdiction '{text}'"))),
    }
}

/// As Java shows it.
pub fn shown(system: &str, code: &str) -> String {
    let (kind, unknown) = match system {
        REGIONS => ("m49", "region"),
        COUNTRIES => ("3166", "country"),
        _ => ("3166-2", "state"),
    };
    name(kind, code).map_or_else(|| format!("Unknown {unknown} code '{code}'"), str::to_string)
}

/// What the locale of a country is called. Java has other names there, but only for a few.
pub fn country(code: &str) -> &'static str {
    match code {
        "US" => "United States",
        "GB" => "United Kingdom",
        _ => name("3166", code).unwrap_or(""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_shows_jurisdictions() {
        let shown = |text| read(text).map(|(s, c)| shown(&s, &c)).unwrap();
        assert_eq!(shown("au"), "Australia");
        assert_eq!(shown("global"), "Global (Whole world)");
        assert_eq!(shown("urn:iso:std:iso:3166:-2#US-CA"), "California (United States)");
        assert_eq!(shown("urn:iso:std:iso:3166#X"), "Unknown country code 'X'");
        assert_eq!(read("urn:iso:std:iso:3166:-2#US-CA").unwrap().1, "US-CA");
        assert!(read("nowhere").is_err() && read("xx").is_err());
    }
}
