# mcnet

mcnet describes a Minecraft server network in a Git repository: which files
make up each server, pinned by SHA-256, which of them are versioned, and
which values are secrets kept out of Git. It runs a server locally with its
secrets filled in, and builds the servers you ask for in production from
that description.

## Install

From a clone of this repository, with a current stable Rust and a C compiler:

```sh
cargo install --path crates/mcnet --locked
```

Or download `mcnet-x86_64-linux` or `mcnet-x86_64-windows.exe` from the
[releases](https://github.com/Juyens/mcnet/releases), rename it to
`mcnet` (`mcnet.exe` on Windows) and put it in your `PATH`. On Linux, make it
executable with `chmod +x mcnet`. From then on, `mcnet upgrade` installs newer
releases.

## Example

```sh
mcnet init my-network; cd my-network
mcnet server import ../old-survival --minecraft 26.3 --runtime paper.jar
mcnet validate   # then add rules in manifests/ and run: mcnet rules sync
mcnet run --server old-survival -- java -jar paper.jar nogui
mcnet deploy . --server old-survival --to /srv/minecraft
```

## Commands

| Command | What it does |
|---|---|
| `init [folder]` | Creates the folders and files of a new network. |
| `server list` | Lists the servers with their version, loader and number of plugins. |
| `server add <name>` | Creates a server, or a proxy with `--proxy`. `--runtime papermc:paper` downloads its jar. |
| `server import <folder>` | Copies an existing server folder in and pins its jars. |
| `server update <name>` | Changes the server jar, the Minecraft version or the loader. |
| `server remove <name>` | Deletes a server and its manifests, after confirmation. |
| `plugin list` | Lists the plugins with their version and where they are downloaded from. |
| `plugin add <jar>` | Pins a plugin jar, from a file or Modrinth, with an empty manifest. |
| `plugin update <jar>` | Replaces a plugin's jar; its manifest stays. |
| `plugin remove <name>` | Removes a plugin and the files its rules own, after confirmation. |
| `rules sync` | Regenerates each server's `.gitignore` from its rules. |
| `rules explain <path>` | Says which rule decides a file and why. |
| `run` | Brings a server up to date as `fetch` does and runs it with its secrets filled in, then puts the placeholders back. |
| `upload` | Uploads the pinned jars without a url and the files of `bucket` rules. |
| `upload plugins` | Uploads only the jars; with `--all`, also those with a url. |
| `upload world <name>` | Uploads a world of `world.rules.json` as a zip, with the server stopped. |
| `fetch` | Puts in place the pinned files, bucket files and worlds that are missing or out of date. |
| `bucket list [folder]` | Shows what the bucket holds, with each folder of files in one line. |
| `bucket status` | Shows the bucket, whether it can be read, written and cleaned up, and what the network does not use. |
| `bucket prune` | Deletes from the bucket what no server uses, after confirmation. |
| `world install <name>` | Replaces a world of a stopped server with the uploaded one, and keeps the previous one. |
| `deploy <folder or git-url>` | Builds servers for production in `--to <folder>`. |
| `validate` | Checks the network without changing it: rules, sources of jars, jars and Git. |
| `upgrade` | Replaces mcnet itself with the latest release. |
| `version` | Shows the version and build information. |

## Documentation

Guides and the full reference are at https://juyens.github.io/mcnet-docs/
(source in [Juyens/mcnet-docs](https://github.com/Juyens/mcnet-docs)).

## Development

`crates/mcnet-core` is the library, which never prints, and `crates/mcnet` is
the command line. The JSON schemas in `crates/mcnet-core/schema` are generated
from the model: run the tests with `MCNET_UPDATE_SCHEMAS=1` after changing it.

## License

MIT, see [LICENSE](LICENSE).
