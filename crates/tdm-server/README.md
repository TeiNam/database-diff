# tdm-server

English | [한국어](README.ko.md)

An API server that manages td-export definition files (.sql/.md) as versions and provides the diff and DDL between any two versions. It is written in Rust (axum, bundled SQLite) and calls the Rust core (`tdm-core`) directly for parsing, diffing, and DDL generation. It replaced the Node.js server (`apps/server`) in 0.2; see [the differences from 0.1.x](../../docs/server-0.2-differences.md) (Korean).

## Running

```bash
# from the repository root
cargo run --release -p tdm-server -- create-admin admin             # first admin (password is entered at the prompt)
COOKIE_SECURE=false cargo run --release -p tdm-server -- serve      # http://127.0.0.1:3000 (API only; see WEB_DIST for the web app)
```

The binary `tdm-server` has four commands: `serve` (default), `create-admin <username>`, `backup <path>`, and `healthcheck` (used by the Docker image's `HEALTHCHECK`). `create-admin` reads the password from a terminal only and works on Unix-like systems only.

| Environment variable | Default | Description |
|---|---|---|
| `HOST` | `127.0.0.1` | Bind address |
| `PORT` | `3000` | Port |
| `DATA_DIR` | `./data` | Location of the SQLite file (`tdm.db`), relative to the working directory. The 0.1.x Node server ran in `apps/server`, so a local install from before 0.2 has its data in `apps/server/data`: set `DATA_DIR=apps/server/data` or move the folder |
| `COOKIE_SECURE` | `true` | Set to `false` only for plain-HTTP access (local development, or `docker/compose.yaml`, which binds to `127.0.0.1`). Keep `true` behind an HTTPS reverse proxy, which is the recommended way to expose the server on a LAN. If you access the server through an address other than localhost, the Secure cookie is not sent. When `false`, HSTS and `upgrade-insecure-requests` are also disabled |
| `WEB_DIST` | `<cwd>/../web/dist` | Location of the built web app (`apps/web/dist`). The default is the 0.1.x layout (the server ran in `apps/server`); when running from the repository root, set `WEB_DIST=apps/web/dist`. The Docker image sets it. After rebuilding the web app, restart the server for the change to take effect |
| `TRUST_PROXY` | `false` | Scope in which `X-Forwarded-For` is trusted behind a reverse proxy. `true`/`false`, or a comma-separated list of IPs/CIDRs (e.g. `10.0.0.0/8,127.0.0.1`). A hop count such as `1` is ignored: no proxy is trusted |

## Operations (reverse proxy)

Behind a reverse proxy such as nginx or ALB, the socket address of every request is the proxy IP, so the login rate limit (5 per minute) applies to all clients as a single bucket. A single attacker who repeatedly fails to log in can then lock every user out.

- Configure the proxy to append `X-Forwarded-For`, and tell the server which proxies to trust with `TRUST_PROXY`. Specify the proxy IP/CIDR list (e.g. `10.0.0.0/8`). Numeric values such as `1` are ignored (the server then trusts no proxy, as Fastify did), so every client would share the proxy IP.
- If the server is directly reachable without going through the proxy and you trust everything with `TRUST_PROXY=true`, a client can forge `X-Forwarded-For` to bypass the limit. Block access to the server port from anything other than the proxy.
- The login limit key is `IP:username` (username in lowercase), so other users behind the same NAT do not affect each other.

## Operations (backup and schema upgrades)

- **Backup**: `tdm-server backup <path>` (from the repository root: `cargo run --release -p tdm-server -- backup <path>`) writes a consistent snapshot with `VACUUM INTO`; it is safe while the server runs and refuses to overwrite an existing file. The file is created owner-only (0600). In Docker: `docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-YYYYMMDD.db`. Do not copy only `tdm.db` while the server runs — recent commits may still be in `tdm.db-wal`.
- **Schema upgrades**: migrations in `migrations/NNN_*.sql` (built into the binary) run at startup, tracked by `PRAGMA user_version`. A file whose first line is `-- foreign_keys: off` is run with foreign keys disabled (for table rebuilds) and checked with `PRAGMA foreign_key_check` before commit, followed by a `VACUUM`. Take a backup before upgrading.
- Migration 003 (schema v3) keeps user accounts (when two usernames differ only by case, the older one is kept), signs everyone out, and **clears uploaded data** (Databases, Schemas, versions, rename and DMS mappings) — upload the definition files again.
- Migration 004 rebuilds `objects` to allow MySQL routines (`function`, `procedure`, td-export 0.1.52+). All data is kept.
- Migration 005 adds `rename_mapping_sets`, which records the pairs whose manual renames were saved explicitly (including an empty list). Existing pairs with mappings are filled in.
- Migration 009 adds `schema_version_derivations` (base version and script of versions created by an ALTER script). To go back to an image older than 009, restore a backup taken before the upgrade, or stop the server and run `DROP TABLE schema_version_derivations; PRAGMA user_version = 8;` on the database first (versions created by ALTER scripts stay as ordinary SQL versions).
- If the database's `user_version` is newer than the latest migration the server knows (e.g. after rolling back to an older image), the server refuses to start. Restore a backup taken with that version.
- Connection settings: WAL, `synchronous=NORMAL`, `journal_size_limit=64MB`, `busy_timeout=5000`, `foreign_keys=ON`; `PRAGMA optimize` runs on shutdown.
- **Stopping**: on SIGTERM (`docker stop`) or SIGINT the server stops accepting connections and finishes the requests in progress. Connections not finished within Docker's stop timeout (10 s by default on Docker Engine, 3 s measured on Docker Desktop 29.10; the daemon option `default-stop-timeout` since Engine 29.7) are cut by SIGKILL, and a client that stalls while sending its headers holds the server for up to 72 s. Committed data is safe in the WAL and recovered at the next start. To give requests more time, set `stop_grace_period` in `docker/compose.yaml` or use `docker stop -t`.

## Operations (Database export and import)

- **Other requests wait**: building an export and applying an uploaded `.tdm` file hold the server's single database connection, so the server answers no other request until a large export or import finishes. Each import preview uploads and processes the whole file again (it applies everything and rolls back), and so does the final import.
- **Proxy body size**: the server accepts one `.tdm` file of up to 512 MB. Set the proxy's request body limit to at least that, plus a little for the multipart envelope (nginx: `client_max_body_size 520m;` — the default 1 MB rejects almost every file).
- **Proxy read timeout**: raise the proxy's response timeout (nginx: `proxy_read_timeout`, default 60 s) above the longest export or import. If the proxy gives up first, the user sees a 504 while the server keeps going and may still commit the import — check the Database tree before importing again.
- **Temp space**: an export writes a full copy of the app database to the OS temp directory before trimming it, and an import stores the upload there. Keep free space of at least the app database's size there. An import keeps the received encrypted file and the decrypted file together in the same temp directory, so it needs about twice the size of the file being imported (about 1 GB at the limit).
- **Leftover temp directories**: each request removes its `tdm-transfer-*` (export) or `tdm-import-*` (import) directory, but a crash or kill in the middle leaves it behind. A leftover `tdm-import-*` directory may still hold the decrypted plaintext, so remove leftover `tdm-*` directories in the OS temp directory while the server is stopped.

## API summary

All paths are under `/api`. Requests that change state must include the `X-Requested-With: tdm` header.

| Method | Path | Permission |
|---|---|---|
| POST | `/auth/login`, `/auth/logout` · GET `/auth/me` | — / logged in |
| GET·POST·PATCH | `/users[/:id]` | admin |
| GET | `/tree`, `/schemas/:id`, `/schemas/:id/versions` | logged in |
| POST·PATCH·DELETE | `/databases[/:id]` (`confirmName` required for deletion) | admin, dba |
| POST | `/databases/export` (JSON: `ids` (1 to 100), `passphrase`; returns the encrypted `.tdm` file as an attachment; 413 when the encrypted file would exceed the import limit; 503 when two key derivations are already running) | admin, dba |
| GET | `/databases/links` (pairs of Database ids linked by rename or DMS mappings: `[[a, b], …]`) | admin, dba |
| POST | `/databases/import/preview` (multipart: `files` (one `.tdm`) + `passphrase` + `choices` JSON `{ [uid]: { mode: 'create'\|'append'\|'overwrite', name?, confirmName? } }`; dry run, returns the import report; 503 when two key derivations are already running) | admin, dba |
| POST | `/databases/import` (same input; applies it; 409 with the report in `details` when any Database is rejected or needs a new name; 503 when two key derivations are already running) | admin, dba |
| DELETE | `/schemas/:id` (`confirmName` required; cascades to versions and object history) | admin, dba |
| POST | `/uploads` (multipart: `meta` JSON + `files`) | admin, dba |
| GET | `/versions/:id`, `/versions/:id/source` | logged in |
| DELETE | `/versions/:id` | admin, dba |
| POST | `/versions/:id/alter` (JSON: `script`, `filename?`, `note?`, `dryRun?`, `defaults?: { charset?, collation? }`, `expectedBase?: { schemaId, versionNo, modelHash, uploadedAt, databaseName, schemaName, latestVersionNo }`, `allowHistoricalBase?` — applies an ALTER script to a SQL-sourced version and saves the result as a new version. `dryRun` returns the change list and `base` (same shape as `expectedBase`: the base version's fingerprint and the Schema's latest SQL version number at preview time) without saving. Saving requires `expectedBase` (400 otherwise): send back the preview's `base`. It returns 409 and saves nothing if the base version was deleted and replaced since the preview (row IDs, and Schema IDs after deleting a whole Schema, can be reused), or if the base is not the Schema's latest SQL version at save time (`details.latestVersion: { id, versionNo }`), unless `allowHistoricalBase: true` states that the user deliberately chose an older base. The version numbers are not used to guess that intent: `latestVersionNo` only lets the client notice a newer version at preview time. A result equal to the latest version, such as a retried save, still returns `duplicate`. On `dryRun`, only the fingerprint in a given `expectedBase` is checked. A routine created without `SET SQL_MODE` gets the most common SQL mode of the base version's routines, or MySQL's default mode if none is recorded) | admin, dba |
| GET | `/versions/:id/derivation` (base version and script of a version created by an ALTER script) | logged in |
| GET | `/diff?base=&target=` | logged in |
| PUT | `/diff/renames` | admin, dba |
| GET | `/objects/:id/history` | logged in |
| POST | `/migrations` (JSON: `fromSchemaId`, `toSchemaId`, `filename`, `source`, `note?`; returns parse warnings) · DELETE `/migrations/:id` | admin, dba |
| GET | `/migrations?from=&to=`, `/migrations/:id/source`, `/migration-flow?base=&target=` | logged in |

Roles: `admin` (everything, including account management), `dba` (every data change), `viewer` (read-only). `PUT /diff/renames` (saves rename mappings) requires admin or dba. Every route checks login and role before the body is parsed, so an anonymous request gets 401 and a viewer gets 403 without the body (JSON or multipart upload) being read. Saving renames for the same version on both sides returns 400.

A migration mapping belongs to a Schema pair (As-Is → To-Be). Uploading again for the same pair adds a revision, and the latest revision is applied automatically whenever the BASE version belongs to the From Schema and the TARGET version to the To Schema. When BASE and TARGET are the other way round, the reverse pair's DMS mapping and manual renames are inverted so the revert DDL also uses RENAME (manual renames for a pair take precedence; if the pair was never saved — saving an empty list counts — the renames saved for the reverse pair are inverted and returned with `reversed: true`; the table of a column/index rename is mapped through the inverted manual table renames, then the DMS table renames; only renames actually applied by the reverse pair's diff are inverted). When a manual table rename overrides a DMS table rename, the DMS column/index renames move to the final table correspondence. The Migration table is built only for the forward pair. Renames in `GET /diff` carry `source: 'dms' | 'manual'`. `PUT /diff/renames` saves manual renames only: entries identical to a DMS-derived rename are dropped on the server before the 500-entry limit is applied, and a save where two mappings (at least one manual) go to the same name is rejected with 400.

### PostgreSQL

- JSON responses carry `"dialect": "postgresql"` only for PostgreSQL: on the Database objects of `GET /tree`, on `VersionMeta`, and on `diff`, `baseModel`, and `targetModel` of `GET /diff`. MySQL responses have no `dialect` key and are unchanged.
- The dialect of a Database is decided by its first upload and cannot be changed (`PATCH /databases/:id` does not accept it). `POST /databases` takes an optional `dialect` (`mysql` by default): a Database created through the API without it is MySQL, so a PostgreSQL upload to it is rejected. `.tdm` export and import carry the dialect; a `.tdm` file exported before PostgreSQL support is imported as MySQL.
- Upload rejections are not an HTTP error: `POST /uploads` answers 200 with `{ status: 'error', message }` per file. The messages are:
  - `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요` / `이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요`; `PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({x})과 같아야 합니다`; rejected PostgreSQL files (`.md`, `.cross-schema-fk.sql`, td-export 0.1.53 or earlier).
- New 400 responses:
  - `GET /diff` and `PUT /diff/renames`: `MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다`; `PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({a} ↔ {b})`.
  - `POST /versions/:id/alter` and `GET /versions/:id/alter-defaults`: `ALTER 적용은 MySQL 버전에서만 할 수 있습니다`.
  - `POST /migrations` and `GET /migration-flow?base=&target=`: `DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다`.
- A PostgreSQL TARGET without the `/* PostgreSQL database dump complete */` trailer is not complete: drop statements for absent objects are returned as `[수동 확인 필요]` comments.

## Testing

```bash
cargo test -p tdm-server        # includes the golden comparisons with the 0.1.x Node server (testdata/golden)
cargo clippy -p tdm-server --all-targets -- -D warnings
```
