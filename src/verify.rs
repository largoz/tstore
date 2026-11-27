//! What the site serves against what was meant to be published: file by file, by SHA-256.

use anyhow::{Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;

/// Most files a package may hold, and the most one file may unpack to, so a strange zip cannot fill the memory.
const MAX_FILES: usize = 10_000;
const MAX_FILE: u64 = 512 * 1024 * 1024;

#[derive(Debug, Serialize, PartialEq)]
pub struct FileCheck {
    pub path: String,
    /// "same", "different", "only on the site", "only here"
    pub state: &'static str,
    pub site: Option<String>,
    pub here: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub files: Vec<FileCheck>,
    pub same: bool,
}

pub fn sha256(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// The files of a zip: path -> SHA-256.
pub fn zip_hashes(bytes: &[u8]) -> Result<BTreeMap<String, String>> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("not a zip")?;
    if z.len() > MAX_FILES {
        anyhow::bail!("the zip holds {} files, more than {MAX_FILES}", z.len());
    }
    let mut out = BTreeMap::new();
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().replace('\\', "/");
        let mut buf = Vec::new();
        (&mut f).take(MAX_FILE + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_FILE {
            anyhow::bail!("{name} unpacks to more than {MAX_FILE} bytes");
        }
        out.insert(name, sha256(&buf));
    }
    Ok(out)
}

pub fn compare(site: &BTreeMap<String, String>, here: &BTreeMap<String, String>) -> Report {
    let mut files = Vec::new();
    let names: std::collections::BTreeSet<&String> = site.keys().chain(here.keys()).collect();
    for n in names {
        let (a, b) = (site.get(n), here.get(n));
        let state = match (a, b) {
            (Some(x), Some(y)) if x == y => "same",
            (Some(_), Some(_)) => "different",
            (Some(_), None) => "only on the site",
            (None, Some(_)) => "only here",
            (None, None) => unreachable!(),
        };
        files.push(FileCheck { path: n.clone(), state, site: a.cloned(), here: b.cloned() });
    }
    let same = files.iter().all(|f| f.state == "same");
    Report { files, same }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn every_difference_is_named() {
        let site = zip_hashes(&zip_of(&[("a.dll", b"1"), ("icon.png", b"i"), ("old.txt", b"o")])).unwrap();
        let here = zip_hashes(&zip_of(&[("a.dll", b"2"), ("icon.png", b"i"), ("new.txt", b"n")])).unwrap();
        let r = compare(&site, &here);
        let states: Vec<_> = r.files.iter().map(|f| (f.path.as_str(), f.state)).collect();
        assert_eq!(states, [("a.dll", "different"), ("icon.png", "same"), ("new.txt", "only here"), ("old.txt", "only on the site")]);
        assert!(!r.same);
    }

    #[test]
    fn the_same_files_are_the_same() {
        let z = zip_of(&[("x", b"1"), ("dir/y", b"2")]);
        let r = compare(&zip_hashes(&z).unwrap(), &zip_hashes(&z).unwrap());
        assert!(r.same && r.files.len() == 2);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn not_a_zip_is_said_so() {
        assert!(zip_hashes(b"<html>404</html>").unwrap_err().to_string().contains("not a zip"));
    }
}
