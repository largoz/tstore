//! The same operations over MCP (JSON-RPC 2.0, one message per line on stdin/stdout). Reading tools act at once; a tool
//! that writes to the site needs `confirm` naming the package exactly, as the command line does.

use crate::guide::GUIDE;
use crate::ops::{self, Ctx};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const PROTOCOL: &str = "2025-06-18";

pub fn serve() -> Result<()> {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = handle(&line) {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// One message in, at most one out (notifications get none).
pub fn handle(line: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(m) => m,
        Err(e) => return Some(error(Value::Null, -32700, &format!("parse error: {e}"))),
    };
    let id = msg.get("id").cloned();
    let method = msg["method"].as_str().unwrap_or_default();
    let id = id?; // a notification
    let reply: Result<Value> = match method {
        "initialize" => {
            let asked = msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL).to_string();
            Ok(json!({"protocolVersion": asked, "capabilities": {"tools": {}},
                      "serverInfo": {"name": "tstore", "version": env!("CARGO_PKG_VERSION")}, "instructions": GUIDE}))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => Ok(call(&msg["params"]["name"], &msg["params"]["arguments"])),
        _ => return Some(error(id, -32601, &format!("no method {method}"))),
    };
    Some(match reply {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => error(id, -32603, &e.to_string()),
    })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn tool(name: &str, description: &str, props: Value, required: &[&str]) -> Value {
    json!({"name": name, "description": description, "inputSchema": {"type": "object", "properties": props, "required": required}})
}

fn tools() -> Vec<Value> {
    let s = |d: &str| json!({"type": "string", "description": d});
    let cats = json!({"type": "array", "items": {"type": "string"}, "description": "category slugs (tstore_categories); default: the folder's tstore.toml"});
    vec![
        tool("tstore_guide", "The short guide: setup, a mod folder, the release steps and rules.", json!({}), &[]),
        tool("tstore_info", "A package's latest version, downloads, dependencies, deprecation; one version's data too.",
             json!({"package": s("Author/Name"), "version": s("x.y.z, optional")}), &["package"]),
        tool("tstore_categories", "A community's package categories.", json!({"community": s("e.g. pit-of-goblin; default from the config")}), &[]),
        tool("tstore_pack", "Check a mod folder and write its package zip (nothing is sent anywhere).",
             json!({"folder": s("the mod folder"), "out": s("zip path, optional"), "author": s("optional")}), &["folder"]),
        tool("tstore_verify", "Download a published version and compare it file by file with a local zip or mod folder.",
             json!({"package": s("Author/Name"), "version": s("x.y.z"), "local": s("zip or mod folder")}), &["package", "version", "local"]),
        tool("tstore_publish", "Publish a zip. Irreversible: only on the owner's word; confirm must be exactly Author-Name-x.y.z.",
             json!({"zip": s("the package zip"), "confirm": s("Author-Name-x.y.z"), "categories": cats.clone(),
                    "community": s("optional"), "author": s("optional"), "folder": s("mod folder whose tstore.toml to use, optional")}), &["zip", "confirm"]),
        tool("tstore_release", "Pack, publish, then download and compare. Irreversible: only on the owner's word; confirm = Author-Name-x.y.z.",
             json!({"folder": s("the mod folder"), "confirm": s("Author-Name-x.y.z"), "categories": cats, "community": s("optional"), "author": s("optional")}),
             &["folder", "confirm"]),
        tool("tstore_whoami", "Who the configured browser is logged in as (the wiki and deprecating need it). Writes nothing.", json!({}), &[]),
        tool("tstore_wiki_list", "A package's wiki pages.", json!({"package": s("Author/Name")}), &["package"]),
        tool("tstore_wiki_push", "Write a folder of NN-*.md pages to a package's wiki. Without confirm: only shows what would change. With confirm = Author-Name: writes (needs the logged-in browser), then reads back.",
             json!({"folder": s("mod folder (its tstore.toml [wiki]) or the pages' folder"), "package": s("Author/Name, optional"), "confirm": s("Author-Name, optional")}), &["folder"]),
        tool("tstore_deprecate", "Deprecate (or undo) a package; every player sees it. confirm = Author-Name. Needs the logged-in browser.",
             json!({"package": s("Author/Name"), "confirm": s("Author-Name"), "undo": {"type": "boolean"}}), &["package", "confirm"]),
    ]
}

fn call(name: &Value, args: &Value) -> Value {
    let mut log = Vec::new();
    let result = run(name.as_str().unwrap_or_default(), args, &mut |m| log.push(m));
    match result {
        Ok(mut v) => {
            if !log.is_empty() {
                v["log"] = json!(log);
            }
            json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}], "isError": false})
        }
        Err(e) => json!({"content": [{"type": "text", "text": format!("{e:#}{}", if log.is_empty() { String::new() } else { format!("\n\n{}", log.join("\n")) })}], "isError": true}),
    }
}

fn run(name: &str, a: &Value, log: &mut dyn FnMut(String)) -> Result<Value> {
    let str_ = |k: &str| a[k].as_str().map(String::from);
    let need = |k: &str| a[k].as_str().map(String::from).ok_or_else(|| anyhow!("{k} is required"));
    let cats: Vec<String> = a["categories"].as_array().map(|x| x.iter().filter_map(|c| c.as_str().map(String::from)).collect()).unwrap_or_default();
    if name == "tstore_guide" {
        return Ok(json!({"guide": GUIDE}));
    }
    let ctx = Ctx::load()?;
    match name {
        "tstore_info" => ops::info(&ctx, &need("package")?, str_("version").as_deref()),
        "tstore_categories" => ops::categories(&ctx, str_("community").as_deref()),
        "tstore_pack" => {
            let out = str_("out").map(PathBuf::from);
            Ok(ops::pack(&ctx, &PathBuf::from(need("folder")?), out.as_deref(), str_("author").as_deref())?.0)
        }
        "tstore_verify" => ops::verify(&ctx, &need("package")?, &need("version")?, &PathBuf::from(need("local")?), log),
        "tstore_publish" => {
            let zip = PathBuf::from(need("zip")?);
            let folder = str_("folder").map(PathBuf::from).or_else(|| zip.parent().and_then(|p| p.parent()).map(PathBuf::from));
            let project = folder.map(|f| crate::config::load_project(&f).unwrap_or_default()).unwrap_or_default();
            let t = ops::target(&ctx, &project, str_("author").as_deref(), str_("community").as_deref(), &cats)?;
            ops::publish(&ctx, &zip, &t, &need("confirm")?, log)
        }
        "tstore_release" => {
            let folder = PathBuf::from(need("folder")?);
            let project = crate::config::load_project(&folder)?;
            let t = ops::target(&ctx, &project, str_("author").as_deref(), str_("community").as_deref(), &cats)?;
            ops::release(&ctx, &folder, &t, &need("confirm")?, log)
        }
        "tstore_whoami" => ops::whoami(&ctx),
        "tstore_wiki_list" => ops::wiki_list(&ctx, &need("package")?),
        "tstore_wiki_push" => {
            let (dir, package) = ops::wiki_source(&PathBuf::from(need("folder")?), str_("package").as_deref())?;
            ops::wiki_push(&ctx, &dir, &package, str_("confirm").as_deref(), log)
        }
        "tstore_deprecate" => ops::deprecate(&ctx, &need("package")?, a["undo"].as_bool().unwrap_or(false), &need("confirm")?, log),
        _ => Err(anyhow!("no tool {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(v: Value) -> Value {
        handle(&v.to_string()).expect("an answer")
    }

    #[test]
    fn it_introduces_itself_with_the_guide() {
        let r = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(r["result"]["serverInfo"]["name"], "tstore");
        assert!(r["result"]["instructions"].as_str().unwrap().contains("RELEASE"));
        assert!(handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()).is_none());
    }

    #[test]
    fn every_tool_has_a_schema_and_every_write_asks_for_confirm() {
        let r = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
        let tools = r["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 11);
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
            let name = t["name"].as_str().unwrap();
            if ["tstore_publish", "tstore_release", "tstore_deprecate"].contains(&name) {
                assert!(t["inputSchema"]["required"].as_array().unwrap().contains(&json!("confirm")), "{name}");
            }
        }
    }

    #[test]
    fn a_wrong_call_is_an_error_not_a_crash() {
        let r = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "tstore_info", "arguments": {}}}));
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("package is required"));
        let r = ask(json!({"jsonrpc": "2.0", "id": 4, "method": "nothing"}));
        assert_eq!(r["error"]["code"], -32601);
        let r = handle("{not json").unwrap();
        assert_eq!(r["error"]["code"], -32700);
    }

    #[test]
    fn publishing_without_the_exact_confirmation_sends_nothing() {
        let d = tempfile::tempdir().unwrap();
        let zip = d.path().join("p.zip");
        let mut z = ::zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        z.start_file("manifest.json", ::zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut z, br#"{"name":"Thing","version_number":"1.2.3"}"#).unwrap();
        z.finish().unwrap();
        // The site is never asked: an address that cannot answer would fail differently.
        std::env::set_var("TSTORE_SITE", "http://127.0.0.1:9");
        let r = ask(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "tstore_publish",
            "arguments": {"zip": zip.display().to_string(), "confirm": "Someone-Thing-1.2.2", "author": "Someone", "community": "c", "categories": ["mods"]}}}));
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("confirm with exactly \"Someone-Thing-1.2.3\""), "{text}");
    }
}
