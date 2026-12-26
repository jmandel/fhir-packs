//! Files of this machine for content that names them, on the command line.

use crate::validator::advisor::Files;
use std::fs::File;
use std::io::{Error, Read, Result};

/// The largest file that is read, in bytes.
const MOST: u64 = 256 << 20;

/// The files that the user can read. Only for the command line, where whoever starts the program also gets its answer.
/// Devices, pipes and the like are refused, as they can wait for ever or never end.
pub struct LocalFiles;

impl Files for LocalFiles {
    fn read(&self, path: &str) -> Result<Vec<u8>> {
        read(path, MOST)
    }
}

fn read(path: &str, most: u64) -> Result<Vec<u8>> {
    // Before it is opened: to open a pipe can already wait for ever.
    let about = std::fs::metadata(path)?;
    if !about.is_file() && !about.is_dir() {
        // Own text: Java reads these.
        return Err(Error::other("Not a regular file"));
    }
    let mut content = Vec::new();
    File::open(path)?.take(most + 1).read_to_end(&mut content)?;
    if content.len() as u64 > most {
        return Err(Error::other(format!("Larger than {} MB", most >> 20))); // Java has no limit.
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn reads_regular_files_up_to_a_size() {
        let file = std::env::temp_dir().join(format!("fhir-validator-files-{}", std::process::id()));
        std::fs::write(&file, vec![b'x'; 3 << 20]).unwrap();
        let path = file.to_str().unwrap();
        assert_eq!(LocalFiles.read(path).unwrap().len(), 3 << 20);
        assert_eq!(read(path, 3 << 20).unwrap().len(), 3 << 20);
        assert_eq!(read(path, 2 << 20).unwrap_err().to_string(), "Larger than 2 MB");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(LocalFiles.read(path).unwrap_err().kind(), ErrorKind::NotFound);
        #[cfg(unix)]
        assert_eq!(LocalFiles.read("/dev/zero").unwrap_err().to_string(), "Not a regular file");
    }
}
