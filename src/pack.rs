//! A mod folder into a Thunderstore package: what goes in, checked before anything is written.
//!
//! In the zip, at its root: manifest.json, icon.png (256x256), README.md (README_STORE.md wins when there is one: a folder's
//! README.md is often for developers), CHANGELOG.md when there is one, the mod's DLL, everything under package/ as it is, and
//! the extra files tstore.toml names.

use crate::config::ProjectConfig;
use anyhow::{bail, Context, Result};
use regex::Regex;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const ICON_SIZE: u32 = 256;
pub const MAX_DESCRIPTION: usize = 250;

#[derive(Debug)]
pub struct Plan {
    pub name: String,
    pub version: String,
    /// Path in the zip -> its bytes.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Where each file came from, for the report.
    pub sources: BTreeMap<String, String>,
    pub notes: Vec<String>,
}

impl Plan {
    pub fn file_name(&self, author: &str) -> String {
        format!("{author}-{}-{}.zip", self.name, self.version)
    }
}

pub fn plan(folder: &Path, project: &ProjectConfig) -> Result<Plan> {
    let mut notes = Vec::new();
    let mut files = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut put = |zip_path: &str, bytes: Vec<u8>, from: String| -> Result<()> {
        if files.insert(zip_path.to_string(), bytes).is_some() {
            bail!("two files would go to '{zip_path}' in the package");
        }
        sources.insert(zip_path.to_string(), from);
        Ok(())
    };

    let manifest_path = folder.join("manifest.json");
    let raw = std::fs::read(&manifest_path).with_context(|| format!("no manifest.json in {}", folder.display()))?;
    let manifest: Value = serde_json::from_slice(strip_bom(&raw)).context("manifest.json is not valid JSON")?;
    let problems = check_manifest(&manifest);
    if !problems.is_empty() {
        bail!("manifest.json: {}", problems.join("; "));
    }
    let name = manifest["name"].as_str().unwrap_or_default().to_string();
    let version = manifest["version_number"].as_str().unwrap_or_default().to_string();

    if project.check_code_version.unwrap_or(true) {
        let found = code_versions(folder)?;
        let distinct: std::collections::BTreeSet<_> = found.iter().map(|(v, _)| v.clone()).collect();
        if distinct.len() > 1 {
            let list: Vec<_> = found.iter().map(|(v, f)| format!("{v} in {f}")).collect();
            bail!("the code names more than one version ({}); fix it, or set check_code_version = false in tstore.toml", list.join(", "));
        }
        if let Some((v, f)) = found.first() {
            if *v != version {
                bail!("manifest.json says {version}, the code says {v} ({f}): one of them is out of date");
            }
            notes.push(format!("version {version}: manifest.json and {f} agree"));
        }
    }
    put("manifest.json", raw.clone(), "manifest.json".into())?;

    let icon_path = folder.join("icon.png");
    let icon = std::fs::read(&icon_path).with_context(|| format!("no icon.png in {}", folder.display()))?;
    let (icon, note) = icon_256(&icon)?;
    if let Some(n) = note {
        notes.push(n);
    }
    put("icon.png", icon, "icon.png".into())?;

    let readme = ["README_STORE.md", "README.md"].iter().map(|n| folder.join(n)).find(|p| p.exists());
    let Some(readme) = readme else { bail!("no README.md (or README_STORE.md) in {}", folder.display()) };
    put("README.md", std::fs::read(&readme)?, file_name(&readme))?;

    let changelog = folder.join("CHANGELOG.md");
    if changelog.exists() {
        put("CHANGELOG.md", std::fs::read(&changelog)?, "CHANGELOG.md".into())?;
    } else {
        notes.push("no CHANGELOG.md: the package will have no changelog tab".into());
    }

    if let Some(dll) = find_dll(folder, project)? {
        let shown = dll.strip_prefix(folder).unwrap_or(&dll).display().to_string();
        put(&file_name(&dll), std::fs::read(&dll)?, shown)?;
    } else {
        notes.push("no DLL: the package holds no code".into());
    }

    let extra = folder.join("package");
    if extra.is_dir() {
        for f in walk(&extra)? {
            let rel = f.strip_prefix(&extra).unwrap().to_string_lossy().replace('\\', "/");
            put(&rel, std::fs::read(&f)?, format!("package/{rel}"))?;
        }
    }
    for f in &project.files {
        let p = folder.join(f);
        let bytes = std::fs::read(&p).with_context(|| format!("tstore.toml names {f}, which is not there"))?;
        put(&file_name(&p), bytes, f.clone())?;
    }
    Ok(Plan { name, version, files, sources, notes })
}

pub fn write_zip(plan: &Plan, out: &Path) -> Result<()> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::File::create(out).with_context(|| format!("creating {}", out.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (path, bytes) in &plan.files {
        zip.start_file(path.as_str(), options)?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

/// What a manifest gets wrong, each named; empty when it is fine.
pub fn check_manifest(m: &Value) -> Vec<String> {
    let mut e = Vec::new();
    let ident = Regex::new(r"^[A-Za-z0-9_]+$").unwrap();
    let semver = Regex::new(r"^\d+\.\d+\.\d+$").unwrap();
    let dep = Regex::new(r"^[A-Za-z0-9_]+-[A-Za-z0-9_]+-\d+\.\d+\.\d+$").unwrap();
    match m["name"].as_str() {
        Some(n) if ident.is_match(n) => {}
        Some(n) => e.push(format!("name '{n}' may hold only letters, digits and '_'")),
        None => e.push("no name".into()),
    }
    match m["version_number"].as_str() {
        Some(v) if semver.is_match(v) => {}
        Some(v) => e.push(format!("version_number '{v}' is not x.y.z")),
        None => e.push("no version_number".into()),
    }
    match m["description"].as_str() {
        Some(d) if d.chars().count() <= MAX_DESCRIPTION => {}
        Some(d) => e.push(format!("description has {} characters, at most {MAX_DESCRIPTION}", d.chars().count())),
        None => e.push("no description".into()),
    }
    if !m["website_url"].is_string() {
        e.push("no website_url (it may be empty, \"\")".into());
    }
    match m["dependencies"].as_array() {
        Some(list) => {
            for d in list {
                match d.as_str() {
                    Some(s) if dep.is_match(s) => {}
                    _ => e.push(format!("dependency {d} is not Author-Name-x.y.z")),
                }
            }
        }
        None => e.push("no dependencies (an empty list is fine)".into()),
    }
    e
}

/// The versions the code names: a `VERSION = "x.y.z"` constant (`PLUGIN_VERSION` too) or a literal in MelonInfo or
/// BepInPlugin, each with its file. Folders
/// that are packages of their own (they have a manifest.json), build output and tests are left out.
pub fn code_versions(folder: &Path) -> Result<Vec<(String, String)>> {
    let patterns = [
        // VERSION, PLUGIN_VERSION (BepInEx's template) and the like
        Regex::new(r#"\b(?:[A-Z][A-Z0-9_]*_)?VERSION\s*=\s*"(\d+\.\d+\.\d+)""#).unwrap(),
        // one level of parentheses inside, for typeof(...)
        Regex::new(r#"(?:MelonInfo|BepInPlugin)\((?:[^()]|\([^()]*\))*?"(\d+\.\d+\.\d+)""#).unwrap(),
    ];
    let mut found = Vec::new();
    for f in walk_code(folder, folder)? {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for p in &patterns {
            for c in p.captures_iter(&text) {
                let rel = f.strip_prefix(folder).unwrap_or(&f).display().to_string();
                found.push((c[1].to_string(), rel));
            }
        }
    }
    Ok(found)
}

fn walk_code(root: &Path, dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let n = file_name(&p).to_lowercase();
        if p.is_dir() {
            if matches!(n.as_str(), "bin" | "obj" | "build" | "tests" | "test" | ".git") || n.starts_with('.') {
                continue;
            }
            if p != root && p.join("manifest.json").exists() {
                continue; // a package of its own
            }
            out.extend(walk_code(root, &p)?);
        } else if n.ends_with(".cs") {
            out.push(p);
        }
    }
    Ok(out)
}

fn walk(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            out.extend(walk(&p)?);
        } else {
            out.push(p);
        }
    }
    Ok(out)
}

/// tstore.toml's `dll`; else the newest bin/Release/**/<AssemblyName>.dll of the folder's .csproj; else the one DLL beside
/// manifest.json; else none.
pub fn find_dll(folder: &Path, project: &ProjectConfig) -> Result<Option<PathBuf>> {
    if let Some(d) = &project.dll {
        let p = folder.join(d);
        if !p.exists() {
            bail!("tstore.toml names the DLL {d}, which is not there");
        }
        return Ok(Some(p));
    }
    let mut csprojs: Vec<_> = std::fs::read_dir(folder)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "csproj"))
        .collect();
    csprojs.sort();
    if let Some(csproj) = csprojs.first() {
        let text = std::fs::read_to_string(csproj)?;
        let assembly = Regex::new(r"<AssemblyName>\s*([^<]+?)\s*</AssemblyName>")
            .unwrap()
            .captures(&text)
            .map(|c| c[1].to_string())
            .unwrap_or_else(|| csproj.file_stem().unwrap().to_string_lossy().to_string());
        let release = folder.join("bin").join("Release");
        let mut built: Vec<PathBuf> = if release.is_dir() { walk(&release)? } else { Vec::new() };
        built.retain(|p| {
            file_name(p) == format!("{assembly}.dll") && !p.components().any(|c| c.as_os_str().eq_ignore_ascii_case("ref"))
        });
        let newest = built.into_iter().max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
        return match newest {
            Some(p) => Ok(Some(p)),
            None => bail!("{} builds {assembly}.dll, but bin/Release has none: build it first", file_name(csproj)),
        };
    }
    let beside: Vec<_> = std::fs::read_dir(folder)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "dll"))
        .collect();
    match beside.len() {
        0 => Ok(None),
        1 => Ok(beside.into_iter().next()),
        n => bail!("{n} DLLs beside manifest.json: name the one to pack with dll = \"...\" in tstore.toml"),
    }
}

/// The icon as the site wants it: a 256x256 PNG; a bigger square one is scaled down (the note says so).
pub fn icon_256(png: &[u8]) -> Result<(Vec<u8>, Option<String>)> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).context("icon.png is not a PNG")?;
    let (w, h) = (img.width(), img.height());
    if (w, h) == (ICON_SIZE, ICON_SIZE) {
        return Ok((png.to_vec(), None));
    }
    if w != h {
        bail!("icon.png must be square, it is {w}x{h}");
    }
    let small = img.resize_exact(ICON_SIZE, ICON_SIZE, image::imageops::FilterType::Lanczos3);
    let mut out = std::io::Cursor::new(Vec::new());
    small.write_to(&mut out, image::ImageFormat::Png)?;
    Ok((out.into_inner(), Some(format!("icon.png {w}x{h} -> {ICON_SIZE}x{ICON_SIZE} in the package"))))
}

fn strip_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn manifest(version: &str) -> String {
        json!({"name": "Black_Market", "version_number": version, "website_url": "", "description": "A goblin.",
               "dependencies": ["LavaGang-MelonLoader-0.7.2"]}).to_string()
    }

    fn folder() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("manifest.json"), manifest("0.1.2")).unwrap();
        fs::write(d.path().join("icon.png"), png(1024, 1024)).unwrap();
        fs::write(d.path().join("README.md"), "dev readme").unwrap();
        d
    }

    #[test]
    fn a_mod_folder_packs_with_everything_in_its_place() {
        let d = folder();
        let p = d.path();
        fs::write(p.join("README_STORE.md"), "store page").unwrap();
        fs::write(p.join("CHANGELOG.md"), "## 0.1.2").unwrap();
        fs::write(p.join("Mod.csproj"), "<Project><PropertyGroup><AssemblyName>POGBlackMarket</AssemblyName></PropertyGroup></Project>").unwrap();
        fs::create_dir_all(p.join("bin/Release/net6.0/ref")).unwrap();
        fs::write(p.join("bin/Release/net6.0/ref/POGBlackMarket.dll"), "reference only").unwrap();
        fs::write(p.join("bin/Release/net6.0/POGBlackMarket.dll"), "code").unwrap();
        fs::create_dir_all(p.join("package/models")).unwrap();
        fs::write(p.join("package/coat.glb"), "glb").unwrap();
        fs::write(p.join("package/models/hat.glb"), "hat").unwrap();
        let plan = plan(p, &ProjectConfig::default()).unwrap();
        assert_eq!(plan.files.keys().cloned().collect::<Vec<_>>(),
                   ["CHANGELOG.md", "POGBlackMarket.dll", "README.md", "coat.glb", "icon.png", "manifest.json", "models/hat.glb"]);
        assert_eq!(plan.files["README.md"], b"store page");
        assert_eq!(plan.files["POGBlackMarket.dll"], b"code");
        let icon = image::load_from_memory(&plan.files["icon.png"]).unwrap();
        assert_eq!((icon.width(), icon.height()), (256, 256));
        assert_eq!(plan.file_name("Largo"), "Largo-Black_Market-0.1.2.zip");

        let out = p.join("build/x.zip");
        write_zip(&plan, &out).unwrap();
        let mut z = zip::ZipArchive::new(fs::File::open(&out).unwrap()).unwrap();
        assert_eq!(z.len(), 7);
        let mut s = String::new();
        std::io::Read::read_to_string(&mut z.by_name("models/hat.glb").unwrap(), &mut s).unwrap();
        assert_eq!(s, "hat");
    }

    #[test]
    fn the_code_and_the_manifest_must_name_the_same_version() {
        let d = folder();
        let p = d.path();
        fs::create_dir_all(p.join("src")).unwrap();
        fs::write(p.join("src/Ver.cs"), "internal const string VERSION = \"0.1.3\";").unwrap();
        let e = plan(p, &ProjectConfig::default()).unwrap_err().to_string();
        assert!(e.contains("0.1.2") && e.contains("0.1.3"), "{e}");
        let off = ProjectConfig { check_code_version: Some(false), ..Default::default() };
        assert!(plan(p, &off).is_ok());
        fs::write(p.join("src/Ver.cs"), "internal const string VERSION = \"0.1.2\";").unwrap();
        assert!(plan(p, &ProjectConfig::default()).is_ok());
    }

    #[test]
    fn a_nested_package_and_the_tests_do_not_count_as_the_code() {
        let d = folder();
        let p = d.path();
        fs::create_dir_all(p.join("Shops")).unwrap();
        fs::write(p.join("Shops/manifest.json"), manifest("0.2.0")).unwrap();
        fs::write(p.join("Shops/ShopsMod.cs"), "const string VERSION = \"0.2.0\";").unwrap();
        fs::create_dir_all(p.join("tests/Probe")).unwrap();
        fs::write(p.join("tests/Probe/Probe.cs"), "[assembly: MelonInfo(typeof(P), \"Probe\", \"9.9.9\", \"t\")]").unwrap();
        fs::write(p.join("Lib.cs"), "[assembly: MelonInfo(typeof(L), \"Lib\", \"0.1.2\", \"largo\")]").unwrap();
        assert_eq!(code_versions(p).unwrap(), vec![("0.1.2".to_string(), "Lib.cs".to_string())]);
        assert!(plan(p, &ProjectConfig::default()).is_ok());
    }

    #[test]
    fn bepinex_plugins_are_read_too() {
        let d = folder();
        fs::write(d.path().join("P.cs"), "[BepInPlugin(\"com.x.y\", \"Y\", \"0.1.2\")]").unwrap();
        fs::write(d.path().join("Info.cs"), "public const string PLUGIN_VERSION = \"0.1.2\";").unwrap();
        assert_eq!(code_versions(d.path()).unwrap().len(), 2);
        assert!(plan(d.path(), &ProjectConfig::default()).is_ok());
        fs::write(d.path().join("Info.cs"), "public const string PLUGIN_VERSION = \"0.2.0\";").unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).is_err());
    }

    #[test]
    fn two_versions_in_the_code_are_refused() {
        let d = folder();
        fs::write(d.path().join("A.cs"), "VERSION = \"0.1.2\";").unwrap();
        fs::write(d.path().join("B.cs"), "VERSION = \"0.1.1\";").unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).unwrap_err().to_string().contains("more than one version"));
    }

    #[test]
    fn each_mistake_in_a_manifest_is_named() {
        let bad = json!({"name": "Black Market", "version_number": "0.1", "description": "x".repeat(251), "dependencies": ["POGLib"]});
        let e = check_manifest(&bad).join(" | ");
        for want in ["name 'Black Market'", "'0.1' is not x.y.z", "251 characters", "website_url", "\"POGLib\" is not Author-Name-x.y.z"] {
            assert!(e.contains(want), "missing '{want}' in: {e}");
        }
        assert!(check_manifest(&serde_json::from_str(&manifest("1.0.0")).unwrap()).is_empty());
    }

    #[test]
    fn a_crooked_icon_and_missing_pieces_are_refused() {
        let d = folder();
        fs::write(d.path().join("icon.png"), png(300, 200)).unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).unwrap_err().to_string().contains("square"));
        fs::write(d.path().join("icon.png"), png(256, 256)).unwrap();
        fs::remove_file(d.path().join("README.md")).unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).unwrap_err().to_string().contains("README"));
    }

    #[test]
    fn a_csproj_without_a_build_says_so() {
        let d = folder();
        fs::write(d.path().join("M.csproj"), "<Project/>").unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).unwrap_err().to_string().contains("build it first"));
    }

    #[test]
    fn a_file_twice_in_the_package_is_refused() {
        let d = folder();
        fs::create_dir_all(d.path().join("package")).unwrap();
        fs::write(d.path().join("package/icon.png"), "other").unwrap();
        assert!(plan(d.path(), &ProjectConfig::default()).unwrap_err().to_string().contains("two files"));
    }
}
