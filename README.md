# tstore

Thunderstore from the command line, and the same over MCP: pack a mod folder, publish it, check that the site serves
exactly what you meant, read packages and categories, write a package's wiki, deprecate. Any community, any game.

```sh
cargo install --path . --root ~/.local     # puts tstore in ~/.local/bin
tstore guide                               # setup, a mod folder, the release steps and the rules
```

| Command | Does |
|---|---|
| `tstore pack [folder]` | checks manifest.json, the code's version, the icon (scaled to 256), README, the DLL, `package/`; writes the zip |
| `tstore release [folder] --confirm Author-Name-x.y.z` | pack, publish, download what the site serves and compare it file by file |
| `tstore publish <zip> --confirm Author-Name-x.y.z` | publish a zip made before |
| `tstore verify Author/Name x.y.z <zip or folder>` | the site's files against yours, by SHA-256 |
| `tstore info Author/Name [x.y.z]`, `tstore categories` | read the site |
| `tstore wiki list Author/Name`, `tstore wiki push [folder] [--confirm Author-Name]` | a wiki from NN-*.md pages; without `--confirm` it shows what would change |
| `tstore deprecate Author/Name --confirm Author-Name [--undo]` | deprecate |
| `tstore whoami` | who the configured browser is logged in as |
| `tstore mcp` | the same as MCP tools over stdio |

Every command takes `--json`. Anything that writes to the site asks for `--confirm` with the package's exact name:
a published version stays for good.

Settings: `~/.config/tstore/config.toml` (author, community, token file, and a logged-in Chromium for the wiki and
deprecating: the site allows those to a person, not to the publishing token), and an optional `tstore.toml` in a mod
folder (categories, community, dll, extra files, `[wiki]`). The token is read from `THUNDERSTORE_TOKEN` or a file and
never printed; the browser's session never leaves the browser.
