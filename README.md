# mcnet

mcnet describes a Minecraft server network in a Git repository and deploys
it. For each server, the repository says which files make it up (the
runtime and the plugins, pinned by SHA-256), which files are versioned in
Git and which are ignored, and which values are secrets kept out of Git as
`${VARIABLE}` placeholders. `mcnet deploy` builds only the requested
servers in production from that description.

This is the Rust version of mcnet. It is under development: the network,
its servers, their plugins, their rules and running a server with its
secrets work; deploying arrives in later stages.

## Install

```sh
cargo install --path crates/mcnet
```

## Example

```sh
mcnet init my-network
cd my-network
mcnet server import ../old-survival --runtime paper.jar
mcnet plugin add ~/Downloads/LuckPerms-Bukkit-5.5.95.jar --server old-survival
mcnet rules explain plugins/LuckPerms/config.yml --server old-survival
mcnet validate
mcnet run --server old-survival -- ./start.sh
```

## Commands

| Command | What it does |
|---|---|
| `init [folder]` | Creates the folders and files of a new network. |
| `server add <name>` | Creates a server with its runtime pinned and empty rules. |
| `server import <folder>` | Copies an existing server folder in and pins its jars. |
| `server remove <name>` | Deletes a server and its manifests, after confirmation. |
| `plugin add <jar>` | Pins a plugin jar and creates its empty manifest. |
| `plugin update <jar>` | Replaces a plugin's jar; its manifest stays. |
| `plugin remove <name>` | Removes a plugin and the files its rules own, after confirmation. |
| `rules sync` | Regenerates each server's `.gitignore` from its rules. |
| `rules explain <path>` | Says which rule decides a file and why. |
| `run --server <name> -- <command>` | Writes the secret values from the `.env`, runs the command in the server's `files/` folder and puts the `${VARIABLE}` placeholders back when it ends. |
| `validate` | Checks the network without changing it. |
| `version` | Shows the version and build information. |

Every command takes `--json` (one JSON report on stdout), `--quiet`,
`--verbose`, `--color auto|always|never`, `--network <folder>` (the network,
searched upwards from the current folder by default) and `--env <file>`.
Commands that write take `--dry-run`. Commands that work on servers take
`--server <name>` or `--all`.

## Layout

- `crates/mcnet-core`: the library with the model, the rules and the
  operations. It never prints; operations return a report.
- `crates/mcnet`: the `mcnet` command line.
- `crates/mcnet-core/schema`: the JSON schemas of `server.json` and the
  manifests, generated from the model. Run the tests with
  `MCNET_UPDATE_SCHEMAS=1` after changing the model.

## Documentation

The documentation site lives in
[Juyens/mcnet-rust-docs](https://github.com/Juyens/mcnet-rust-docs).
