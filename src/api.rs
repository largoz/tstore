//! The site's public API: reading packages, downloading them, the categories of a community, a wiki's pages, and publishing
//! with the team's token. The token goes only into the Authorization header of the site's own address; no message prints it.

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use md5::{Digest, Md5};
use serde_json::{json, Value};
use std::io::Read;
use std::time::{Duration, Instant};

pub const POLL_EVERY: Duration = Duration::from_secs(2);
pub const POLL_FOR: Duration = Duration::from_secs(180);
const AGENT: &str = concat!("tstore/", env!("CARGO_PKG_VERSION"));
/// The most a download may be (a package on the site is far smaller): a wrong answer cannot fill the memory.
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;

pub struct Api {
    site: String,
    agent: ureq::Agent,
    token: Option<String>,
}

impl Api {
    pub fn new(site: &str, token: Option<String>) -> Self {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(120)).user_agent(AGENT).build();
        Api { site: site.trim_end_matches('/').to_string(), agent, token }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.site, path)
    }

    fn get_json(&self, path: &str) -> Result<Value> {
        // The site's cache keeps answers, a 404 too: a parameter of our own asks for a fresh one.
        let sep = if path.contains('?') { '&' } else { '?' };
        let nocache = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let r = self.agent.get(&format!("{}{sep}nocache={nocache}", self.url(path))).call();
        Ok(answer(r)?.into_json()?)
    }

    fn post_json(&self, url: &str, body: &Value) -> Result<Value> {
        let token = self.token.as_deref().ok_or_else(|| anyhow!("publishing needs the token"))?;
        let r = self.agent.post(url).set("Authorization", &format!("Bearer {token}")).set("Accept", "application/json").send_json(body.clone());
        Ok(answer(r)?.into_json()?)
    }

    /// The package's page data: its latest version, downloads, whether it is deprecated, its communities.
    pub fn package(&self, author: &str, name: &str) -> Result<Value> {
        self.get_json(&format!("/api/experimental/package/{author}/{name}/"))
            .with_context(|| format!("{author}/{name} on {}", self.site))
    }

    /// One version's data.
    pub fn version(&self, author: &str, name: &str, version: &str) -> Result<Value> {
        self.get_json(&format!("/api/experimental/package/{author}/{name}/{version}/"))
            .with_context(|| format!("{author}/{name} {version} on {}", self.site))
    }

    pub fn download(&self, author: &str, name: &str, version: &str) -> Result<Vec<u8>> {
        let r = answer(self.agent.get(&self.url(&format!("/package/download/{author}/{name}/{version}/"))).call())
            .with_context(|| format!("downloading {author}/{name} {version}"))?;
        let mut bytes = Vec::new();
        r.into_reader().take(MAX_DOWNLOAD + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_DOWNLOAD {
            bail!("the download is larger than {MAX_DOWNLOAD} bytes: not a package");
        }
        Ok(bytes)
    }

    /// The community's package categories: (identifier, name).
    pub fn categories(&self, community: &str) -> Result<Vec<(String, String)>> {
        let v = self.get_json(&format!("/api/cyberstorm/community/{community}/filters/"))?;
        Ok(v["package_categories"]
            .as_array()
            .map(|a| a.iter().map(|c| (s(&c["slug"]), s(&c["name"]))).collect())
            .unwrap_or_default())
    }

    /// A package's wiki pages (title, id, slug); none when the package has no wiki yet.
    pub fn wiki(&self, author: &str, name: &str) -> Result<Vec<Value>> {
        match self.get_json(&format!("/api/experimental/package/{author}/{name}/wiki/")) {
            Ok(v) => Ok(v["pages"].as_array().cloned().unwrap_or_default()),
            Err(e) if e.to_string().contains("HTTP 404") => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub fn wiki_page(&self, id: i64) -> Result<Value> {
        self.get_json(&format!("/api/experimental/wiki/page/{id}/"))
    }

    pub fn wiki_post_url(&self, author: &str, name: &str) -> String {
        self.url(&format!("/api/experimental/package/{author}/{name}/wiki/"))
    }

    pub fn package_page(&self, community: &str, author: &str, name: &str) -> String {
        self.url(&format!("/c/{community}/p/{author}/{name}/"))
    }

    pub fn wiki_page_url(&self, community: &str, author: &str, name: &str, slug: &str) -> String {
        self.url(&format!("/c/{community}/p/{author}/{name}/wiki/{slug}/"))
    }

    /// Upload a zip and submit it; waits for the site's verdict. Returns the finished submission.
    pub fn publish(&self, file_name: &str, zip: &[u8], author: &str, community: &str, categories: &[String], log: &mut dyn FnMut(String)) -> Result<Value> {
        let init = self.post_json(&self.url("/api/experimental/usermedia/initiate-upload/"), &json!({"filename": file_name, "file_size_bytes": zip.len()}))?;
        let uuid = init["user_media"]["uuid"].as_str().or(init["uuid"].as_str()).ok_or_else(|| anyhow!("the site gave no upload id"))?.to_string();
        let parts = init["upload_urls"].as_array().cloned().unwrap_or_default();
        if parts.is_empty() {
            bail!("the site gave no address to upload to");
        }
        log(format!("upload {uuid}: {} part(s)", parts.len()));
        let mut done = Vec::new();
        for p in &parts {
            let number = p["part_number"].as_u64().unwrap_or(1);
            let offset = p["offset"].as_u64().unwrap_or(0) as usize;
            let length = p["length"].as_u64().map(|l| l as usize).unwrap_or(zip.len());
            let chunk = zip.get(offset..offset.saturating_add(length).min(zip.len())).ok_or_else(|| anyhow!("part {number} lies outside the file"))?;
            let md5 = base64::engine::general_purpose::STANDARD.encode(Md5::digest(chunk));
            let url = p["url"].as_str().ok_or_else(|| anyhow!("part {number} has no address"))?;
            // The storage's own signed address: no token goes there.
            let r = answer(self.agent.put(url).set("Content-MD5", &md5).send_bytes(chunk)).with_context(|| format!("uploading part {number}"))?;
            let etag = r.header("ETag").unwrap_or_default().to_string();
            done.push(json!({"ETag": etag, "PartNumber": number}));
        }
        self.post_json(&self.url(&format!("/api/experimental/usermedia/{uuid}/finish-upload/")), &json!({"parts": done}))?;
        let submit = self.post_json(
            &self.url("/api/experimental/submission/submit-async/"),
            &json!({"upload_uuid": uuid, "author_name": author, "community_categories": {community: categories},
                    "communities": [community], "has_nsfw_content": false}),
        )?;
        let id = submit["id"].as_str().map(String::from).or_else(|| submit["id"].as_u64().map(|n| n.to_string()))
            .ok_or_else(|| anyhow!("the site gave no submission id"))?;
        log(format!("submitted {id}; waiting for the site"));
        let start = Instant::now();
        loop {
            let token = self.token.as_deref().unwrap_or_default();
            let r = self.agent.get(&self.url(&format!("/api/experimental/submission/poll-async/{id}/"))).set("Authorization", &format!("Bearer {token}")).call();
            let poll: Value = answer(r)?.into_json()?;
            match poll["status"].as_str().unwrap_or("").to_uppercase().as_str() {
                "FINISHED" => {
                    if let Some(errors) = poll["form_errors"].as_object().filter(|o| !o.is_empty()) {
                        bail!("the site refused the package: {}", Value::Object(errors.clone()));
                    }
                    if !poll["task_error"].is_null() {
                        bail!("the site failed: {}", poll["task_error"]);
                    }
                    if poll["result"].is_null() {
                        bail!("the site finished without a result");
                    }
                    return Ok(poll);
                }
                "ERROR" | "FAILED" | "FAILURE" => bail!("the submission failed: {poll}"),
                _ => {}
            }
            if start.elapsed() > POLL_FOR {
                bail!("no verdict after {} s: look at the site", POLL_FOR.as_secs());
            }
            std::thread::sleep(POLL_EVERY);
        }
    }
}

/// An HTTP answer, or an error that names the status and the start of the body.
fn answer(r: Result<ureq::Response, ureq::Error>) -> Result<ureq::Response> {
    match r {
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(code, resp)) => {
            let url = resp.get_url().split('?').next().unwrap_or_default().to_string();
            let body = resp.into_string().unwrap_or_default();
            let body: String = body.chars().take(400).collect();
            bail!("HTTP {code} from {url}: {body}")
        }
        Err(e) => Err(anyhow!(e)),
    }
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}
