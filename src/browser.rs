//! What the site lets only a logged-in person do (writing a wiki, deprecating a package) is sent from inside a tab of a
//! Chromium that is logged in, over its DevTools port: the page reads its own session and sends it. The session never
//! leaves the browser, is not printed and is not stored.

use crate::config::{BrowserConfig, DEFAULT_PORT};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Browser {
    port: u16,
    site: String,
    /// The Chromium this started, closed when done; None when one was running already.
    started: Option<Child>,
}

impl Browser {
    /// A Chromium with the DevTools port open: the one running, or one started from the config's binary and logged-in profile.
    pub fn open(cfg: &BrowserConfig, site: &str) -> Result<Browser> {
        let port = cfg.port.unwrap_or(DEFAULT_PORT);
        let mut b = Browser { port, site: site.trim_end_matches('/').to_string(), started: None };
        if b.version().is_ok() {
            return Ok(b);
        }
        let (Some(binary), Some(profile)) = (&cfg.binary, &cfg.profile) else {
            bail!("no browser on port {port}, and the config names none to start: set [browser] binary and profile in ~/.config/tstore/config.toml");
        };
        let child = Command::new(binary)
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--remote-debugging-port={port}"))
            .arg("--no-first-run")
            .arg(format!("{}/", b.site))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {binary}"))?;
        b.started = Some(child);
        let until = Instant::now() + Duration::from_secs(40);
        while b.version().is_err() {
            if Instant::now() > until {
                bail!("the browser did not open its DevTools port {port} in 40 s");
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        Ok(b)
    }

    fn version(&self) -> Result<Value> {
        Ok(ureq::get(&format!("http://127.0.0.1:{}/json/version", self.port)).timeout(Duration::from_secs(3)).call()?.into_json()?)
    }

    /// The DevTools address of a tab on the site, opening one when there is none; waits until it has loaded.
    fn tab(&self) -> Result<String> {
        let list = || -> Result<Vec<Value>> {
            Ok(ureq::get(&format!("http://127.0.0.1:{}/json", self.port)).timeout(Duration::from_secs(5)).call()?.into_json()?)
        };
        let on_site = |tabs: &[Value]| {
            tabs.iter()
                .find(|t| t["type"] == "page" && t["url"].as_str().is_some_and(|u| u.starts_with(&self.site)))
                .and_then(|t| t["webSocketDebuggerUrl"].as_str().map(String::from))
        };
        if let Some(ws) = on_site(&list()?) {
            return Ok(ws);
        }
        ureq::put(&format!("http://127.0.0.1:{}/json/new?{}/", self.port, self.site)).call().context("opening a tab")?;
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(ws) = on_site(&list()?) {
                std::thread::sleep(Duration::from_secs(3)); // its scripts and cookies
                return Ok(ws);
            }
            if Instant::now() > until {
                bail!("no tab of {} opened in 30 s", self.site);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Run an expression in the site's tab and return its value (a promise is awaited). Waits until the tab holds a loaded
    /// page of the site: a tab just opened is an empty document for a while, and that one may not read the site's cookies.
    pub fn evaluate(&self, expression: &str) -> Result<Value> {
        let ws = self.tab()?;
        let until = Instant::now() + Duration::from_secs(45);
        loop {
            let state = self.evaluate_in(&ws, "location.origin + '|' + document.readyState")?;
            if state.as_str() == Some(&format!("{}|complete", self.site)) {
                break;
            }
            if Instant::now() > until {
                bail!("the site's page did not load in 45 s (the tab shows {state})");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        self.evaluate_in(&ws, expression)
    }

    fn evaluate_in(&self, ws: &str, expression: &str) -> Result<Value> {
        let (mut socket, _) = tungstenite::connect(ws).context("connecting to the tab")?;
        let ask = json!({"id": 1, "method": "Runtime.evaluate", "params": {"expression": expression, "awaitPromise": true, "returnByValue": true}});
        socket.send(tungstenite::Message::Text(ask.to_string()))?;
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            if Instant::now() > until {
                bail!("the page gave no answer in 120 s");
            }
            let msg = socket.read()?;
            let tungstenite::Message::Text(text) = msg else { continue };
            let v: Value = serde_json::from_str(&text)?;
            if v["id"] != 1 {
                continue;
            }
            if let Some(e) = v.get("exceptionDetails").or(v["result"].get("exceptionDetails")) {
                let detail = e["exception"]["description"].as_str().unwrap_or_else(|| e["text"].as_str().unwrap_or("?"));
                bail!("the page threw: {}", detail.lines().next().unwrap_or(detail));
            }
            return Ok(v["result"]["result"]["value"].clone());
        }
    }

    /// POST JSON to the site's API as the logged-in person (the wiki's way: "Authorization: Session <id>").
    pub fn post_as_person(&self, url: &str, body: &Value) -> Result<Value> {
        let expr = format!(
            r#"(async (url, body) => {{
  const m = document.cookie.match(/(?:^|;\s*)sessionid=([^;]+)/);
  if (!m) return JSON.stringify({{error: "the browser is not logged in to the site"}});
  const r = await fetch(url, {{method: "POST", credentials: "omit", body: JSON.stringify(body),
    headers: {{"Content-Type": "application/json", "Authorization": "Session " + m[1]}}}});
  return JSON.stringify({{status: r.status, text: await r.text()}});
}})({}, {})"#,
            json!(url),
            body
        );
        let raw = self.evaluate(&expr)?;
        let r: Value = serde_json::from_str(raw.as_str().unwrap_or("{\"error\":\"the page gave no answer\"}"))?;
        if let Some(e) = r["error"].as_str() {
            bail!("{e}");
        }
        let status = r["status"].as_u64().unwrap_or(0);
        let text = r["text"].as_str().unwrap_or_default();
        if !(200..300).contains(&status) {
            bail!("HTTP {status}: {}", text.chars().take(300).collect::<String>());
        }
        serde_json::from_str(text).map_err(|e| anyhow!("the site's answer is not JSON: {e}"))
    }

    /// GET JSON from the site's API as the logged-in person.
    pub fn get_as_person(&self, url: &str) -> Result<Value> {
        let expr = format!(
            r#"(async (url) => {{
  const m = document.cookie.match(/(?:^|;\s*)sessionid=([^;]+)/);
  if (!m) return JSON.stringify({{error: "the browser is not logged in to the site"}});
  const r = await fetch(url, {{credentials: "omit", headers: {{"Authorization": "Session " + m[1]}}}});
  return JSON.stringify({{status: r.status, text: await r.text()}});
}})({})"#,
            json!(url)
        );
        let raw = self.evaluate(&expr)?;
        let r: Value = serde_json::from_str(raw.as_str().unwrap_or("{\"error\":\"the page gave no answer\"}"))?;
        if let Some(e) = r["error"].as_str() {
            bail!("{e}");
        }
        let status = r["status"].as_u64().unwrap_or(0);
        let text = r["text"].as_str().unwrap_or_default();
        if !(200..300).contains(&status) {
            bail!("HTTP {status}: {}", text.chars().take(300).collect::<String>());
        }
        serde_json::from_str(text).map_err(|e| anyhow!("the site's answer is not JSON: {e}"))
    }

    /// Submit the package page's own form (deprecate / undeprecate) as the logged-in person.
    pub fn submit_form(&self, page_url: &str, field: &str) -> Result<u64> {
        let expr = format!(
            r#"(async (url, field) => {{
  const m = document.cookie.match(/(?:^|;\s*)csrftoken=([^;]+)/);
  if (!m) return JSON.stringify({{error: "the browser is not logged in to the site"}});
  const body = "csrfmiddlewaretoken=" + encodeURIComponent(m[1]) + "&" + field + "=" + field;
  const r = await fetch(url, {{method: "POST", credentials: "include", body,
    headers: {{"Content-Type": "application/x-www-form-urlencoded", "X-CSRFToken": m[1]}}}});
  return JSON.stringify({{status: r.status}});
}})({}, {})"#,
            json!(page_url),
            json!(field)
        );
        let raw = self.evaluate(&expr)?;
        let r: Value = serde_json::from_str(raw.as_str().unwrap_or("{}"))?;
        if let Some(e) = r["error"].as_str() {
            bail!("{e}");
        }
        Ok(r["status"].as_u64().unwrap_or(0))
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if let Some(mut c) = self.started.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
