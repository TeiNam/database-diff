# Database Diff

![TypeScript](https://img.shields.io/badge/TypeScript-7.0-blue.svg)
![Rust](https://img.shields.io/badge/Rust-1.100-orange.svg)
![WebAssembly](https://img.shields.io/badge/WebAssembly-wasm32-654FF0.svg)
![React](https://img.shields.io/badge/React-19.3-61DAFB.svg)
![axum](https://img.shields.io/badge/axum-0.8-000000.svg)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB.svg)
![SQLite](https://img.shields.io/badge/SQLite-3-003B57.svg)
![MySQL](https://img.shields.io/badge/MySQL-8.0%20%7C%208.4-4479A1.svg)
![PostgreSQL](https://img.shields.io/badge/PostgreSQL-13--18-4169E1.svg)
![Docker](https://img.shields.io/badge/Docker-Ready-2496ED.svg)
![GitHub Actions](https://img.shields.io/badge/GitHub%20Actions-CI/CD-2088FF.svg)
![License](https://img.shields.io/badge/License-PolyForm%20Noncommercial%20%7C%20Internal%20Use-orange.svg)

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20A%20Coffee-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/teinam)

English | [한국어](README.ko.md)

A team web tool for managing MySQL and PostgreSQL schema definitions exported with [td-export](https://github.com/TeiNam/table-define-exporter) (`.sql` / `.md`; PostgreSQL: `.sql` only) as versions. It shows what changed between two versions and generates the MySQL 8.0/8.4 or PostgreSQL DDL that produces the change. PostgreSQL support and its limits: [PostgreSQL](#postgresql). The sections below describe MySQL unless they say otherwise. The DDL is only displayed, copied, or downloaded — never executed against a database.

## Features

- **Versioning**: upload definitions per Database (a physical engine instance) → Schema. An upload identical to the latest version does not create a new version.
- **Apply ALTER scripts**: paste or upload an ALTER script against a stored SQL version to create the next version without re-exporting (columns, indexes, foreign keys, table options, CREATE/DROP/RENAME TABLE, routines; results are verified against real MySQL 8.0/8.4 in CI). Scope and limits: [Apply ALTER scripts](#apply-alter-scripts).
- **Comparison**: summary, per-object diff (SQL split/unified and a spreadsheet-like grid), and a tree that can filter to changed objects only.
- **HTML report**: export the current comparison (summary and object diff, in the selected view) as one self-contained HTML file. It opens without access to this tool and can be shared, archived, or printed (print to PDF from the browser).
- **DDL generation**: ALTER/CREATE/DROP for tables, columns, indexes, foreign keys, views, partitions, and stored functions/procedures, plus the reverse (rollback) direction. Renames are mapped in the UI; swaps and chains (a↔b, a→b→c, replacing a table with another) become one `RENAME TABLE` statement or `RENAME COLUMN` clauses in one ALTER, and manual renames saved for one direction are inverted for the reverse diff.
- **DB migration mapping**: upload an AWS DMS table-mapping JSON for an As-Is → To-Be Schema pair. The Migration (전환) tab shows table and column correspondence with a status for each, and the same mapping is applied as renames to the object diff and DDL. Manual rename mappings still win for the same object.
- **History**: version history, per-object change history, original file download.
- **Accounts**: admin / dba / viewer roles. Dark and light themes.

## Input files

| Item | Details |
|---|---|
| Supported versions | td-export 0.1.15 – 0.1.52, MySQL output (format is detected per file; MySQL output is unchanged from 0.1.30 to 0.1.36) |
| Completeness | Statements that drop objects, columns, or partitions because they are absent from TARGET are emitted as runnable SQL only when TARGET is a verifiably complete dump: td-export 0.1.30+ SQL (header and trailer) or a structurally complete MD. td-export 0.1.15 SQL has no trailer, so its end cannot be verified — those statements become manual-review comments (re-export with 0.1.30+ to get them as SQL) |
| Routines | MySQL stored functions and procedures in `.sql` output from td-export 0.1.52 (`DELIMITER ;;` blocks). They are stored and compared like tables and views (DEFINER is ignored; SQL_MODE is compared). `.md` output has no routines, so routines are not compared when either version is `.md` (the UI says so). Triggers and events are out of scope — td-export does not export them yet |
| Formats | `.sql` (recommended, lossless), `.md` (partially lossy — flagged in the UI) |
| Name suggestion | `schema(host).sql` → Database `host`; `schema(host_port).sql` (0.1.30) → Database `host:port`. If a Database with the older `host_port` name already exists, that one is selected |
| DMS mapping | AWS DMS table-mapping JSON: `selection` include/exclude (`%` wildcard), `transformation` rename of schema/table/column, and `remove-column`. Other actions are listed as warnings and not applied. Up to 20,000 rules, 20MB |

See [table-define-exporter](https://github.com/TeiNam/table-define-exporter) for how to run td-export.

## PostgreSQL

PostgreSQL schemas are stored, compared, and turned into DDL like MySQL ones. The MySQL behavior and responses do not change. A Database is one PostgreSQL database (`endpoint:port/database`); its Schemas are that database's schemas.

| Item | Details |
|---|---|
| Export | td-export 0.1.54+ writes PostgreSQL `.sql` (one file per schema). PostgreSQL output from 0.1.37–0.1.53 is rejected with the reason (re-export with 0.1.54 or later). Older PostgreSQL output is not recognized as PostgreSQL and is read as a MySQL definition |
| Files accepted | The schema `.sql` only. A PostgreSQL `.md` (no CHECK, types, sequences, functions, partitions) and `.cross-schema-fk.sql` are rejected with the reason |
| Objects compared | Tables (partitioned, partitions, foreign tables), columns, constraints (PK, UNIQUE, CHECK, EXCLUDE, FK), indexes, comments, views, materialized views, functions, procedures, sequences, types (enum, domain, composite, range), extensions. DDL for the reverse direction and for table, column, and index renames is generated as for MySQL. CI runs the generated DDL on real PostgreSQL 13, 17, and 18 |
| Database and Schema | The dialect is set by the first upload to a Database and cannot change; uploading the other kind to it is rejected. A Schema name must equal the schema name in the file's `/* Database : x */` header, because definitions embed it. Suggested name: `schema(endpoint_port@database).sql` → Database `endpoint:port/database`. Comparison is only between versions of the same dialect and the same schema name |
| Completeness | Drop statements for objects absent from TARGET are runnable SQL only when TARGET ends with `/* PostgreSQL database dump complete */`, written by a td-export release that writes the trailer. td-export 0.1.54–0.1.59 do not write it, so with those releases the DROP of an absent object is always a `[수동 확인 필요]` (manual check needed) comment with a note to re-export; re-exporting with a td-export release that writes the trailer turns it into SQL. A truncated dump is never treated as complete |
| Not compared | Foreign keys to another schema and defaults that use another schema's identity sequence (`.cross-schema-fk.sql`); column order (PostgreSQL cannot reorder columns, a new column is added at the end); what td-export does not output: triggers, RLS policies, privileges and OWNER, aggregates, operators, casts, UNLOGGED, storage parameters, TABLESPACE, INHERITS, sequence current values, extension VERSION, comments on non-relation objects. Dependencies across schemas are not checked: DDL that changes a column another schema's view uses stops with a PostgreSQL error |
| Manual check | Statements that cannot be generated safely stay as `[수동 확인 필요]` comments with the reason: removing or reordering enum values; changing a domain-based type, a composite attribute, or a range definition; serial ↔ identity; an identity column whose sequence name differs from BASE; partition key changes, switching between ordinary, partitioned, and foreign tables, and foreign table server or options changes (each of these also makes the table's other statements manual); changing an extension's schema, and dropping an extension (always manual); PG18 `NOT NULL … NO INHERIT` changes; turning an ordinary column into a generated one, or changing the type of a column a generated column uses; DROPs of absent objects when TARGET is not proven complete, and the statements that must be dropped and re-created with them (replacing a PK or UNIQUE key with one of another name, changing or dropping a column a dropped view reads); statements of a table whose table or column rename mapping was ignored because of a name conflict or a mapping conflict; statements containing text that cannot be run safely (a `\` outside quotes, several statements, a parenthesis or `BEGIN` left open so that psql does not see the statement end, control characters, a comma outside quotes or parentheses in an ALTER statement, USING in a type change, a sequence or identity option the generator does not write, such as RESTART, OWNED BY among options, or a non-integer value) and every statement tied to them |
| Notes on runnable SQL | A statement with non-ASCII text starts with `SET client_encoding = 'UTF8';` on its own line, ahead of the other heads, so psql in a client-only encoding such as UHC or SJIS splits it where the server does (the session stays in UTF8 afterwards). Run the script with `psql -v ON_ERROR_STOP=1 -f …`: in one transaction (`-1`) without ON_ERROR_STOP, an earlier error makes the head `SET` fail as well. Function and procedure statements are preceded by `SET check_function_bodies = false;`, and statements with a `\` inside `'…'` by `SET standard_conforming_strings = on;`. A type change gets no `USING` (a note says to add one when there is no automatic cast), and a note warns that reducing `numeric` scale or time precision rounds values. Adding a NOT NULL column without a DEFAULT fails when rows exist (noted). Dropping and re-creating a view or function resets its privileges (GRANT, EXECUTE) because td-export does not output them (noted). A materialized view is created and then refreshed by a separate `REFRESH MATERIALIZED VIEW` statement |
| Trusted input | The safety checks stop commands and clauses injected into a definition, but the dump's definitions themselves (constraints, expressions, views, function bodies) are applied as the TARGET definition. Upload only definition files from a source you trust, and read the DDL before you run it |
| MySQL only | Apply ALTER scripts and the DMS migration mapping and Migration tab. Comparing a MySQL version with a PostgreSQL version is not supported |

An upload that is rejected (the messages below, and the unsupported PostgreSQL files) is not an HTTP error: `POST /uploads` answers 200 with `{ status: 'error', message }` for that file. The server answers 400 for the rest.

Upload rejection messages:

- `이 Database 는 MySQL 입니다 — PostgreSQL 정의서는 다른 Database 에 올리세요` / `이 Database 는 PostgreSQL 입니다 — MySQL 정의서는 다른 Database 에 올리세요`
- `PostgreSQL 은 Schema 이름이 정의서의 스키마 이름({x})과 같아야 합니다`

400 errors:

- `MySQL 버전과 PostgreSQL 버전은 비교할 수 없습니다`
- `PostgreSQL 은 이름이 같은 스키마끼리만 비교합니다 ({a} ↔ {b})`
- `ALTER 적용은 MySQL 버전에서만 할 수 있습니다`
- `DMS 전환 매핑은 MySQL 스키마에서만 쓸 수 있습니다`

## Apply ALTER scripts

To make a few schema changes without applying them to a real database and re-exporting with td-export, apply an ALTER script to a stored version. An admin or dba opens a Schema's version history, clicks **Apply ALTER** (ALTER 적용), chooses a base version, and picks a `.sql` file or pastes the script. **Preview** (미리보기) shows the number of applied statements and the objects that change; if a statement fails, it shows a message with that statement's number, line, and reason instead. **Save** (저장) creates the next version, marked `ALTER 적용 (기준 vN)` in the history; the badge opens the script. The original-file download of that version is not the script but the td-export-format dump printed from the result, named after the uploaded script file (`alter.sql` for pasted text). Table, column, and index renames in the script are saved as rename mappings between the two versions.

The core (`tdm-core`) applies the script to the stored schema model on the server, following how MySQL 8.0/8.4 handles the same statements (type and default normalization, automatic index and constraint names, cascading changes). The server needs no MySQL, and the tool never executes DDL. The dialog also asks for the Schema's default character set and collation (`utf8mb4` / `utf8mb4_0900_ai_ci` at first, then the value of the last ALTER apply), because a dump does not record them and MySQL uses them for a `CREATE TABLE` without a character set and for functions that return strings.

| Item | Details |
|---|---|
| Statements | `ALTER TABLE` (columns, indexes, primary and foreign keys, table options, `RENAME`), `CREATE INDEX`, `DROP INDEX`, `CREATE`/`DROP`/`RENAME TABLE`, `CREATE`/`DROP FUNCTION` and `PROCEDURE`, `DROP VIEW`. `SET FOREIGN_KEY_CHECKS` and `SET SQL_MODE` take effect; a routine created without `SET SQL_MODE` gets the SQL mode most of the base version's routines were created with (the server's mode, as td-export records it per routine), or MySQL's default mode if none is recorded. `SET NAMES`, `SET CHARACTER SET`, and the `character_set_client`/`character_set_connection`/`character_set_results`/`collation_connection` variables are tracked as the session character set (UTF-8 at first, including save-and-restore through `@@` variables as in mysqldump and phpMyAdmin headers and footers); while it is not UTF-8 or not known, DDL containing non-ASCII characters (Korean names, comments, defaults) is rejected. Statements that do not change the schema are ignored: other session `SET`s that do not affect table definitions, server-scope `SET GLOBAL`/`SET PERSIST`, transaction control (`START TRANSACTION`, `BEGIN`, `COMMIT`, `ROLLBACK`), `LOCK`/`UNLOCK TABLES`, data statements (`INSERT`, `UPDATE`, `DELETE`, `REPLACE`, `TRUNCATE`), `GRANT`/`REVOKE`, comments, and a `USE` of the current Schema. Session variables that change later table definitions (`default_storage_engine` and others) and `SET SQL_MODE` with an expression value are rejected. Up to 1,000,000 characters per script |
| Base version | SQL-sourced versions only: an uploaded td-export `.sql`, or a version created by an earlier ALTER apply. `.md` versions are refused because their model is partial, and so are versions stored by an older parser (stale) — use a version re-uploaded from the same dump instead. A new version inherits its base version's completeness judgment (see Completeness above) instead of being judged again from the printed dump |
| InnoDB only | `CREATE TABLE` or `ALTER TABLE` with another `ENGINE`, and changes to a table that uses another engine, are rejected. `DROP TABLE` and `RENAME TABLE` are accepted |
| Out of scope | Any statement not listed under Statements is rejected, in particular `CREATE`/`ALTER VIEW` (`DROP VIEW` works), `CREATE TABLE … LIKE` and `CREATE TABLE … SELECT`, adding `CHECK` constraints, generated column definitions (`GENERATED ALWAYS AS`, `AS (…)`), expression defaults, partition clauses, `CONVERT TO CHARACTER SET` and table-level `CHARACTER SET`/`COLLATE`, type changes of foreign-key columns, triggers, events, names qualified with another Schema, default values that MySQL rewrites (non-standard date and time forms; `FLOAT`/`DOUBLE` values it rounds or prints in exponent form), and SQL modes that change how later statements are read (`ANSI`, `TRADITIONAL`, `REAL_AS_FLOAT`, `ANSI_QUOTES`). The tool does not guess: it rejects the statement with the reason and a hint to re-export with td-export |
| Table limits | MySQL's limits of 64 keys (error 1069) and 1,017 columns (error 1117) per table apply. A table with more than 64 foreign keys is rejected with the re-export hint: MySQL has no such limit, but the tool rechecks every foreign key of a table on each statement, so this bounds the work of one request |
| Foreign key auto indexes | A dump does not mark the index MySQL creates automatically for a foreign key, so the tool infers it from names. An index named like its foreign key counts as automatic (a hand-made `KEY f` next to `CONSTRAINT f` is misjudged this way), and other indexes count as user-created — including an index named after the first column of a foreign key named `<table>_ibfk_N`, so adding a composite index that starts with the foreign key column or renaming the foreign key works. Limit: if such an index was in fact created automatically by MySQL (a live schema built with foreign keys only), MySQL may drop or rename it in a statement that adds a key or foreign key on the same columns while this tool keeps it. The same applies to automatic indexes whose foreign key is already gone, and across derived versions: an automatic index created by one ALTER apply is judged by its name again in the next one |
| MySQL checks | Not every MySQL check is reproduced (key length and row size limits, for example), so a script this tool accepts can still be rejected by a real database. To keep results aligned with MySQL, 87 scenarios (86 on MySQL 8.0, where one 8.4-only scenario is skipped) run each script on real MySQL 8.0.46 and 8.4.11 and compare the outcome with this tool's, in CI and with `npm run test:mysql -w @tdm/core` |
| Save check | Before saving (and for a preview), the server reads the printed dump back and compares it with the applied result object by object. Objects the script did not touch are compared with the base version, so a base that already contains an unparsable object can still take ALTER scripts that leave that object alone. A mismatch is a defect in this tool, not in the script: the request is refused with the differing objects and the request ID, which is also logged on the server |

The design document lists the main rules and rejected statements: [docs/superpowers/specs/2026-10-13-alter-apply-design.md](docs/superpowers/specs/2026-10-13-alter-apply-design.md) (Korean).

## Export and import

Move Databases between two installations of this tool, for example from the operations server to a temporary installation at a project site, and back after the work. An admin or dba exports one or more Databases to a `.tdm` file (a SQLite file encrypted with a passphrase) and imports it on the other side. The [desktop app](#desktop-app) uses the same files.

| Item | Details |
|---|---|
| Export | Click **Export** (내보내기) on a Database row in Home and tick the Databases to include; if a chosen Database has mappings with another one, the dialog suggests **Export together** (함께 내보내기). Set a passphrase in **암호** and type it again in **암호 확인**. The **Export (n)** (내보내기 (n개)) button is enabled when at least one Database is ticked, the passphrase follows the rules below and both fields match; clicking it downloads the file. The file is named `{name}-{YYYYMMDD-HHmm}.tdm` for one Database and `tdm-{n}db-{YYYYMMDD-HHmm}.tdm` for several (server local time). It holds every Schema, version (source, model, completeness evidence, derivation info), object and revision, plus the rename and DMS migration mappings of the chosen Databases. A mapping to a Database outside the file is kept as a reference (Database uid, Database name, Schema name, version number or revision) |
| File passphrase | At least 8 characters, using only English letters (upper and lower case), digits and symbols; Korean and spaces are not allowed. The file is encrypted with AES-256-GCM, and the key is derived from the passphrase with scrypt. Send the passphrase by a different route than the file. If it is forgotten, the file cannot be opened |
| Not in the file | Sessions, password hashes (blank) and roles (all `viewer`). Only the usernames of uploaders are kept, for attribution. Accounts are not transferred: on import the uploader becomes the account with the same username (case-insensitive), or else the importing user. Upload times and version numbers are preserved |
| Same Database | A Database is recognized by an internal uid, assigned when it is created and kept through export and import (not shown in the UI). The same name with a different uid is a different Database |
| Steps | Click **Import Database** (Database 가져오기) above the Database list, choose a `.tdm` file with **Choose file** (파일 선택) and enter the passphrase set at export in **파일 암호**. The preview appears automatically once the file and a passphrase that follows the rules are both given (when you choose the file, or when you leave the passphrase field); it is a dry run that shows, per Database, what would be created, appended or deleted, the mappings that would be dropped, warnings and rejection reasons. A wrong passphrase shows **암호가 틀렸거나 파일이 손상되었습니다** instead of the preview. If you change the passphrase after the preview, **Import** (가져오기) stays disabled until the new preview arrives. **Import** sends the same file and passphrase again (the server keeps nothing between the two steps) and applies the whole file in one transaction; the dialog then shows **가져왔습니다** with a result per Database. If any Database is rejected or needs a new name, nothing is applied (409) |
| Create | No Database with the same uid exists. If a different Database already has the name, enter it in **새 이름** |
| Append | Default when the same uid exists (**Append**, 이어 붙이기). The server's Database keeps its name. Schemas are matched by name; a Schema missing on the server is copied whole. For an existing Schema, the version lists are compared by (version number, source SHA-256, model hash). If the server's list is the start of the file's, only the newer versions are appended. If the file's list is the start of the server's (behind or identical), the result is "already up to date", not an error. Otherwise the histories diverged and the Database is rejected — use overwrite. It is also rejected when the first version to append has a lower number than the server's next version number, so a version deleted on the server is not resurrected. Revisions with the same content are reused. Rename mappings are taken when a new version is involved or the server has none for that pair; if both have the pair with different content, the server's is kept with a warning. DMS mappings follow the same "start of the list" rule per (From Schema, To Schema) pair |
| Overwrite | Replaces the server's Database content with the file's. Choose **Overwrite** (덮어쓰기) and type the server's Database name in **확인할 이름**. The server's Database name is kept |
| Mapping reconnection | A counterpart inside the same file is connected directly; a counterpart outside is looked up on the server by (uid, Schema name, version number or revision). If it is not found, only that mapping is dropped and listed in the preview (not a rejection). On overwrite, mappings between the Database and other Databases on the server are kept and re-attached when the same Schema and version exist in the new content; the rest are listed as dropped |
| File checks | The file is first decrypted with the passphrase, and the checks run on the decrypted file. It must be this tool's (`PRAGMA application_id`), pass integrity and foreign-key checks and contain no views or triggers; stored hashes are recomputed. For a PostgreSQL Database, every version's object models must equal what the parser reads from that version's stored source; otherwise the whole file is rejected (**가져온 파일의 PostgreSQL 모델이 원문과 다릅니다 — 내보낸 그대로의 .tdm 을 쓰세요**). A file from an older app version is migrated on import; a file from a newer one is rejected (update the app). This release raises the schema to v11, so both installations need this version or later |
| Limits | 512MB per file; admin and dba only |

## Run with Docker

```bash
docker compose -f docker/compose.yaml up -d --build      # http://127.0.0.1:3000 (this host only)
docker compose -f docker/compose.yaml exec -it app \
  tdm-server create-admin admin                           # first admin (password prompt)
```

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

Environment variables (`HOST`, `PORT`, `DATA_DIR`, `COOKIE_SECURE`, `WEB_DIST`, `TRUST_PROXY`) and the API list are in [crates/tdm-server/README.md](crates/tdm-server/README.md).

## Desktop app

The desktop app runs the same server and web app on one PC, in its own window. It needs no Docker or Node.js, and you do not sign in: the window always opens as the local admin on `127.0.0.1`. The data stays on the PC (see [Data folder](#data-folder)). Colleagues on the same network can use it while you [turn the server on](#turning-the-server-on).

### Download and first launch

Download the installer from the `desktop-vX.Y.Z` release on [GitHub Releases](https://github.com/TeiNam/database-diff/releases). It is built from the same commit as the server version `vX.Y.Z` (Docker image) and is the latest release. The installers are not signed, so the OS warns on first launch.

| OS | File | First launch |
|---|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` | Open the dmg and drag **Database Diff** to Applications. macOS does not open it the first time: close the warning, open **System Settings > Privacy & Security** and click **Open Anyway** next to the message about Database Diff (the button stays for about an hour after the attempt). Or run `xattr -dr com.apple.quarantine "/Applications/Database Diff.app"` once |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` | SmartScreen shows **Windows protected your PC**: click **More info**, then **Run anyway**. On a PC with Smart App Control turned on, the installer is blocked and there is no per-app exception. It installs for the current user and needs no administrator rights |

The Windows app needs the Microsoft Edge WebView2 Runtime. Windows 11 and most up-to-date Windows 10 PCs already have it; otherwise the installer downloads it, which needs internet access. On a PC without internet access, first install the WebView2 **Evergreen Standalone Installer** (x64) from [developer.microsoft.com/microsoft-edge/webview2](https://developer.microsoft.com/microsoft-edge/webview2/).

### Turning the server on

Until you turn the server on, only this PC can reach the app. To share it on the network, click **서버** (Server) in the header, set the port (3000 by default) and click **켜기** (Turn on); the dialog then lists an address for each network interface. Others sign in with accounts you create under **계정 관리** (Manage accounts), which appears in the header only while the server is on. An admin account cannot be created there, and admin cannot sign in over the network.

> **Risk**: the server uses plain HTTP. Anyone on the same network can reach the sign-in screen, and sign-in passwords, session cookies, `.tdm` passphrases and DDL travel unencrypted, so others on the network can see them. Turn it on only on a network you trust.

- The app always starts with the server off. Turning it off, or quitting the app, closes the port and signs everyone out.
- While the server is on, closing the window keeps the app running in the menu bar (macOS) or the notification area (Windows), with **열기** (Open), **서버 끄기** (Turn server off) and **종료** (Quit). With the server off, closing the window quits the app; if no window is open, **서버 끄기** quits it too.
- Firewall: the first time the server is turned on, Windows Defender Firewall asks whether to allow the app. Allow it on private networks; this needs administrator rights, and a company policy can block it. macOS asks only when its firewall is turned on, and can ask again after an update. While the server is off the app listens on `127.0.0.1` only, so no prompt appears.

### Data folder

| OS | Folder |
|---|---|
| macOS | `~/Library/Application Support/io.github.teinam.database-diff-manager/` |
| Windows | `%LOCALAPPDATA%\io.github.teinam.database-diff-manager\` |

The folder holds the database (`tdm.db`), the settings (`desktop.json`: server port and local port) and the logs (`logs/`). To back up the data, quit the app, then copy `tdm.db` together with `tdm.db-wal` and `tdm.db-shm` if they exist: recent changes can still be in `tdm.db-wal`. The desktop app has no backup command.

If the app does not start, see `<data folder>/logs/tdm.<UTC date>.log`. Log file dates are in UTC: a new file starts each day at 00:00 UTC, and the last 7 files are kept.

On macOS, files you download in the app are saved to the Downloads folder without asking; if a file with the same name exists, a number such as ` (1)` is added to the name.

## Backup

The data is a single SQLite file in WAL mode. While the server is running, recent commits may still live in `tdm.db-wal`, so **do not copy only the `.db` file** — the copy can miss data or be corrupted. Use the backup command instead; it writes a consistent snapshot with `VACUUM INTO` and is safe while the server runs.

```bash
# Docker
docker compose -f docker/compose.yaml exec app tdm-server backup /data/backup-$(date +%Y%m%d).db
docker compose -f docker/compose.yaml cp app:/data/backup-$(date +%Y%m%d).db .   # copy it out of the volume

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

All differences, including edge cases with a damaged database or a hand-crafted file, are listed in [docs/server-0.2-differences.md](docs/server-0.2-differences.md) (Korean).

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

## Project layout

| Package | Role |
|---|---|
| `packages/core` | Parser, printer, diff, DDL generator, ALTER apply: the Rust core built to WebAssembly and embedded, with TypeScript types and wrappers (zero runtime dependencies, used by the web app) — [README](packages/core/README.md) |
| `crates/` | Rust core (`tdm-core`) and its WebAssembly binding (`tdm-core-wasm`); `npm run build:wasm` embeds it in `packages/core` |
| `crates/tdm-server` | Rust API server (axum + SQLite): auth, uploads, serves the built web app; calls `tdm-core` directly — [README](crates/tdm-server/README.md) |
| `apps/web` | React UI (tree, GitHub-style diff, DDL, upload, history, accounts) |
| `apps/desktop` | Tauri desktop app: runs `tdm-server` and the web app in one window, with the tray and the data folder; its own Cargo workspace (`src-tauri`) — [Desktop app](#desktop-app) |
| `docker/` | Dockerfile, compose.yaml |

## Development

```bash
COOKIE_SECURE=false cargo run -p tdm-server -- serve   # API (127.0.0.1:3000, HTTP dev cookies)
npm run dev:web      # Vite (http://localhost:5173, proxies /api to 3000)
npm test             # all workspace tests (Rust tests: cargo test below)
npm run typecheck
npm run build:wasm   # Rust core → WebAssembly (packages/core/wasm). The scripts above run it first; run it yourself before -w scripts
cargo test --workspace            # Rust tests: core, and the server with its golden comparisons against 0.1.x (CI also runs cargo fmt --check and cargo clippy)
npm run test:mysql -w @tdm/core   # applies generated DDL and ALTER-apply scripts on MySQL 8.0/8.4 containers (requires Docker)
                                  #   (override ports with MYSQL80_PORT / MYSQL84_PORT, default 33080 / 33084)
TD_EXPORT=/path/to/td-export npm run test:pg -w @tdm/core   # applies generated DDL on PostgreSQL 13/17/18 containers
                                  #   (requires Docker and the td-export 0.1.59 binary, via TD_EXPORT or PATH; skipped without PG_IT=1)
                                  #   (override ports with PG13_PORT / PG17_PORT / PG18_PORT, default 55613 / 55617 / 55618; bound to 127.0.0.1)
```

## CI

Every pull request to `main` runs typecheck, tests, the build and the MySQL/PostgreSQL DDL tests. On every push to `main` (a merged pull request), GitHub Actions skips those tests, because the ruleset only merges pull requests that passed them on an up-to-date branch, and computes the product version, starts the `linux/amd64` image once to check that it becomes healthy, publishes a Docker image (`linux/amd64`, `linux/arm64`) tagged with that version to GHCR, and finally creates the `vX.Y.N` tag (GitHub Releases are made only for the desktop app). Re-running a workflow for the same commit reuses that commit's tag, and `latest` only moves when the commit is still the head of `main`. The `X.Y` image tag only moves when the version is the highest `vX.Y.*` patch on the remote (`X.Y.Z` and the short-SHA tags are always pushed). If the `vX.Y.Z` tag already exists on another commit (another commit shipped that version before a failed job was re-run), the image and tag jobs fail before pushing; re-run the whole workflow so the version is recomputed. Pull requests to `main` and manual `workflow_dispatch` runs on other branches only run the tests; `main` is protected by a ruleset that requires a pull request, up to date with `main`, with the `test`, `test-mysql` and `test-postgres` checks passing. A manual `workflow_dispatch` on `main` runs the tests again before releasing. Pushes that only change documentation (`*.md`, `docs/`) do not trigger it.

**Versioning**: `major.minor` comes from `apps/web/package.json`; the patch number is the latest `vX.Y.*` tag + 1 (starting at 0) — see `scripts/next-version.mjs`. To start a new minor/major line, change the version in `apps/web/package.json`. The version shown in the header and footer is the one injected at build time (`APP_VERSION`); local builds derive it from git tags (`scripts/local-version.mjs`): `0.1.2` on a tagged commit, `0.1.2-dev+3.44e9b27` when 3 commits past the tag (`.dirty` if there are uncommitted changes), and `<package.json version>-dev` when git or tags are unavailable (e.g. a local `docker compose` build). Pushing a `v*` tag manually (it must be `vX.Y.Z`) builds an image for that tag without creating a new version.

**Desktop app**: after the `docker` workflow creates the server tag on `main` (or on a pushed `v*` tag), it calls the `desktop` workflow with the same version, so every server version also gets a desktop release. The `desktop` workflow builds the web app once, runs `cargo fmt --check`, clippy and the tests of the desktop crate (the root workspace does not include it), and builds the macOS dmg on `macos-26` and the Windows installer on `windows-latest`. It uploads both files to the `desktop-vX.Y.Z` Release, which is marked as latest; a re-run replaces the files. You can also start it by hand (`workflow_dispatch`): on `main` it takes the version from the `vX.Y.Z` tag on that commit (it fails without one); on other branches or tags it builds version `0.0.0` and keeps the files as workflow artifacts only.

---

Made by [TeiNam](https://github.com/TeiNam)

## License

Copyright (c) 2026 teinam. You may use this software under **either** of these licenses, whichever fits you:

- [PolyForm Noncommercial License 1.0.0](./LICENSE) — any **noncommercial** purpose: personal use, study, research, hobby projects, and use by charities, schools, public research organizations and government bodies. You may also share it for these purposes.
- [PolyForm Internal Use License 1.0.0](./LICENSE-INTERNAL-USE) — use and modification for the **internal business operations** of your company, such as a DBA team managing its own schemas. Redistribution is not allowed.

Selling the software, redistributing it commercially, or offering it to others as a paid product or hosted service is not permitted under either license. For other uses, contact the author ([GitHub](https://github.com/TeiNam)). The software comes with no warranty.
