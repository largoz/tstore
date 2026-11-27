//! Settings: the user's (`~/.config/tstore/config.toml`) and a mod folder's (`tstore.toml`), command-line flags over both.
//! Nothing about a site, an author or a game is compiled in except the site's public address, and that can be changed too.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_SITE: &str = "https://thunderstore.io";
pub const DEFAULT_PORT: u16 = 9224;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserConfig {
    /// The team packages are published under.
    pub author: Option<String>,
    /// A community's identifier, e.g. "pit-of-goblin".
    pub community: Option<String>,
    /// Where the publishing token is kept (one line, chmod 600).
    pub token_file: Option<PathBuf>,
    /// The site; only a test changes it.
    pub site: Option<String>,
    #[serde(default)]
    pub browser: BrowserConfig,
}

/// A logged-in Chromium for what the site lets only a person do (the wiki, deprecating): the page sends its own session.
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct BrowserConfig {
    pub binary: Option<String>,
    /// A Chromium user data folder that is logged in to the site.
    pub profile: Option<PathBuf>,
    pub port: Option<u16>,
}

/// A mod folder's own settings, all optional.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectConfig {
    pub author: Option<String>,
    pub community: Option<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    /// Files put at the root of the package besides the usual ones, relative to the folder.
    #[serde(default)]
    pub files: Vec<String>,
    /// The DLL to pack when it is not found from a .csproj, relative to the folder.
    pub dll: Option<String>,
    /// Check the version in the code against manifest.json (a `VERSION = "x.y.z"` const or MelonInfo's literal). Default: on.
    pub check_code_version: Option<bool>,
    pub wiki: Option<WikiConfig>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct WikiConfig {
    /// "Author/Name" whose wiki the folder's pages are.
    pub package: String,
    /// The folder of NN-*.md pages, relative to the mod folder; default "wiki".
    pub dir: Option<String>,
}

pub fn user_config_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("TSTORE_CONFIG") {
        return Some(PathBuf::from(p));
    }
    dirs::config_dir().map(|d| d.join("tstore").join("config.toml"))
}

pub fn load_user() -> Result<UserConfig> {
    let Some(path) = user_config_path() else { return Ok(UserConfig::default()) };
    if !path.exists() {
        return Ok(UserConfig::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("{} is not a valid tstore config", path.display()))
}

pub fn load_project(folder: &Path) -> Result<ProjectConfig> {
    let path = folder.join("tstore.toml");
    if !path.exists() {
        return Ok(ProjectConfig::default());
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("{} is not a valid tstore.toml", path.display()))
}

impl UserConfig {
    pub fn site(&self) -> String {
        std::env::var("TSTORE_SITE").ok().or_else(|| self.site.clone()).unwrap_or_else(|| DEFAULT_SITE.to_string())
    }

    /// The token, from THUNDERSTORE_TOKEN, a file named by THUNDERSTORE_TOKEN_FILE, the config's file, or
    /// ~/.config/thunderstore/token. Never printed.
    pub fn token(&self) -> Result<String> {
        if let Ok(t) = std::env::var("THUNDERSTORE_TOKEN") {
            if !t.trim().is_empty() {
                return Ok(t.trim().to_string());
            }
        }
        let file = std::env::var("THUNDERSTORE_TOKEN_FILE")
            .map(PathBuf::from)
            .ok()
            .or_else(|| self.token_file.as_deref().map(home))
            .or_else(|| dirs::config_dir().map(|d| d.join("thunderstore").join("token")));
        let Some(file) = file else { bail!("no token: set THUNDERSTORE_TOKEN or token_file in the config") };
        let t = std::fs::read_to_string(&file).with_context(|| format!("no token in {}", file.display()))?;
        let t = t.trim().to_string();
        if t.is_empty() {
            bail!("the token file {} is empty", file.display());
        }
        Ok(t)
    }

    pub fn browser(&self) -> BrowserConfig {
        let mut b = self.browser.clone();
        b.profile = b.profile.as_deref().map(home);
        b
    }
}

/// "~/x" -> the home folder's x.
pub fn home(p: &Path) -> PathBuf {
    match (p.strip_prefix("~"), dirs::home_dir()) {
        (Ok(rest), Some(h)) => h.join(rest),
        _ => p.to_path_buf(),
    }
}

/// The first of the given values that is set, else an error that says where to set it.
pub fn pick(what: &str, values: &[Option<&str>]) -> Result<String> {
    for v in values.iter().flatten() {
        if !v.trim().is_empty() {
            return Ok(v.trim().to_string());
        }
    }
    bail!("no {what}: pass --{what}, or set it in tstore.toml or in ~/.config/tstore/config.toml")
}

/// "Author/Name" or "Author-Name" into its two parts.
pub fn split_package(full: &str) -> Result<(String, String)> {
    let full = full.trim();
    let (a, b) = full
        .split_once('/')
        .or_else(|| full.split_once('-'))
        .ok_or_else(|| anyhow::anyhow!("'{full}' is not Author/Name"))?;
    if a.is_empty() || b.is_empty() || b.contains('/') {
        bail!("'{full}' is not Author/Name");
    }
    Ok((a.to_string(), b.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_name_splits_either_way() {
        assert_eq!(split_package("Largo/POGLib").unwrap(), ("Largo".into(), "POGLib".into()));
        assert_eq!(split_package("Largo-Black_Market").unwrap(), ("Largo".into(), "Black_Market".into()));
        assert!(split_package("POGLib").is_err());
        assert!(split_package("Largo/").is_err());
        assert!(split_package("a/b/c").is_err());
    }

    #[test]
    fn the_first_set_value_wins_and_a_missing_one_says_where_to_set_it() {
        assert_eq!(pick("author", &[None, Some(" "), Some("Largo"), Some("Other")]).unwrap(), "Largo");
        let e = pick("community", &[None, None]).unwrap_err().to_string();
        assert!(e.contains("--community") && e.contains("tstore.toml"));
    }

    #[test]
    fn a_tilde_means_home() {
        let h = dirs::home_dir().unwrap();
        assert_eq!(home(Path::new("~/.config/x")), h.join(".config/x"));
        assert_eq!(home(Path::new("/abs/~/x")), PathBuf::from("/abs/~/x"));
    }

    #[test]
    fn a_misspelt_key_is_refused_not_ignored() {
        assert!(toml::from_str::<ProjectConfig>("categorie = [\"mods\"]").is_err());
        let p: ProjectConfig = toml::from_str("categories = [\"mods\"]\n[wiki]\npackage = \"Largo/POGLib\"").unwrap();
        assert_eq!(p.categories, vec!["mods"]);
        assert_eq!(p.wiki.unwrap().package, "Largo/POGLib");
    }
}
