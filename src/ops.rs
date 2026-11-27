//! Every operation once, returning structured data: the command line prints it, the MCP server sends it as JSON.

use crate::api::Api;
use crate::browser::Browser;
use crate::config::{self, pick, split_package, ProjectConfig, UserConfig};
use crate::{pack, verify, wiki};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub type Log<'a> = &'a mut dyn FnMut(String);

pub struct Ctx {
    pub user: UserConfig,
}

impl Ctx {
    pub fn load() -> Result<Ctx> {
        Ok(Ctx { user: config::load_user()? })
    }

    fn api(&self) -> Api {
        Api::new(&self.user.site(), None)
    }

    fn api_with_token(&self) -> Result<Api> {
        Ok(Api::new(&self.user.site(), Some(self.user.token()?)))
    }
}

/// Author, community and categories for a folder: flags, then tstore.toml, then the user's config.
pub struct Target {
    pub author: String,
    pub community: String,
    pub categories: Vec<String>,
}

pub fn target(ctx: &Ctx, project: &ProjectConfig, author: Option<&str>, community: Option<&str>, categories: &[String]) -> Result<Target> {
    let author = pick("author", &[author, project.author.as_deref(), ctx.user.author.as_deref()])?;
    let community = pick("community", &[community, project.community.as_deref(), ctx.user.community.as_deref()])?;
    let categories = if !categories.is_empty() { categories.to_vec() } else { project.categories.clone() };
    Ok(Target { author, community, categories })
}

pub fn pack(ctx: &Ctx, folder: &Path, out: Option<&Path>, author: Option<&str>) -> Result<(Value, PathBuf)> {
    let project = config::load_project(folder)?;
    let author = pick("author", &[author, project.author.as_deref(), ctx.user.author.as_deref()])?;
    let plan = pack::plan(folder, &project)?;
    let zip = out.map(Path::to_path_buf).unwrap_or_else(|| folder.join("build").join(plan.file_name(&author)));
    pack::write_zip(&plan, &zip)?;
    let files: Vec<Value> = plan
        .files
        .iter()
        .map(|(p, b)| json!({"path": p, "from": plan.sources[p], "bytes": b.len(), "sha256": verify::sha256(b)}))
        .collect();
    let v = json!({"zip": zip.display().to_string(), "package": format!("{author}-{}", plan.name), "version": plan.version,
                   "bytes": std::fs::metadata(&zip)?.len(), "files": files, "notes": plan.notes});
    Ok((v, zip))
}

/// The confirmation a write asks for: the package's full name with its version.
pub fn confirmation(author: &str, name: &str, version: &str) -> String {
    format!("{author}-{name}-{version}")
}

/// Name and version from a package zip's own manifest.
pub fn zip_identity(zip: &[u8]) -> Result<(String, String)> {
    let mut z = ::zip::ZipArchive::new(std::io::Cursor::new(zip)).context("not a zip")?;
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_name("manifest.json").context("the zip has no manifest.json")?, &mut s)?;
    let m: Value = serde_json::from_str(s.trim_start_matches('\u{feff}'))?;
    Ok((m["name"].as_str().unwrap_or_default().to_string(), m["version_number"].as_str().unwrap_or_default().to_string()))
}

pub fn publish(ctx: &Ctx, zip_path: &Path, t: &Target, confirm: &str, log: Log) -> Result<Value> {
    let zip = std::fs::read(zip_path).with_context(|| format!("reading {}", zip_path.display()))?;
    let (name, version) = zip_identity(&zip)?;
    let want = confirmation(&t.author, &name, &version);
    if confirm != want {
        bail!("publishing is for good: confirm with exactly \"{want}\"");
    }
    if t.categories.is_empty() {
        bail!("no category: pass --category (see `tstore categories --community {}`) or set categories in tstore.toml", t.community);
    }
    let api = ctx.api_with_token()?;
    let file = pack::file_name(zip_path);
    let r = api.publish(&file, &zip, &t.author, &t.community, &t.categories, log)?;
    Ok(json!({"published": want, "page": api.package_page(&t.community, &t.author, &name), "result": r["result"]}))
}

/// What the site serves for a version against a local zip or mod folder (packed in memory, nothing written).
pub fn verify(ctx: &Ctx, package: &str, version: &str, local: &Path, log: Log) -> Result<Value> {
    let (author, name) = split_package(package)?;
    let api = ctx.api();
    log(format!("downloading {author}/{name} {version}"));
    let site = verify::zip_hashes(&api.download(&author, &name, version)?)?;
    let here = if local.is_dir() {
        let plan = pack::plan(local, &config::load_project(local)?)?;
        plan.files.iter().map(|(p, b)| (p.clone(), verify::sha256(b))).collect::<BTreeMap<_, _>>()
    } else {
        verify::zip_hashes(&std::fs::read(local).with_context(|| format!("reading {}", local.display()))?)?
    };
    let report = verify::compare(&site, &here);
    Ok(json!({"package": format!("{author}/{name}"), "version": version, "against": local.display().to_string(),
              "same": report.same, "files": report.files}))
}

pub fn info(ctx: &Ctx, package: &str, version: Option<&str>) -> Result<Value> {
    let (author, name) = split_package(package)?;
    let api = ctx.api();
    let p = api.package(&author, &name)?;
    let mut v = json!({
        "package": p["full_name"], "deprecated": p["is_deprecated"], "downloads": p["total_downloads"],
        "rating": p["rating_score"], "updated": p["date_updated"], "website": p["latest"]["website_url"],
        "latest": {"version": p["latest"]["version_number"], "description": p["latest"]["description"],
                   "dependencies": p["latest"]["dependencies"], "downloads": p["latest"]["downloads"], "created": p["latest"]["date_created"]},
        "communities": p["community_listings"],
    });
    if let Some(ver) = version {
        let x = api.version(&author, &name, ver)?;
        v["version"] = json!({"version": x["version_number"], "description": x["description"], "dependencies": x["dependencies"],
                              "downloads": x["downloads"], "created": x["date_created"], "download_url": x["download_url"]});
    }
    Ok(v)
}

pub fn categories(ctx: &Ctx, community: Option<&str>) -> Result<Value> {
    let community = pick("community", &[community, ctx.user.community.as_deref()])?;
    let list = ctx.api().categories(&community)?;
    Ok(json!({"community": community, "categories": list.into_iter().map(|(slug, name)| json!({"slug": slug, "name": name})).collect::<Vec<_>>()}))
}

pub fn deprecate(ctx: &Ctx, package: &str, undo: bool, confirm: &str, log: Log) -> Result<Value> {
    let (author, name) = split_package(package)?;
    let want = format!("{author}-{name}");
    if confirm != want {
        bail!("{} is seen by every player: confirm with exactly \"{want}\"", if undo { "undeprecating" } else { "deprecating" });
    }
    let api = ctx.api();
    let p = api.package(&author, &name)?;
    let wanted = !undo;
    if p["is_deprecated"].as_bool() == Some(wanted) {
        return Ok(json!({"package": want, "deprecated": wanted, "changed": false}));
    }
    let community = p["community_listings"][0]["community"].as_str().map(String::from)
        .or_else(|| ctx.user.community.clone()).ok_or_else(|| anyhow::anyhow!("the package lists no community"))?;
    let page = api.package_page(&community, &author, &name);
    let browser = Browser::open(&ctx.user.browser(), &ctx.user.site())?;
    let status = browser.submit_form(&page, if undo { "undeprecate" } else { "deprecate" })?;
    log(format!("the page answered HTTP {status}"));
    for _ in 0..15 {
        if api.package(&author, &name)?["is_deprecated"].as_bool() == Some(wanted) {
            return Ok(json!({"package": want, "deprecated": wanted, "changed": true}));
        }
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    bail!("the site still says deprecated = {} after 30 s", !wanted)
}

/// Who the browser is logged in as, and the teams they belong to (nothing is written).
pub fn whoami(ctx: &Ctx) -> Result<Value> {
    let browser = Browser::open(&ctx.user.browser(), &ctx.user.site())?;
    let me = browser.get_as_person(&format!("{}/api/experimental/current-user/", ctx.user.site()))?;
    Ok(json!({"user": me["username"], "teams": me["teams"], "capabilities": me["capabilities"]}))
}

pub fn wiki_list(ctx: &Ctx, package: &str) -> Result<Value> {
    let (author, name) = split_package(package)?;
    let pages = ctx.api().wiki(&author, &name)?;
    Ok(json!({"package": format!("{author}/{name}"), "pages": pages.iter().map(|p| json!({"title": p["title"], "id": p["id"], "slug": p["slug"]})).collect::<Vec<_>>()}))
}

/// The wiki folder and package for a mod folder's tstore.toml, or as given.
pub fn wiki_source(folder: &Path, package: Option<&str>) -> Result<(PathBuf, String)> {
    let project = config::load_project(folder).unwrap_or_default();
    let w = project.wiki.clone().unwrap_or_default();
    let package = pick("package", &[package, Some(w.package.as_str())])?;
    let dir = if folder.join(w.dir.as_deref().unwrap_or("wiki")).is_dir() { folder.join(w.dir.as_deref().unwrap_or("wiki")) } else { folder.to_path_buf() };
    Ok((dir, package))
}

pub fn wiki_push(ctx: &Ctx, dir: &Path, package: &str, confirm: Option<&str>, log: Log) -> Result<Value> {
    let (author, name) = split_package(package)?;
    let pages = wiki::load(dir)?;
    if pages.is_empty() {
        bail!("no NN-*.md pages in {}", dir.display());
    }
    let api = ctx.api();
    let existing: BTreeMap<String, Value> = api.wiki(&author, &name)?.into_iter().map(|p| (p["title"].as_str().unwrap_or_default().to_string(), p)).collect();
    let community = api.package(&author, &name)?["community_listings"][0]["community"].as_str().map(String::from)
        .or_else(|| ctx.user.community.clone()).ok_or_else(|| anyhow::anyhow!("the package lists no community"))?;
    let address = |slug: &str| api.wiki_page_url(&community, &author, &name, slug);
    // What the site has now, and the addresses of the pages that exist.
    let mut on_site: BTreeMap<String, String> = BTreeMap::new();
    let mut addresses: BTreeMap<String, String> = BTreeMap::new();
    let mut ids: BTreeMap<String, Value> = BTreeMap::new();
    for p in &pages {
        if let Some(e) = existing.get(&p.title) {
            let page = api.wiki_page(id_of(&e["id"])?)?;
            on_site.insert(p.file.clone(), page["markdown_content"].as_str().unwrap_or_default().to_string());
            addresses.insert(p.file.clone(), address(e["slug"].as_str().unwrap_or_default()));
            ids.insert(p.file.clone(), e["id"].clone());
        }
    }
    let action = |p: &wiki::Page| match on_site.get(&p.file) {
        None => "create",
        Some(t) if same_text(t, &wiki::link(&p.markdown, &addresses)) => "unchanged",
        Some(_) => "update",
    };
    let mine: std::collections::BTreeSet<_> = pages.iter().map(|p| p.title.clone()).collect();
    let site_only: Vec<_> = existing.keys().filter(|t| !mine.contains(*t)).cloned().collect();
    let plan: Vec<Value> = pages.iter().map(|p| json!({"file": p.file, "title": p.title, "action": action(p)})).collect();
    let changes = plan.iter().filter(|x| x["action"] != "unchanged").count();
    let mut v = json!({"package": format!("{author}/{name}"), "dir": dir.display().to_string(), "pages": plan, "changes": changes,
                       "on_the_site_only_left_alone": site_only, "links_to_missing_files": wiki::dangling(&pages)});
    let Some(confirm) = confirm else {
        v["dry_run"] = json!(true);
        return Ok(v);
    };
    let want = format!("{author}-{name}");
    if confirm != want {
        bail!("writing the wiki: confirm with exactly \"{want}\"");
    }
    if changes == 0 {
        v["written"] = json!(0);
        return Ok(v);
    }
    let browser = Browser::open(&ctx.user.browser(), &ctx.user.site())?;
    let url = api.wiki_post_url(&author, &name);
    let actions: BTreeMap<String, &str> = pages.iter().map(|p| (p.file.clone(), action(p))).collect();
    let mut written = 0;
    // Pass 1: every page that is new or changed, with the links that can be made already.
    for p in pages.iter().filter(|p| actions[&p.file] != "unchanged") {
        let text = wiki::link(&p.markdown, &addresses);
        let mut body = json!({"title": p.title, "markdown_content": text});
        if let Some(id) = ids.get(&p.file) {
            body["id"] = id.clone();
        }
        let r = browser.post_as_person(&url, &body)?;
        written += 1;
        log(format!("{} {}", actions[&p.file], p.title));
        on_site.insert(p.file.clone(), text);
        ids.insert(p.file.clone(), r["id"].clone());
        addresses.insert(p.file.clone(), address(r["slug"].as_str().unwrap_or_default()));
    }
    // Pass 2: links to the pages that did not exist before.
    for p in &pages {
        let text = wiki::link(&p.markdown, &addresses);
        if !on_site.get(&p.file).is_some_and(|s| same_text(s, &text)) {
            browser.post_as_person(&url, &json!({"id": ids[&p.file], "title": p.title, "markdown_content": text}))?;
            on_site.insert(p.file.clone(), text);
            written += 1;
            log(format!("links in {}", p.title));
        }
    }
    // Read back: every page's text on the site is what was meant.
    let mut differ = Vec::new();
    for p in &pages {
        let page = api.wiki_page(id_of(&ids[&p.file])?)?;
        if !same_text(page["markdown_content"].as_str().unwrap_or_default(), on_site.get(&p.file).map(String::as_str).unwrap_or_default()) {
            differ.push(p.title.clone());
        }
    }
    v["written"] = json!(written);
    v["read_back_differs"] = json!(differ);
    v["wiki"] = json!(format!("{}/c/{community}/p/{author}/{name}/wiki/", ctx.user.site()));
    if !differ.is_empty() {
        bail!("written, but the site's text differs for: {}", differ.join(", "));
    }
    Ok(v)
}

/// The site keeps a page's text without its trailing line ends.
fn same_text(a: &str, b: &str) -> bool {
    a.trim_end() == b.trim_end()
}

/// A wiki page's id, which the site sends as a number or as text.
fn id_of(v: &Value) -> Result<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).ok_or_else(|| anyhow::anyhow!("the site gave no page id ({v})"))
}

/// pack -> publish -> download what the site serves and compare it with the zip.
pub fn release(ctx: &Ctx, folder: &Path, t: &Target, confirm: &str, log: Log) -> Result<Value> {
    let (packed, zip) = pack(ctx, folder, None, Some(&t.author))?;
    let name = packed["package"].as_str().unwrap_or_default().split_once('-').map(|x| x.1.to_string()).unwrap_or_default();
    let version = packed["version"].as_str().unwrap_or_default().to_string();
    log(format!("packed {}", zip.display()));
    let published = publish(ctx, &zip, t, confirm, log)?;
    let mut checked = Value::Null;
    for attempt in 1..=10 {
        match verify(ctx, &format!("{}/{name}", t.author), &version, &zip, log) {
            Ok(v) => {
                checked = v;
                break;
            }
            Err(e) if attempt < 10 => {
                log(format!("not served yet ({e}); trying again"));
                std::thread::sleep(std::time::Duration::from_secs(6));
            }
            Err(e) => return Err(e.context("published, but the download could not be checked")),
        }
    }
    Ok(json!({"packed": packed, "published": published, "verified": checked}))
}
