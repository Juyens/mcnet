# mcnet

mcnet describes a Minecraft server network in a Git repository and deploys
it. For each server, the repository says which files make it up (the
runtime and the plugins, pinned by SHA-256), which files are versioned in
Git and which are ignored, and which values are secrets kept out of Git as
`${VARIABLE}` placeholders. `mcnet deploy` builds only the requested
servers in production from that description.

This is the Rust version of mcnet. It is under development: the network,
its servers, their plugins, their rules, running a server with its secrets
and keeping jars in a bucket work; deploying arrives in later stages.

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
| `check [--write]` | Checks access to the jar bucket, writing a test object with `--write`. |
| `upload` | Uploads the pinned jars the bucket does not have. |
| `fetch` | Puts missing or changed pinned files in place, from this machine, the bucket or their `url`. |
| `prune` | Deletes from the bucket the jars no server pins, after confirmation. |
| `deploy <folder or git-url>` | Builds servers for production in `--to <folder>`: git files, pinned jars and real secret values. |
| `validate [--bucket]` | Checks the network without changing it; `--bucket` also requires every jar to be in the bucket. |
| `version` | Shows the version and build information. |

Every command takes `--json` (one JSON report on stdout), `--quiet`,
`--verbose`, `--color auto|always|never`, `--network <folder>` (the network,
searched upwards from the current folder by default) and `--env <file>`.
Commands that write take `--dry-run`. Commands that work on servers take
`--server <name>` or `--all`.

## Modrinth

`plugin add` and `plugin update` also take a Modrinth project in place of a
file, with the server's loader:

```sh
mcnet plugin add modrinth:luckperms@5.5.95 --loader paper --server old-survival
```

Without `@<version>` they take the newest release for the server's Minecraft
version. A local jar that Modrinth knows gets its public `url` pinned too.

## Deploy

```sh
mcnet deploy git@github.com:owner/network.git --server survival --to /srv/minecraft --env /srv/minecraft/.env
```

Each server becomes `<to>/<server>/` with the files its rules send to Git,
its pinned jars (from the bucket or their `url`, checked by hash) and its
secrets filled in from `--env` and the environment. A url is cloned with the
system Git, using its own authentication; never put a token in the url.
Nothing is written unless every jar and every value is there. A folder with
content needs `--overwrite`, which writes over it and deletes nothing: only a
pinned plugin's other jars move to `plugins/.old/`.

## Bucket

Optional, only for jars, any S3-compatible service such as Cloudflare R2.
Put these variables in the `.env`; jars are stored as `jars/<sha256>.jar`.

```sh
MCNET_BUCKET_ENDPOINT=https://<account-id>.r2.cloudflarestorage.com
MCNET_BUCKET_NAME=my-jars
MCNET_BUCKET_ACCESS_KEY_ID=
MCNET_BUCKET_SECRET_ACCESS_KEY=
MCNET_BUCKET_REGION=    # optional, "auto" by default
```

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
