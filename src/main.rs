//! tstore: Thunderstore from the command line, and the same over MCP (`tstore mcp`).

mod api;
mod browser;
mod config;
mod guide;
mod mcp;
mod ops;
mod pack;
mod verify;
mod wiki;

use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "tstore", version, about = "Thunderstore from the command line and over MCP: pack, publish, verify, wiki.", after_help = "Run `tstore guide` for the setup and the release steps.")]
struct Cli {
    /// Print the result as JSON.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// The short guide: setup, a mod folder, the release steps and rules.
    Guide,
    /// Check a mod folder and write its package zip (default: <folder>/build/<Author>-<Name>-<x.y.z>.zip).
    Pack {
        #[arg(default_value = ".")]
        folder: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        author: Option<String>,
    },
    /// Publish a package zip. Irreversible: --confirm must be exactly Author-Name-x.y.z.
    Publish {
        zip: PathBuf,
        #[arg(long)]
        confirm: String,
        #[command(flatten)]
        target: TargetArgs,
    },
    /// Pack, publish, then download what the site serves and compare it file by file.
    Release {
        #[arg(default_value = ".")]
        folder: PathBuf,
        #[arg(long)]
        confirm: String,
        #[command(flatten)]
        target: TargetArgs,
    },
    /// Compare a published version with a local zip or mod folder, file by file.
    Verify {
        /// Author/Name
        package: String,
        version: String,
        /// The zip, or the mod folder (packed in memory).
        local: PathBuf,
    },
    /// A package's latest version, downloads, dependencies; one version's too.
    Info { package: String, version: Option<String> },
    /// A community's package categories.
    Categories {
        #[arg(long)]
        community: Option<String>,
    },
    /// Deprecate a package (or --undo). --confirm must be exactly Author-Name. Needs the logged-in browser.
    Deprecate {
        package: String,
        #[arg(long)]
        confirm: String,
        #[arg(long)]
        undo: bool,
    },
    /// Who the configured browser is logged in as (the wiki and deprecating need it). Writes nothing.
    Whoami,
    /// A package's wiki.
    Wiki {
        #[command(subcommand)]
        cmd: WikiCmd,
    },
    /// Serve the same over MCP (stdio).
    Mcp,
}

#[derive(clap::Args)]
struct TargetArgs {
    #[arg(long = "category")]
    categories: Vec<String>,
    #[arg(long)]
    community: Option<String>,
    #[arg(long)]
    author: Option<String>,
}

#[derive(Subcommand)]
enum WikiCmd {
    /// The pages on the site.
    List { package: String },
    /// Write NN-*.md pages to the wiki. Without --confirm it only shows what would change.
    Push {
        /// A mod folder (its tstore.toml [wiki]) or the pages' folder.
        #[arg(default_value = ".")]
        folder: PathBuf,
        #[arg(long)]
        package: Option<String>,
        /// Exactly Author-Name.
        #[arg(long)]
        confirm: Option<String>,
    },
}

fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    if let Err(e) = run(cli) {
        if json {
            println!("{}", serde_json::json!({"ok": false, "error": format!("{e:#}")}));
        } else {
            eprintln!("error: {e:#}");
        }
        std::process::exit(1);
    }
}

fn run(cli: Cli) -> Result<()> {
    let json = cli.json;
    if matches!(cli.cmd, Cmd::Guide) {
        print!("{}", guide::GUIDE);
        return Ok(());
    }
    if matches!(cli.cmd, Cmd::Mcp) {
        return mcp::serve();
    }
    let ctx = ops::Ctx::load()?;
    let mut log = |m: String| eprintln!("  {m}");
    let v: Value = match cli.cmd {
        Cmd::Pack { folder, out, author } => ops::pack(&ctx, &folder, out.as_deref(), author.as_deref())?.0,
        Cmd::Publish { zip, confirm, target } => {
            let folder = zip.parent().and_then(|p| p.parent()).map(PathBuf::from).unwrap_or_default();
            let project = config::load_project(&folder).unwrap_or_default();
            let t = ops::target(&ctx, &project, target.author.as_deref(), target.community.as_deref(), &target.categories)?;
            ops::publish(&ctx, &zip, &t, &confirm, &mut log)?
        }
        Cmd::Release { folder, confirm, target } => {
            let project = config::load_project(&folder)?;
            let t = ops::target(&ctx, &project, target.author.as_deref(), target.community.as_deref(), &target.categories)?;
            ops::release(&ctx, &folder, &t, &confirm, &mut log)?
        }
        Cmd::Verify { package, version, local } => ops::verify(&ctx, &package, &version, &local, &mut log)?,
        Cmd::Info { package, version } => ops::info(&ctx, &package, version.as_deref())?,
        Cmd::Categories { community } => ops::categories(&ctx, community.as_deref())?,
        Cmd::Deprecate { package, confirm, undo } => ops::deprecate(&ctx, &package, undo, &confirm, &mut log)?,
        Cmd::Whoami => ops::whoami(&ctx)?,
        Cmd::Wiki { cmd: WikiCmd::List { package } } => ops::wiki_list(&ctx, &package)?,
        Cmd::Wiki { cmd: WikiCmd::Push { folder, package, confirm } } => {
            let (dir, package) = ops::wiki_source(&folder, package.as_deref())?;
            ops::wiki_push(&ctx, &dir, &package, confirm.as_deref(), &mut log)?
        }
        Cmd::Guide | Cmd::Mcp => unreachable!(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({"ok": true, "result": v}))?);
    } else {
        print_human(&v);
    }
    Ok(())
}

/// The result as readable text: lists of objects as lines, the rest as `key: value`.
fn print_human(v: &Value) {
    fn line(x: &Value) -> String {
        match x {
            Value::Object(o) => o.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| format!("{k}={}", short(v))).collect::<Vec<_>>().join("  "),
            other => short(other),
        }
    }
    fn short(x: &Value) -> String {
        match x {
            // a SHA-256 is told apart by its start
            Value::String(s) if s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()) => format!("{}…", &s[..12]),
            Value::String(s) => s.clone(),
            Value::Array(a) if a.iter().all(|i| !i.is_object()) => a.iter().map(short).collect::<Vec<_>>().join(", "),
            other => other.to_string(),
        }
    }
    let Value::Object(o) = v else { println!("{v}"); return };
    for (k, x) in o {
        match x {
            Value::Array(a) if a.iter().any(|i| i.is_object()) => {
                println!("{k}:");
                for i in a {
                    println!("  {}", line(i));
                }
            }
            Value::Object(_) => println!("{k}: {}", line(x)),
            _ => println!("{k}: {}", short(x)),
        }
    }
}
