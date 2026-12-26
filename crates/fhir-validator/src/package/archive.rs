//! The files in a tar archive, with the leniency of Java's reader (`TarArchiveInputStream` of commons-compress): published
//! packages have folders whose size is left empty, and headers with an unusual version.
//!
//! Own texts: where Java's reader stops, its message only goes to the log.

use std::io::{copy, sink, Read};

const BLOCK: usize = 512;
/// Archives are filled up to a multiple of this many bytes, which Java reads too, so that it sees the end of the whole file.
const RECORD: u64 = 20 * BLOCK as u64;

/// What a package may be when it is unpacked, in bytes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sizes {
    pub package: u64,
    /// Each file of it, which is read into memory as a whole.
    pub file: u64,
}

impl Default for Sizes {
    /// `DEFAULT_MAX_LOAD_SIZE` for a package. The largest published one has 1.25 GB. Java has no limit for a file.
    fn default() -> Sizes {
        Sizes { package: 1536 << 20, file: u64::MAX }
    }
}

/// What a refusal says if somebody has set a lower limit than Java has.
pub(crate) const TOO_LARGE: &str = "too large here";

/// What comes out of the compressed file. It ends with an error, whatever the headers say, when that is far more than the
/// files may have: headers and filling are counted here, too.
struct Unpacked<R> {
    source: R,
    count: u64,
    most: Sizes,
}

impl<R: Read> Read for Unpacked<R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let read = self.source.read(into)?;
        self.count += read as u64;
        let limit = self.most.package;
        if self.count <= limit + limit / 6 { Ok(read) } else { Err(std::io::Error::other(too_large(limit))) }
    }
}

fn too_large(limit: u64) -> String {
    match limit < Sizes::default().package {
        true => format!("It is {TOO_LARGE}: more than {} MB when it is unpacked", limit >> 20),
        false => format!("Refusing to load the package - the decompressed size exceeds the limit of {limit} bytes"),
    }
}

pub(crate) struct Archive<R> {
    source: Unpacked<R>,
    /// The sizes of all entries so far, whether they are read or not. Java has its limit for them.
    size: u64,
    for_all: Extra,
    /// What is left of the content of the current entry, and of the block that it ends in.
    content: u64,
    padding: u64,
}

/// A file or folder in an archive.
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) is_folder: bool,
}

/// What the entries before a file say about it.
#[derive(Default)]
struct Extra {
    name: Option<String>,
    size: Option<u64>,
}

impl<R: Read> Archive<R> {
    pub(crate) fn new(source: R) -> Archive<R> {
        Archive::with_limit(source, Sizes::default())
    }

    pub(crate) fn with_limit(source: R, most: Sizes) -> Archive<R> {
        Archive { source: Unpacked { source, count: 0, most }, size: 0, for_all: Extra::default(), content: 0, padding: 0 }
    }

    /// The next file or folder. A link is an empty file, as in Java, and leads nowhere.
    pub(crate) fn next_entry(&mut self) -> Result<Option<Entry>, String> {
        let mut own = Extra::default();
        loop {
            self.skip()?;
            let Some(header) = self.header()? else { return Ok(None) };
            let kind = header[156];
            // Java refuses a header if one of its numbers is faulty.
            for field in [100..108, 108..116, 116..124, 136..148] {
                number(&header[field])?;
            }
            let size = own.size.or(self.for_all.size).filter(|_| !b"xXgLK".contains(&kind));
            self.content = size.map_or_else(|| number(&header[124..136]), Ok)?;
            self.count()?;
            self.padding = self.content.next_multiple_of(BLOCK as u64) - self.content;
            match kind {
                b'L' => own.name = Some(characters(until_nul(&self.read()?))),
                b'K' => {}
                b'x' | b'X' => own.take(&self.read()?)?,
                b'g' => {
                    let lines = self.read()?;
                    self.for_all.take(&lines)?;
                }
                b'S' => return Err("sparse files in a tar archive are not supported".to_string()),
                _ => {
                    let Extra { name, .. } = std::mem::take(&mut own);
                    let name = as_java(name.or_else(|| self.for_all.name.clone()).unwrap_or_else(|| name_in(&header)));
                    return Ok(Some(Entry { is_folder: kind == b'5' || name.ends_with('/'), name }));
                }
            }
        }
    }

    /// Refuses an entry before any of it is read if the package is too large with it.
    fn count(&mut self) -> Result<(), String> {
        self.size = self.size.saturating_add(self.content);
        let Sizes { package, file } = self.source.most;
        if self.size > package {
            return Err(too_large(package));
        }
        if self.content > file { Err(format!("It is {TOO_LARGE}: one of its files has more than {} MB", file >> 20)) } else { Ok(()) }
    }

    /// The content of the entry that `next_entry` gave.
    pub(crate) fn read(&mut self) -> Result<Vec<u8>, String> {
        let mut data = Vec::with_capacity(self.content.min(1 << 20) as usize);
        let read = self.source.by_ref().take(self.content).read_to_end(&mut data).map_err(|e| e.to_string())?;
        self.content -= read as u64;
        if self.content > 0 { Err(TRUNCATED.to_string()) } else { Ok(data) }
    }

    fn skip(&mut self) -> Result<(), String> {
        let left = self.content + self.padding;
        let skipped = copy(&mut self.source.by_ref().take(left), &mut sink()).map_err(|e| e.to_string())?;
        (self.content, self.padding) = (0, 0);
        if skipped < left { Err(TRUNCATED.to_string()) } else { Ok(()) }
    }

    /// The next header, unless the archive ends here, with an empty block or without one.
    fn header(&mut self) -> Result<Option<[u8; BLOCK]>, String> {
        let mut header = Vec::with_capacity(BLOCK);
        self.source.by_ref().take(BLOCK as u64).read_to_end(&mut header).map_err(|e| e.to_string())?;
        let header = header.try_into().ok().filter(|h| *h != [0; BLOCK]);
        if header.is_none() {
            let second = self.source.count + BLOCK as u64;
            // One more shows whether the compressed file ends as it should.
            let left = second.next_multiple_of(RECORD) - self.source.count + 1;
            copy(&mut self.source.by_ref().take(left), &mut sink()).map_err(|e| e.to_string())?;
        }
        Ok(header)
    }
}

const TRUNCATED: &str = "the tar archive ends within a file";

impl Extra {
    /// Reads lines like `17 path=package/`, where the number is the length of the line.
    fn take(&mut self, mut data: &[u8]) -> Result<(), String> {
        const FAULTY: &str = "an extended header in the tar archive cannot be read";
        while !data.is_empty() {
            let digits = data.iter().position(|b| *b == b' ').ok_or(FAULTY)?;
            let length = std::str::from_utf8(&data[..digits]).ok().and_then(|n| n.parse().ok()).ok_or(FAULTY)?;
            let line = data.get(digits + 1..length).and_then(|l| l.strip_suffix(b"\n")).ok_or(FAULTY)?;
            let equals = line.iter().position(|b| *b == b'=').ok_or(FAULTY)?;
            let value = crate::utf8::decode(&line[equals + 1..]);
            match &line[..equals] {
                b"path" => self.name = Some(value.into_owned()),
                b"size" => self.size = Some(value.parse().map_err(|_| FAULTY)?),
                _ => {}
            }
            data = &data[length..];
        }
        Ok(())
    }
}

/// A number in octal digits, or in binary if it is marked so.
fn number(field: &[u8]) -> Result<u64, String> {
    let faulty = || format!("a header in the tar archive has the number {:?}", String::from_utf8_lossy(until_nul(field)));
    match field[0] {
        0 => Ok(0),
        0x80 => field[1..].iter().try_fold(0u64, |n, b| n.checked_mul(256)?.checked_add(u64::from(*b))).ok_or_else(faulty),
        _ => {
            let digits = field.trim_ascii_start();
            let digits = &digits[..digits.iter().rposition(|b| !b"\0 ".contains(b)).map_or(0, |last| last + 1)];
            let add = |n: u64, b: &u8| b"01234567".contains(b).then(|| n * 8 + u64::from(b - b'0'));
            digits.iter().try_fold(0, add).ok_or_else(faulty)
        }
    }
}

fn until_nul(field: &[u8]) -> &[u8] {
    field.split(|b| *b == 0).next().unwrap_or_default()
}

/// Java reads names as ISO 8859-1 at first.
fn characters(name: &[u8]) -> String {
    name.iter().map(|b| char::from(*b)).collect()
}

fn name_in(header: &[u8; BLOCK]) -> String {
    let name = characters(until_nul(&header[..100]));
    let prefix = characters(until_nul(&header[345..500]));
    // GNU's format has other fields there.
    if prefix.is_empty() || header[257..263] == *b"ustar " { name } else { format!("{prefix}/{name}") }
}

/// `getEntryName`: the characters are bytes of UTF-8, if they can be. What is none of ISO 8859-1 becomes a question mark.
fn as_java(name: String) -> String {
    let bytes = name.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
    String::from_utf8(bytes).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(kind: u8, name: &[u8], size: &[u8], content: &[u8]) -> Vec<u8> {
        let mut block = vec![0; BLOCK + content.len().next_multiple_of(BLOCK)];
        block[..name.len()].copy_from_slice(name);
        block[124..124 + size.len()].copy_from_slice(size);
        block[156] = kind;
        block[257..263].copy_from_slice(b"ustar\0");
        block[BLOCK..BLOCK + content.len()].copy_from_slice(content);
        block
    }

    fn all(package: u64) -> Sizes {
        Sizes { package, ..Sizes::default() }
    }

    fn read(data: &[u8], limit: u64) -> Result<Vec<(String, String)>, String> {
        let mut archive = Archive::with_limit(data, all(limit));
        let mut files = Vec::new();
        while let Some(entry) = archive.next_entry()? {
            let content = String::from_utf8_lossy(&archive.read()?).into_owned();
            files.push((entry.name, if entry.is_folder { "a folder".to_string() } else { content }));
        }
        Ok(files)
    }

    fn files(entries: &[Vec<u8>]) -> Result<Vec<(String, String)>, String> {
        read(&entries.concat(), Sizes::default().package)
    }

    fn file(name: &str, content: &str) -> (String, String) {
        (name.to_string(), content.to_string())
    }

    #[test]
    fn an_empty_size_is_zero() {
        let read = files(&[entry(b'5', b"package/", b"", b""), entry(b'0', b"package/a", b"00000000001\0", b"x")]);
        assert_eq!(read, Ok(vec![file("package/", "a folder"), file("package/a", "x")]));
    }

    #[test]
    fn names_come_from_the_entries_before() {
        let read = files(&[
            entry(b'x', b"p", b"00000000020\0", b"16 path=l\xc3\xa4nger\n"),
            entry(b'0', b"short", b"0", b""),
            entry(b'L', b"././@LongLink", b"5", b"long\0"),
            entry(b'0', b"short", b" 1 \0", b"y"),
            entry(b'2', b"link", b"", b""),
        ]);
        assert_eq!(read, Ok(vec![file("länger", ""), file("long", "y"), file("link", "")]));
    }

    #[test]
    fn names_are_in_utf8_or_iso_8859_1() {
        let read = files(&[entry(b'0', b"p-\xe4", b"", b""), entry(0, b"p-\xc3\xa4", b"", b"")]);
        assert_eq!(read, Ok(vec![file("p-ä", ""), file("p-ä", "")]));
    }

    #[test]
    fn faulty_extended_headers() {
        for line in ["16 path=longer", "99 path=x\n", "0 path=x\n", "x path=x\n", "7", "9 path x\n", "10 size=-1\n", "28 size=99999999999999999999\n"] {
            let size = format!("{:o}", line.len());
            assert!(files(&[entry(b'x', b"p", size.as_bytes(), line.as_bytes()), entry(b'0', b"a", b"", b"")]).is_err(), "{line}");
        }
    }

    #[test]
    fn faulty_sizes() {
        let binary = |first: u8, rest: u8| [&[first][..], &[rest; 11]].concat();
        for size in [b"x".to_vec(), b"-1".to_vec(), b"777777777777".to_vec(), binary(0x80, 0xff), binary(0xff, 0xff), binary(0x81, 0)] {
            assert!(files(&[entry(b'0', b"a", &size, b"")]).is_err(), "{size:?}");
            assert!(files(&[entry(b'L', b"a", &size, b"")]).is_err(), "{size:?}");
        }
        assert_eq!(files(&[entry(b'0', b"a", b"\x80\0\0\0\0\0\0\0\0\0\0\x01", b"z")]), Ok(vec![file("a", "z")]));
    }

    #[test]
    fn a_name_for_all_and_faulty_numbers() {
        let mut faulty = entry(b'0', b"a", b"", b"");
        let first = entry(b'g', b"g", b"11", b"9 path=b\n");
        assert_eq!(files(&[first, faulty.clone(), faulty.clone()]), Ok(vec![file("b", ""), file("b", "")]));
        faulty[136] = b'9';
        assert!(files(&[faulty]).is_err());
    }

    /// Java notices a compressed file that is cut off only if it reads that far.
    #[test]
    fn the_end_of_the_compressed_file() {
        let read = |blocks: usize, cut: usize| {
            let content = [entry(b'0', b"a", b"", b""), vec![0; blocks * BLOCK]].concat();
            let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            std::io::Write::write_all(&mut packed, &content).unwrap();
            let packed = packed.finish().unwrap();
            let mut archive = Archive::new(flate2::read::GzDecoder::new(&packed[..packed.len() - cut]));
            while archive.next_entry()?.is_some() {}
            Ok::<(), String>(())
        };
        assert!(read(2, 0).is_ok() && read(19, 0).is_ok() && read(0, 0).is_ok());
        assert!(read(2, 6).is_err() && read(18, 6).is_err());
        assert!(read(19, 6).is_err() && read(40, 6).is_ok());
    }

    #[test]
    fn archives_that_end_too_soon() {
        assert_eq!(files(&[entry(b'0', b"a", b"2", b"")]), Err(TRUNCATED.to_string()));
        let whole = entry(b'0', b"a", b"3", b"abc");
        assert_eq!(read(&whole[..BLOCK + 3], Sizes::default().package), Err(TRUNCATED.to_string()));
        assert_eq!(read(&[&whole[..], &[b'x'; 100]].concat(), Sizes::default().package), Ok(vec![file("a", "abc")]));
    }

    /// The source gives an error when more is read of it than the limit allows.
    #[test]
    fn the_limit_holds_while_reading() {
        struct Bomb(u64);
        impl Read for Bomb {
            fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
                into.fill(0);
                self.0 = self.0.checked_sub(into.len() as u64).ok_or_else(|| std::io::Error::other("too much was read"))?;
                Ok(into.len())
            }
        }
        let first = [entry(b'0', b"a", b"1000", &[b'c'; BLOCK]), entry(b'0', b"b", b"77777777", b"")].concat();
        let mut archive = Archive::with_limit(first.chain(Bomb(8192)), all(4096));
        assert_eq!(archive.next_entry().unwrap().unwrap().name, "a");
        assert_eq!(archive.next_entry().err().unwrap(), too_large(4096));
        let empty = entry(b'0', b"a", b"", b"");
        assert_eq!(read(&empty.repeat(9), 4096).unwrap().len(), 9);
        assert!(read(&empty.repeat(10), 4096).is_err());
        assert!(read(&entry(b'0', b"a", b"3", b"abc").repeat(3), 8).is_err());
    }

    /// One of the files is too large. It is refused before it is read.
    #[test]
    fn a_large_file() {
        let whole = [entry(b'0', b"a", b"3", b"abc"), entry(b'0', b"b", b"4", b"abcd")].concat();
        let mut archive = Archive::with_limit(&whole[..], Sizes { file: 3, ..Sizes::default() });
        assert_eq!(archive.next_entry().unwrap().unwrap().name, "a");
        assert_eq!(archive.next_entry().err().unwrap(), "It is too large here: one of its files has more than 0 MB");
        assert_eq!(too_large(Sizes::default().package), "Refusing to load the package - the decompressed size exceeds the limit of 1610612736 bytes");
    }

    /// 64 MB of empty files in a small one: no more is not taken from the compressed file than the limit needs.
    #[test]
    fn a_small_file_that_would_be_large() {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let many = entry(b'0', b"a", b"", b"").repeat(1 << 11);
        for _ in 0..64 {
            std::io::Write::write_all(&mut packed, &many).unwrap();
        }
        let packed = packed.finish().unwrap();
        let mut left = packed.as_slice();
        let mut archive = Archive::with_limit(flate2::read::GzDecoder::new(&mut left), all(6 << 20));
        let error = loop {
            match archive.next_entry() {
                Ok(entry) => assert!(entry.is_some()),
                Err(e) => break e,
            }
        };
        assert_eq!(error, too_large(6 << 20));
        assert!(left.len() > packed.len() * 3 / 4, "{} of {}", left.len(), packed.len());
    }

    /// Whatever an archive has, it is read or refused. `ARCHIVE_ROUNDS` gives a longer run.
    #[test]
    fn damaged_headers() {
        let whole = [
            entry(b'5', b"package/", b"", b""),
            entry(b'x', b"p", b"00000000020\0", b"16 path=l\xc3\xa4nger\n"),
            entry(b'0', b"short", b"00000000003\0", b"abc"),
            entry(b'L', b"././@LongLink", b"5", b"long\0"),
            entry(b'0', b"short", b"\x80\0\0\0\0\0\0\0\0\0\0\x01", b"y"),
        ];
        let whole = whole.concat();
        let rounds = std::env::var("ARCHIVE_ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(20_000);
        let mut state = 1u64;
        let mut below = |n: usize| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 33) as usize % n
        };
        let places = [0..100, 124..136, 156..157, 257..265, 345..500, 512..600];
        let bytes = [0, b' ', b'0', b'7', b'9', b'-', b'=', b'\n', b'/', b'.', 0x80, 0xff];
        let mut refused = 0;
        for _ in 0..rounds {
            let mut damaged = whole.clone();
            for _ in 0..=below(4) {
                let place = places[below(places.len())].clone();
                let at = below(whole.len() / BLOCK) * BLOCK + place.start + below(place.len());
                if let Some(byte) = damaged.get_mut(at) {
                    *byte = if below(2) == 0 { bytes[below(bytes.len())] } else { below(256) as u8 };
                }
            }
            if below(4) == 0 {
                damaged.truncate(below(whole.len()));
            }
            match read(&damaged, 1 << 20) {
                Ok(files) => assert!(files.len() <= whole.len() / BLOCK),
                Err(_) => refused += 1,
            }
        }
        assert!((rounds / 20..rounds).contains(&refused), "{refused} of {rounds}");
    }
}
