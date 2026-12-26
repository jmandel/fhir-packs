//! Names of the files in a package. Java refuses a package if two readers could take different files for the same.
//!
//! Own texts: Java has no store, no lock and no prepared packages, and does not check what it unpacks.

use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

/// The files seen so far: by name without regard to case, and as they are written.
#[derive(Default)]
pub(super) struct Names(HashMap<String, String>);

/// The name as most file systems would take it.
fn normalized(name: &str) -> String {
    let name: String = name.nfc().collect::<String>().replace('\\', "/");
    let parts: Vec<&str> = name.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    parts.join("/")
}

/// Refuses a name that leads outside the package.
pub(super) fn check_path(name: &str) -> Result<(), String> {
    if name.split(['/', '\\']).any(|p| p == "..") { Err(format!("Entry with an illegal name: {name}")) } else { Ok(()) }
}

impl Names {
    /// Refuses a name that leads outside the package, and one that was seen. Published packages have examples twice,
    /// so these are allowed if the names are the same.
    pub(super) fn check(&mut self, name: &str) -> Result<(), String> {
        check_path(name)?;
        let own = normalized(name);
        let key = own.to_lowercase();
        let is_example = ["package/examples/", "package/example/"].iter().any(|f| key.starts_with(f));
        match self.0.get(&key) {
            None => {
                self.0.insert(key, name.to_string());
                Ok(())
            }
            Some(earlier) if is_example && normalized(earlier) == own => Ok(()),
            Some(earlier) if earlier == name => {
                Err(format!("Refusing to load the package - it has more than one file named {name}"))
            }
            Some(earlier) => Err(format!(
                "Refusing to load the package - it has files named {earlier} and {name}, which are the same file to some systems"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_repeated_names() {
        let mut names = Names::default();
        assert!(names.check("package/other/HEAD").is_ok() && names.check("package/other/HEAD").is_err());
        assert!(names.check("./package//other/head").is_err());
        assert!(names.check("package/example/a.json").is_ok() && names.check("package/example/a.json").is_ok());
        assert!(names.check("package/example/A.json").is_err());
        assert!(names.check("package/../x").is_err());
    }
}
