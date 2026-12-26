//! What is validated: files, folders, names with `*`, and URLs, as Java's command line takes them; and what they say
//! about the version of FHIR.
//!
//! Own texts: what the command line says besides Java's words.

use crate::console::{Console, Thrown, FHIR, IO};
use crate::report::Style;
use fhir_validator::context::Context;
use fhir_validator::element::Format;
use fhir_validator::formats::{self, web::Web};
use fhir_validator::package::Package;
use fhir_validator::version;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Endings of files that Java leaves out when it looks for definitions in a folder.
const IGNORED: [&str; 10] = ["md", "css", "js", "png", "gif", "jpg", "html", "tgz", "pack", "zip"];
/// How much of a file Java looks at to find the version of FHIR.
// JAVA-BUG(version-in-the-first-bytes): a version that is named later in the file is not found, and it is validated as
// R5. Right would be to look into the whole file.
const HEAD: usize = 2048;

pub struct Content {
    pub bytes: Vec<u8>,
    pub format: Format,
}

pub fn is_url(name: &str) -> bool {
    name.starts_with("http:") || name.starts_with("https:")
}

/// A path without what makes no difference, as Java's `File` has it.
fn plain(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if c != '/' || !out.ends_with('/') {
            out.push(c);
        }
    }
    if out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

fn joined(folder: &str, name: &str) -> String {
    plain(&format!("{folder}/{name}"))
}

/// The names in a folder. Java takes them as the system gives them, and these are sorted, so that they are the same
/// everywhere.
fn list(folder: &str) -> Vec<(String, PathBuf)> {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> = all.map(|f| (f.file_name().to_string_lossy().into_owned(), f.path())).collect();
    all.sort();
    all
}

/// Whether a name fits a pattern in which `*` stands for anything.
fn fits(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or("");
    let Some(mut rest) = name.strip_prefix(first) else { return false };
    let Some(last) = parts.next_back() else { return rest.is_empty() };
    for p in parts {
        match rest.find(p) {
            Some(i) => rest = &rest[i + p.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}

/// The files that fit a name with `*` in its last part.
fn matching(name: &str) -> Result<Vec<String>, Thrown> {
    // Java's expression takes a folder only if something comes before the slash.
    let slash = |within: &str| within.rfind(['/', '\\']).filter(|i| *i > 0).map_or(0, |i| i + 1);
    let folder = &name[..slash(&name[..name.rfind('*').unwrap_or(0)])];
    let path = Path::new(folder);
    if folder.is_empty() || !path.exists() {
        return Err(Thrown::new(IO, format!("Directory {folder} does not exist")));
    }
    if !path.is_dir() {
        return Err(Thrown::new(IO, format!("Directory {folder} is not a directory")));
    }
    let pattern = &name[slash(name)..];
    Ok(list(folder).into_iter().filter(|(n, _)| fits(pattern, n)).map(|(n, _)| joined(folder, &n)).collect())
}

/// All that is meant, each once, and whether the results are written as for several files.
pub fn find(sources: &[String], console: &Console, style: Style) -> Result<(Vec<String>, bool), Thrown> {
    // Java ends here if there is no such file. Our own form has a result for every file, so it is an error to read it.
    let goes_on = style == Style::JsonLines;
    let mut all: Vec<String> = Vec::new();
    let mut add = |name: String| {
        if !all.contains(&name) {
            all.push(name);
        }
    };
    for name in sources {
        if is_url(name) {
            add(name.clone());
        } else if name.contains('*') {
            match matching(name) {
                Err(_) if goes_on => add(name.clone()),
                found => found?.into_iter().for_each(&mut add),
            }
        } else if goes_on && !Path::new(name).exists() {
            add(name.clone());
        } else if name.is_empty() || !Path::new(name).exists() {
            console.say(format!(
                "** Error: The file name you passed in, '{name}', doesn't exist on the local filesystem. Please verify that this is valid file location **"
            ));
            return Err(Thrown::new(IO, format!("File {name} does not exist")));
        } else if Path::new(name).is_file() {
            add(plain(name));
        } else {
            for (file, path) in list(name) {
                if path.is_file() && file != ".DS_Store" {
                    add(joined(name, &file));
                }
            }
        }
    }
    let several = sources.len() > 1 || all.len() > 1;
    Ok((all, several))
}

/// Reads content, and finds out its format.
pub struct Reader<'a> {
    /// For content whose format its name does not say. It is not always needed.
    pub context: &'a dyn Fn() -> Result<Arc<Context>, String>,
    pub web: &'a dyn Web,
    /// Whether URLs may be fetched.
    pub online: bool,
    pub console: Console,
}

/// Knows no types. Java looks for versions with such a one. It is made once, as that takes about as long as validating a
/// small file, and every file needs it.
pub fn empty_context() -> Result<Arc<Context>, String> {
    static EMPTY: LazyLock<Arc<Context>> = LazyLock::new(|| Arc::new(Context::new(Arc::new(Package::default()))));
    Ok(EMPTY.clone())
}

impl Reader<'_> {
    fn format(&self, bytes: &[u8], name: &str, by_name: bool) -> Result<Option<Format>, Thrown> {
        if bytes.is_empty() {
            self.console.say(format!("Loader: {name} is empty"));
            return Ok(None);
        }
        let ending = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_lowercase());
        let is_known = by_name && ["xml", "ttl", "map", "fml", "jwt", "jws", "ndjson", "json", "txt"].contains(&ending.as_str());
        let context = if is_known { empty_context()? } else { (self.context)()? };
        Ok(formats::detect(&context, bytes, name, by_name, self.web))
    }

    fn file(&self, path: &str) -> Result<Vec<u8>, Thrown> {
        std::fs::read(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::PermissionDenied => Thrown::new("java.io.FileNotFoundException", format!("{path} (Permission denied)")),
            std::io::ErrorKind::NotFound => Thrown::new(IO, format!("File {path} does not exist")),
            _ => Thrown::new(IO, format!("{path}: {e}")),
        })
    }

    /// A source that [`find`] has found.
    pub fn read(&self, name: &str) -> Result<Content, Thrown> {
        if is_url(name) {
            return self.fetch(name);
        }
        let absent = || Thrown::fhir(format!("Unable to find resource {name} to validate"));
        if Path::new(name).is_dir() {
            let mut all = self.read_folder(name)?;
            return match all.len() {
                1 => Ok(all.remove(0).1),
                _ => Err(absent()),
            };
        }
        let bytes = self.file(name)?;
        if [".tgz", ".pack", "igpack.zip"].iter().any(|e| name.ends_with(e)) {
            return Err(absent());
        }
        match self.format(&bytes, name, true)? {
            Some(Format::HealthLink) => Err(Thrown::fhir("Todo: Determining resource type is not yet done")),
            Some(format) => Ok(Content { bytes, format }),
            None => Err(Thrown::fhir(format!("Unable to find/resolve/read {name}"))),
        }
    }

    /// The content of a folder, by names that end with the format, as Java looks through folders of definitions.
    pub fn read_folder(&self, folder: &str) -> Result<Vec<(String, Content)>, Thrown> {
        let mut all = BTreeMap::new();
        // JAVA-BUG(git-in-the-path): Java leaves out every file with `.git` anywhere in its path, and says nothing. Right would be to leave
        // out only the folder `.git`.
        let is_ignored = |path: &Path| std::path::absolute(path).is_ok_and(|p| p.to_string_lossy().contains(".git"));
        for (name, path) in list(folder) {
            let ending = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.to_lowercase());
            if path.is_dir() || name.starts_with('.') || is_ignored(&path) || IGNORED.contains(&ending.as_str()) {
                continue;
            }
            let path = path.display().to_string();
            let bytes = self.file(&path)?;
            // Java says the whole path of a file that is empty.
            let whole = std::path::absolute(&path).map_or(path, |p| p.display().to_string());
            if let Some(format) = self.format(&bytes, &whole, true)? {
                all.insert(name, Content { bytes, format });
            }
        }
        Ok(all.into_iter().collect())
    }

    fn fetch(&self, url: &str) -> Result<Content, Thrown> {
        if !self.online {
            return Err(format!("{url} is on the web: use -online to fetch it").into());
        }
        let mut errors = Vec::new();
        for accept in ["application/json", "application/xml"] {
            let bytes = match self.web.get(url, accept) {
                Ok(r) => r.content,
                Err(e) => {
                    let (formats::web::Failure::Failed(text) | formats::web::Failure::UnknownHost(text) | formats::web::Failure::Unavailable(text)) = e;
                    errors.push(text);
                    continue;
                }
            };
            self.console.say(format!("   ..Detect format for {url}"));
            return match self.format(&bytes, url, false)? {
                Some(format) => Ok(Content { bytes, format }),
                None => Err(Thrown::fhir(format!("Unable to read content from {url}: cannot determine format"))),
            };
        }
        Err(Thrown::new(FHIR, format!("Unable to fetch content from {url} ([{}])", errors.join(", "))))
    }
}

// ---- versions of FHIR

/// The versions of FHIR that were found, each with where.
#[derive(Default)]
pub struct Versions {
    found: Vec<String>,
    report: Vec<String>,
}

impl Versions {
    pub fn see(&mut self, version: &str, place: &str) {
        let version = version::maj_min(version).unwrap_or(version.into());
        self.report.push(format!("  {place}: {version}"));
        if !self.found.contains(&version) {
            self.found.push(version);
        }
    }

    pub fn see_content(&mut self, content: &[u8], name: &str) {
        if let Some((version, what)) = version_in(content) {
            self.see(&version, &format!("{what} in {name}"));
        }
    }

    /// The one to use, which Java takes to be R5 if nothing was found.
    pub fn decide(&self, console: &Console) -> Result<String, Thrown> {
        self.report.iter().for_each(|l| console.say(l));
        match &self.found[..] {
            [] => {
                console.say("  No Version Info found: Using Default version R5");
                Ok("5.0.0".into())
            }
            [one] => {
                console.say(format!("-> use version {one}"));
                Ok(one.clone())
            }
            _ => Err(Thrown::new(
                crate::console::ARGUMENT,
                "-> Multiple versions found. Specify a particular version using the -version parameter",
            )),
        }
    }
}

/// The version that content names in its first 2,048 bytes, and how.
pub fn version_in(content: &[u8]) -> Option<(String, &'static str)> {
    // This cuts through a character or word, and what is left of it counts.
    let text = fhir_validator::utf8::decode(&content[..content.len().min(HEAD)]).into_owned();
    let text = text.trim_matches(|c: char| c <= ' ');
    if let Some(v) = stated_version(text) {
        return Some((v, "fhirVersion"));
    }
    // JAVA-BUG(version-by-any-link): right would be to look at `meta.profile` only.
    let named = ["3.0", "1.0", "4.0", "1.4"].into_iter().find(|v| text.contains(&format!("http://hl7.org/fhir/{v}")));
    named.map(|v| (v.into(), "Profile"))
}

/// What is between quotes after `fhirVersion`, with all the ways in which Java misses it.
fn stated_version(text: &str) -> Option<String> {
    let start = text.find("fhirVersion").filter(|i| *i > 1)?;
    let bytes = text.as_bytes();
    let find = |from: usize, c: u8| bytes[from.min(bytes.len())..].iter().position(|b| *b == c).map(|i| i + from);
    let is_version = |v: &str| {
        let parts = version::parse(v, false)?;
        (version::is_integer(&parts.major) && version::is_integer(&parts.minor)).then(|| format!("{}.{}", parts.major, parts.minor))
    };
    let between = |open: Option<usize>, quote: u8, skip: usize| {
        let open = open.filter(|i| *i > 0)?;
        let close = find(open + 1, quote).filter(|j| *j > 0)?;
        text.get(open + skip..close).and_then(is_version)
    };
    // The first quote ends the name of the property. If there is none, Java begins again at the start of the text.
    let after = |first: Option<usize>, quote: u8| find(first.map_or(0, |i| i + 1), quote);
    // JAVA-BUG(fhir-version-in-xml): in XML, this is the text after the value. Right would be the value.
    let open = after(find(start, b'"'), b'"');
    // With other quotes it takes the opening one for a part of the version, so nothing fits.
    between(open, b'"', 1).or_else(|| between(after(find(open?, b'\''), b'\''), b'\'', 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_files_by_pattern() {
        for (pattern, name) in [("*.json", "a.json"), ("p*n", "p1.json"), ("*", ""), ("a*b*c", "aXbXbc"), ("a", "a")] {
            assert!(fits(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [("*.json", "a.jsonx"), ("ab*ba", "aba"), ("a", "ab"), ("a*b", "bab ")] {
            assert!(!fits(pattern, name), "{pattern} {name}");
        }
    }

    #[test]
    fn finds_versions_as_java_does() {
        let found = |t: &str| version_in(t.as_bytes()).map(|(v, _)| v);
        assert_eq!(found(r#"{"a":1,"fhirVersion": "4.0.1"}"#).as_deref(), Some("4.0"));
        assert_eq!(found(r#"  <x> <fhirVersion value="3.0.2"/></x>"#).as_deref(), None);
        assert_eq!(found(r#"{"a":"http://hl7.org/fhir/3.0/x"}"#).as_deref(), Some("3.0"));
        assert_eq!(found("{}"), None);
        let far = format!("{{\"text\":\"{}\",\"fhirVersion\":\"4.0.1\"}}", "x".repeat(2048));
        assert_eq!(found(&far), None);
    }

    #[test]
    fn makes_paths_plain() {
        assert_eq!([plain("a//b/"), plain("/"), plain("./a"), joined("many/", "x")], ["a/b", "/", "./a", "many/x"]);
    }
}
