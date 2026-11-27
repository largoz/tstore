//! The short guide: `tstore guide` prints it, the MCP server gives it as its instructions.

pub const GUIDE: &str = r##"tstore: Thunderstore from the command line and over MCP (any community, any game).

SETUP  ~/.config/tstore/config.toml
  author = "Largo"                 # the team you publish under
  community = "pit-of-goblin"      # default community
  token_file = "~/.config/thunderstore/token"   # the publishing token (or THUNDERSTORE_TOKEN); never printed
  [browser]                        # only for the wiki and deprecating (the site allows those to a logged-in person only)
  binary = "chromium"
  profile = "/path/to/a/chromium/profile/logged/in/to/thunderstore"
  port = 9224
A mod folder may have tstore.toml: categories = ["mods"], community, author, dll = "path.dll",
files = ["extra.txt"], check_code_version = true, and [wiki] package = "Author/Name", dir = "wiki".

A MOD FOLDER  manifest.json, icon.png (square, scaled to 256x256), README_STORE.md or README.md, CHANGELOG.md,
the DLL (newest bin/Release/**/<AssemblyName>.dll of the .csproj), and package/ (copied to the zip's root as it is:
models, data, or a loader's own layout such as BepInEx/plugins/...).

RELEASE
  tstore pack <folder>                                  check everything, write build/<Author>-<Name>-<x.y.z>.zip
  tstore release <folder> --confirm Author-Name-x.y.z   pack, publish, then download and compare file by file
  tstore publish <zip> --confirm Author-Name-x.y.z      publish a zip made before
  tstore verify Author/Name x.y.z <zip|folder>          what the site serves against what you meant
RULES
  A published version stays for good: publish only on the owner's word, and the confirm value must name it exactly.
  manifest.json and the version in the code (VERSION / PLUGIN_VERSION / MelonInfo / BepInPlugin) must agree.
  After publishing, check the download (release does it). The token never appears in any output.

READ   tstore info Author/Name [x.y.z] | tstore categories [--community c] | tstore wiki list Author/Name
       tstore whoami      who the configured browser is logged in as (the wiki and deprecating need it)
WIKI   tstore wiki push <folder|dir> [--package Author/Name]          shows what would change
       tstore wiki push ... --confirm Author-Name                   writes it (pages NN-*.md, title = first line "# ...",
                                                                    links between pages as (NN-file.md); read back after)
DEPRECATE  tstore deprecate Author/Name --confirm Author-Name [--undo]
Every command takes --json. tstore mcp serves the same over MCP (stdio).
"##;
