<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" alt="Database Diff logo" width="96">

# Database Diff

**See what changed between two database schemas, and get the DDL to apply it**

[![Release](https://img.shields.io/github/v/release/TeiNam/database-diff)](https://github.com/TeiNam/database-diff/releases/latest)
[![License: PolyForm Noncommercial or Internal Use](https://img.shields.io/badge/license-PolyForm%20Noncommercial%20%7C%20Internal%20Use-orange)](#license)
[![Platform: Docker, macOS on Apple Silicon, Windows x64](https://img.shields.io/badge/platform-Docker%20%7C%20macOS%20arm64%20%7C%20Windows%20x64-lightgrey)](#quick-start)

![Rust](https://img.shields.io/badge/Rust-1.100-000000?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-19.3-61DAFB?logo=react&logoColor=black)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB?logo=tauri&logoColor=white)
![MySQL](https://img.shields.io/badge/MySQL-8.0%20%7C%208.4-4479A1?logo=mysql&logoColor=white)
![PostgreSQL](https://img.shields.io/badge/PostgreSQL-13--18-4169E1?logo=postgresql&logoColor=white)

[![Buy Me A Coffee](https://img.shields.io/badge/Buy%20Me%20A%20Coffee-FFDD00?style=for-the-badge&logo=buy-me-a-coffee&logoColor=black)](https://buymeacoffee.com/teinam)

[Quick Start](#quick-start) · [Desktop app](#desktop-app) · [Supported databases](#supported-databases) · [Documentation](#documentation) · [Releases](https://github.com/TeiNam/database-diff/releases)

**English** · [한국어](README.ko.md) · [日本語](README.ja.md)

<img src="docs/assets/demo.gif" alt="Choosing versions v1 and v2 of a sample shop schema shows one added and three changed tables. The orders table opens as a side-by-side diff, then the DDL tab shows the ALTER statements for v1 to v2 and the ones that go back." width="800">

</div>

Database Diff keeps exported MySQL and PostgreSQL schemas as versions, compares any two of them, and writes the DDL that turns one into the other.
It is for DBAs and developers who need to know what really changed between two releases, or between staging and production, before touching a database.

## Why use it

- **See the change, not two dumps.** A summary lists the changed objects, and each one opens as a side-by-side, unified, or spreadsheet-like diff.
- **Get the way back too.** Every comparison gives you the DDL in both directions, so the rollback script is ready before you deploy.
- **Nothing runs behind your back.** The app shows DDL to copy or download and never executes it. What it cannot generate safely becomes a commented-out statement with the reason.
- **A rename stays a rename.** Confirm a suggested table or column rename and the DDL renames it instead of dropping it and adding a new one.
- **The DDL is tested on real servers.** CI runs generated DDL on MySQL 8.0 and 8.4 and on PostgreSQL 13, 17, and 18.
- **Share it with people who have no account.** Export a comparison as one HTML file that opens anywhere. In the app, admin, dba, and read-only viewer roles share one history.

> [!NOTE]
> The app's screens are in Korean only. Button names below are given in Korean with a translation.

## Quick Start

You need Docker. For a single PC, the [desktop app](#desktop-app) needs neither Docker nor an account.

**1. Start the server and create the first admin.** The second command asks for a password.

```bash
docker run -d --name database-diff -p 127.0.0.1:3000:3000 \
  -e COOKIE_SECURE=false -v database-diff-data:/data \
  ghcr.io/teinam/database-diff:latest
docker exec -it database-diff tdm-server create-admin admin
```

Open http://127.0.0.1:3000 and sign in as `admin`.

**2. Export a schema** with [td-export](https://github.com/TeiNam/rdbms-table-definer/releases). It asks for the password and anything else you left out, and writes `shop(db.example.com).sql`.

```bash
td-export --output sql --db-type mysql --endpoint db.example.com --user readonly --target-db shop
```

**3. Upload the file** with **업로드** (Upload). After the schema changes, export and upload it again. The app then compares the last two versions, and the **DDL** tab holds the script.

No database at hand? Upload the sample PostgreSQL files from [v1](testdata/pg/td-export-0.1.59/pg18/v1) and then [v2](testdata/pg/td-export-0.1.59/pg18/v2): the one named `public(…).sql` in each folder.

This setup is reachable from your own machine only. Before opening it to a network, put an HTTPS proxy in front as described in [Running the server](docs/server.md).

## Desktop app

The same app in its own window, with the data kept on your PC. Download it from the [latest release](https://github.com/TeiNam/database-diff/releases/latest):

| OS | File |
|---|---|
| macOS 13+ (Apple Silicon) | `ddm-desktop-X.Y.Z-macos-arm64.dmg` |
| Windows 10/11 (x64) | `ddm-desktop-X.Y.Z-windows-x64-setup.exe` |

The installers are not signed, so the OS warns on first launch. On macOS, choose **System Settings > Privacy & Security > Open Anyway**; on Windows, **More info > Run anyway**. You can also share the app with colleagues on a trusted network. See [Desktop app](docs/desktop.md) for both.

## How it works

<img src="docs/assets/workflow.en.svg" alt="Export the schema from your database with td-export and upload the .sql file. Database Diff saves it as a version, skipping duplicates, and compares any two versions. If a name changed, you confirm the rename; otherwise it is treated as drop and add. It generates DDL to apply and to roll back. You review the DDL, including manual-check notes, and run it yourself, then export again for the next version." width="800">

For MySQL you can also skip the second export: paste an ALTER script onto a stored version and the app works out the next one. See [Apply ALTER scripts](docs/apply-alter.md).

## Supported databases

| | MySQL 8.0, 8.4 | PostgreSQL 13–18 |
|---|---|---|
| Input | td-export 0.1.15+ `.sql`, or `.md` with some loss | td-export 0.1.54+ `.sql`; use 0.1.61+ to get DROP statements as SQL |
| Compared | tables, columns, indexes, keys, views, partitions, functions, procedures | the same, plus materialized views, sequences, types, extensions |
| Not compared | triggers, events | triggers, row-level security policies, privileges |
| ALTER scripts, AWS DMS mapping | yes | no |

A MySQL version cannot be compared with a PostgreSQL one. Upload only files you trust: definitions in the file go into the DDL as they are. The full list is in [What is compared, and the limits](docs/comparison.md).

## Documentation

All of these are in English and Korean, except the last one.

- [What is compared, and the limits](docs/comparison.md): input files, PostgreSQL details, manual-check cases
- [Apply ALTER scripts](docs/apply-alter.md): accepted statements and limits
- [Export and import Databases](docs/export-import.md): move data between installations in an encrypted file
- [Running the server](docs/server.md): Docker Compose, local build, backup, upgrades, roles
- [Server settings and API](crates/tdm-server/README.md): environment variables, reverse proxy, endpoints
- [Development](docs/development.md): project layout, tests, releases
- [Differences from the 0.1.x server](docs/server-0.2-differences.md) (Korean only)

## Contributing

Report bugs and suggest ideas in [Issues](https://github.com/TeiNam/database-diff/issues). To build or test the code, start with [Development](docs/development.md).

## License

Copyright (c) 2026 teinam. Choose the one license that fits your use:

- [PolyForm Noncommercial 1.0.0](LICENSE): any noncommercial purpose, including personal use, study, and use by schools, charities, and government institutions. You may share it on the same terms.
- [PolyForm Internal Use 1.0.0](LICENSE-INTERNAL-USE): your company's internal business operations, including changes you make for them. You may not distribute it.

Neither allows selling it or offering it to others as a paid product or service. For that, [contact the author](https://github.com/TeiNam).
