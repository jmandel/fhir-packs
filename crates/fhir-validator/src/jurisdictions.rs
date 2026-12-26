//! Java's own names for countries, their parts and the regions of the world, which it does not ask a server for.

/// The names by kind of code, from `tools/jurisdictions.py`.
static SOURCE: &str = include_str!("../resources/jurisdictions.txt");

/// The name of a code, or what Java says of one that it does not know; `None` if the system is not one of jurisdictions.
pub fn display(system: &str, code: &str) -> Option<String> {
    let kind = match system {
        "urn:iso:std:iso:3166:-2" => "state",
        "urn:iso:std:iso:3166" => "country",
        "http://unstats.un.org/unsd/methods/m49/m49.htm" => "region",
        _ => return None,
    };
    let names = SOURCE.split("# ").find_map(|part| part.strip_prefix(kind)).unwrap_or_default();
    let name = names.lines().find_map(|l| l.split_once(' ').filter(|(c, _)| *c == code));
    Some(name.map_or_else(|| format!("Unknown {kind} code '{code}'"), |(_, name)| name.to_string()))
}

#[cfg(test)]
mod tests {
    use super::display;

    #[test]
    fn names_of_all_kinds() {
        let name = |system, code| display(system, code).unwrap_or_default();
        assert_eq!(name("urn:iso:std:iso:3166", "US"), "United States of America");
        assert_eq!(name("urn:iso:std:iso:3166:-2", "AD-02"), "Canillo (Andorra)");
        assert_eq!(name("http://unstats.un.org/unsd/methods/m49/m49.htm", "001"), "Global (Whole world)");
        assert_eq!(name("urn:iso:std:iso:3166", "001"), "Unknown country code '001'");
        assert_eq!(display("urn:iso:std:iso:3166:-3", "x"), None);
    }
}
