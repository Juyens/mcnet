# mcnet

mcnet describes a Minecraft server network in a Git repository and deploys
it. For each server, the repository says which files make it up (the
runtime and the plugins, pinned by SHA-256), which files are versioned in
Git and which are ignored, and which values are secrets kept out of Git as
`${VARIABLE}` placeholders. `mcnet deploy` builds only the requested
servers in production from that description.

This is the Rust version of mcnet. It is under development: the network
model and the formats are in place, and the commands arrive stage by stage.

## Install

```sh
cargo install --path crates/mcnet
```

## Example

```sh
mcnet version
mcnet version --json
```

## Commands

| Command | What it does |
|---|---|
| `version` | Shows the version and build information. |

Every command takes `--json` (one JSON report on stdout), `--quiet`,
`--verbose` and `--color auto|always|never`.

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
