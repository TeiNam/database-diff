# Running the server

**English** · [한국어](server.ko.md) · [Back to README](../README.md)

Docker, local builds, backup, upgrades, and roles.

## Run with Docker

```bash
docker compose -f docker/compose.yaml up -d --build      # http://127.0.0.1:3000 (this host only)
docker compose -f docker/compose.yaml exec -it app \
  tdm-server create-admin admin                           # first admin (password prompt)
```

The README's Quick Start runs the published image with `docker run`. This section builds the image from a clone of the repository and runs it with Compose.

- The image contains only the Rust server binary (`tdm-server`) and the built web app. It runs as uid/gid 1000, the same as the earlier Node.js image, so an existing `tdm-data` volume stays writable.
- Data (SQLite) is stored in `/data` on the `tdm-data` volume.
- Images are published to GHCR: `docker pull ghcr.io/teinam/database-diff:latest`. The repository was renamed, so images use this name from v0.2.2 on. The old name `ghcr.io/teinam/database-diff-manager` has been deleted: switch the image reference on servers that use it (the data volume stays the same).
- The compose file publishes the port on `127.0.0.1` only and sets `COOKIE_SECURE=false` for direct HTTP access from this host. To expose it on a LAN, put an HTTPS reverse proxy in front, remove `COOKIE_SECURE` (default `true`), and set `TRUST_PROXY` if needed.
- The browser runs the core as WebAssembly. The server's Content-Security-Policy allows that with `'wasm-unsafe-eval'` in `script-src`. If a proxy in front adds or replaces the policy without it, or the browser has WebAssembly turned off, the web app does not load.

## Run locally (Node.js 22.22+, Rust)

The server (`tdm-server`) and the core are written in Rust. The web app runs the core as WebAssembly (`@tdm/core`), and Node.js only builds and tests the web app. A local build needs:

- Rust, installed with [rustup](https://rustup.rs). The toolchain version is pinned in `rust-toolchain.toml`, and rustup installs it on first use (or run `rustup toolchain install` in the repository).
- wasm-bindgen-cli at the version pinned in `crates/tdm-core-wasm/Cargo.toml`: `cargo install wasm-bindgen-cli --version 0.2.130 --locked`

```bash
npm install
npm run build                                              # build the web app (apps/web/dist)
cargo run --release -p tdm-server -- create-admin admin    # first admin (enter the password in a terminal)
COOKIE_SECURE=false WEB_DIST=apps/web/dist cargo run --release -p tdm-server -- serve   # http://127.0.0.1:3000
```

Run these from the repository root. The data is stored there in `data/tdm.db` (`DATA_DIR`). A local install from 0.1.x keeps it in `apps/server/data`: set `DATA_DIR=apps/server/data` or move the folder.

The root scripts (`npm run build`, `npm test`, `npm run typecheck`, `npm run dev:web`) build the WebAssembly first (`npm run build:wasm`). Run `npm run build:wasm` yourself before a workspace script such as `npm test -w @tdm/core`.

Environment variables (`HOST`, `PORT`, `DATA_DIR`, `COOKIE_SECURE`, `WEB_DIST`, `TRUST_PROXY`) and the API list are in [crates/tdm-server/README.md](../crates/tdm-server/README.md).

## Backup

The data is a single SQLite file in WAL mode. While the server is running, recent commits may still live in `tdm.db-wal`, so **do not copy only the `.db` file** — the copy can miss data or be corrupted. Use the backup command instead; it writes a consistent snapshot with `VACUUM INTO` and is safe while the server runs.

```bash
# Docker
docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-$(date +%Y%m%d).db
docker compose -f docker/compose.yaml cp app:/data/backup-$(date +%Y%m%d).db .   # copy it out of the volume

# Started with docker run (Quick Start)
docker exec database-diff tdm-server backup /data/backup-$(date +%Y%m%d).db
docker cp database-diff:/data/backup-$(date +%Y%m%d).db .

# Local (from the repository root)
cargo run --release -p tdm-server -- backup ./backup-$(date +%Y%m%d).db
```

The command refuses to overwrite an existing file. The backup file is created owner-only (0600) because it holds password and session hashes. To restore, stop the server, replace `tdm.db` with the backup, and delete any leftover `tdm.db-wal`/`tdm.db-shm` files. The server refuses to start on a database created by a newer version (for example after rolling back to an older image) — restore a backup taken with that older version instead.

## Upgrading from 0.1.x

0.2 replaces the Node.js server with a Rust server (`tdm-server`). It opens the existing `tdm.db` and accounts as they are, and the API, cookies, stored data and `.tdm` files stay compatible, with one exception for stored DMS mapping sources (see the last item; checked against responses recorded from the 0.1.x server in `testdata/golden`). Take a backup before upgrading. What an operator may notice:

- **Local installs**: the server now runs from the repository root, so `DATA_DIR` defaults to `data/` there and `WEB_DIST=apps/web/dist` is needed (see Run locally). 0.1.x kept the data in `apps/server/data`.
- **Sign-in state is read strictly**: an account whose `disabled` value is anything but 0 counts as disabled, and a session whose expiry time cannot be read counts as expired and is deleted. Values the app writes are not affected; this only matters for a database edited by hand.
- **`TRUST_PROXY`**: legacy IPv4 forms that 0.1.x accepted in the list (`127.1`, octal `0177.0.0.1`) stop the server at startup. Write addresses in the usual dotted-decimal form.
- **Slow or malformed requests**: a client that has not finished its request headers within 72 s (on a keep-alive connection, counted from when it went idle) is disconnected without a response; 0.1.x answered 408. Oversized (431) and malformed (400) requests get an empty body instead of JSON.
- **Health check**: the image's `HEALTHCHECK` (`tdm-server healthcheck`) reads `PORT` the same way as the server, so values such as `" 80 "` no longer report unhealthy.
- **create-admin**: the command is `tdm-server create-admin <username>`, and the usage message says so. It works on Unix-like systems only. If the input ends at the password prompt, it prints `취소되었습니다` and exits with 1 (0.1.x exited silently with 0). If the prompt is ended by a signal from outside (`kill`), the terminal stays in raw mode: run `stty sane`. Ctrl-C at the prompt cancels and restores the terminal.
- **Stopping**: there is no 503 during shutdown. The server stops accepting connections, finishes the requests in progress and exits. A connection that does not finish, such as a client that stalled while sending its headers, keeps it running until Docker's stop timeout ends (10 s by default on Docker Engine, 3 s measured on Docker Desktop 29.10) and the container is killed; committed data is safe in the WAL.
- **Stored DMS mapping sources**: the 0.2 parser rejects an unpaired surrogate escape (e.g. `\ud800`), nesting deeper than 128, and an out-of-range number. 0.1.x stored such a source as it was received, and on 0.2 reading it fails with a 500: the pair's diff (`GET /api/diff`) and migration flow (`GET /api/migration-flow`) are blocked and the log records `JSON 형식이 아닙니다` at level 50 (`GET /api/migrations/:id/source` still returns 200). Find candidate rows with `SELECT migration_id FROM migration_mapping_sources WHERE source GLOB '*\[uU][dD][89a-fA-F][0-9a-fA-F][0-9a-fA-F]*';` (correctly paired escapes match too, so check each hit; the depth and big-number cases cannot be found this way and do not occur in real DMS files). To fix: download the source with `GET /api/migrations/:id/source`, correct it, delete the mapping and upload it again.

All differences, including edge cases with a damaged database or a hand-crafted file, are listed in [server-0.2-differences.md](server-0.2-differences.md) (Korean).

## Permissions

| Action | admin | dba | viewer |
|---|---|---|---|
| Browse, compare, copy/download DDL, export HTML report | ✓ | ✓ | ✓ |
| Save rename mappings (affects everyone's diff results) | ✓ | ✓ | — |
| Upload; apply ALTER scripts; create, edit, delete Databases; delete versions and Schemas | ✓ | ✓ | — |
| Export and import Databases | ✓ | ✓ | — |
| Upload or delete DMS migration mappings | ✓ | ✓ | — |
| Manage accounts | ✓ | — | — |

viewers are read-only: rename candidates are shown, but only a dba or admin can apply or remove them.

Deleting a Schema or Database requires typing its name, and removes every version and object history below it.
