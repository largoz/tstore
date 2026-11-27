//! A package's wiki from a folder of Markdown pages, NN-name.md.
//!
//! A page's title is its first line without "# "; the rest is its text. A page whose title is on the site already is updated
//! in place (same id, same address). Links between pages are written as file names ("(02-your-first-item.md)"); the site needs
//! full addresses with the page's id, which exists only once the page does: pass 1 creates or updates every page, pass 2
//! rewrites the links and updates the pages whose text changed. Pages on the site with no file here are listed, never deleted.

use anyhow::{bail, Result};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub file: String,
    pub title: String,
    #[serde(skip)]
    pub markdown: String,
}

pub fn load(dir: &Path) -> Result<Vec<Page>> {
    let name = Regex::new(r"^\d\d-.*\.md$").unwrap();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| anyhow::anyhow!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| name.is_match(n)))
        .collect();
    files.sort();
    let mut pages = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f)?.replace("\r\n", "\n");
        let (first, rest) = text.split_once('\n').unwrap_or((&text, ""));
        let Some(title) = first.strip_prefix("# ") else {
            bail!("{}: the first line must be '# NN Title'", f.display());
        };
        pages.push(Page {
            file: f.file_name().unwrap().to_string_lossy().to_string(),
            title: title.trim().to_string(),
            markdown: rest.trim_start_matches('\n').to_string(),
        });
    }
    Ok(pages)
}

/// "(02-x.md)" and "(02-x.md#part)" -> the page's address, for the files that have one.
pub fn link(markdown: &str, addresses: &BTreeMap<String, String>) -> String {
    let re = Regex::new(r"\((\d\d-[a-z0-9-]+\.md)(#[^)]*)?\)").unwrap();
    re.replace_all(markdown, |c: &regex::Captures| match addresses.get(&c[1]) {
        Some(a) => format!("({a}{})", c.get(2).map(|m| m.as_str()).unwrap_or("")),
        None => c[0].to_string(),
    })
    .to_string()
}

/// Links to files that are not among the pages: (page, file).
pub fn dangling(pages: &[Page]) -> Vec<(String, String)> {
    let re = Regex::new(r"\((\d\d-[a-z0-9-]+\.md)").unwrap();
    let have: std::collections::BTreeSet<_> = pages.iter().map(|p| p.file.as_str()).collect();
    let mut out = Vec::new();
    for p in pages {
        for c in re.captures_iter(&p.markdown) {
            if !have.contains(&c[1]) {
                out.push((p.file.clone(), c[1].to_string()));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_become_addresses_and_unknown_ones_stay() {
        let mut a = BTreeMap::new();
        a.insert("02-first.md".to_string(), "https://site/wiki/7-02-first/".to_string());
        let md = "See (02-first.md), (02-first.md#fields) and (09-gone.md); not a link: 02-first.md";
        assert_eq!(link(md, &a), "See (https://site/wiki/7-02-first/), (https://site/wiki/7-02-first/#fields) and (09-gone.md); not a link: 02-first.md");
    }

    #[test]
    fn pages_load_in_order_with_their_titles() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("10-b.md"), "# 10 B\r\n\r\ntext (02-a.md) (03-x.md)").unwrap();
        std::fs::write(d.path().join("02-a.md"), "# 02 A\n\nhello").unwrap();
        std::fs::write(d.path().join("README.md"), "# not a page").unwrap();
        let p = load(d.path()).unwrap();
        assert_eq!(p.iter().map(|x| (x.file.as_str(), x.title.as_str())).collect::<Vec<_>>(), [("02-a.md", "02 A"), ("10-b.md", "10 B")]);
        assert_eq!(p[0].markdown, "hello");
        assert_eq!(dangling(&p), [("10-b.md".to_string(), "03-x.md".to_string())]);
        std::fs::write(d.path().join("03-x.md"), "no title").unwrap();
        assert!(load(d.path()).unwrap_err().to_string().contains("first line"));
    }
}
