# What is compared, and the limits

**English** · [한국어](comparison.ko.md) · [Back to README](../README.md)

The sections below describe MySQL unless they say otherwise. PostgreSQL has [its own section](#postgresql). The app only displays, copies, or downloads DDL; it never executes it.

## Features

- **Versioning**: upload definitions per Database (a physical engine instance) → Schema. An upload identical to the latest version does not create a new version.
- **Apply ALTER scripts**: paste or upload an ALTER script against a stored SQL version to create the next version without re-exporting (columns, indexes, foreign keys, table options, CREATE/DROP/RENAME TABLE, routines; results are verified against real MySQL 8.0/8.4 in CI). Scope and limits: [Apply ALTER scripts](apply-alter.md).
- **Comparison**: summary, per-object diff (SQL split/unified and a spreadsheet-like grid), and a tree that can filter to changed objects only.
- **HTML report**: export the current comparison (summary and object diff, in the selected view) as one self-contained HTML file. It opens without access to this tool and can be shared, archived, or printed (print to PDF from the browser).
- **DDL generation**: ALTER/CREATE/DROP for tables, columns, indexes, foreign keys, views, partitions, and stored functions/procedures, plus the reverse (rollback) direction. Renames are mapped in the UI; swaps and chains (a↔b, a→b→c, replacing a table with another) become one `RENAME TABLE` statement or `RENAME COLUMN` clauses in one ALTER, and manual renames saved for one direction are inverted for the reverse diff.
- **DB migration mapping**: upload an AWS DMS table-mapping JSON for an As-Is → To-Be Schema pair. The Migration (전환) tab shows table and column correspondence with a status for each, and the same mapping is applied as renames to the object diff and DDL. Manual rename mappings still win for the same object.
- **History**: version history, per-object change history, original file download.
- **Accounts**: admin / dba / viewer roles. Dark and light themes.

## Input files

| Item | Details |
|---|---|
| Supported versions | MySQL output of td-export 0.1.15 and later; the tests use output up to 0.1.52 (format is detected per file; MySQL output is unchanged from 0.1.30 to 0.1.36) |
| Completeness | Statements that drop objects, columns, or partitions because they are absent from TARGET are emitted as runnable SQL only when TARGET is a verifiably complete dump: td-export 0.1.30+ SQL (header and trailer) or a structurally complete MD. td-export 0.1.15 SQL has no trailer, so its end cannot be verified — those statements become manual-review comments (re-export with 0.1.30+ to get them as SQL) |
| Routines | MySQL stored functions and procedures in `.sql` output from td-export 0.1.52+ (`DELIMITER ;;` blocks). They are stored and compared like tables and views (DEFINER is ignored; SQL_MODE is compared). `.md` output has no routines, so routines are not compared when either version is `.md` (the UI says so). Triggers and events are out of scope — td-export does not export them yet |
| Formats | `.sql` (recommended, lossless), `.md` (partially lossy — flagged in the UI) |
| Name suggestion | `schema(host).sql` → Database `host`; `schema(host_port).sql` (0.1.30) → Database `host:port`. If a Database with the older `host_port` name already exists, that one is selected |
| DMS mapping | AWS DMS table-mapping JSON: `selection` include/exclude (`%` wildcard), `transformation` rename of schema/table/column, and `remove-column`. Other actions are listed as warnings and not applied. Up to 20,000 rules, 20MB |

See [rdbms-table-definer](https://github.com/TeiNam/rdbms-table-definer) for how to run td-export.

## PostgreSQL

PostgreSQL schemas are stored, compared, and turned into DDL like MySQL ones. The MySQL behavior and responses do not change. A Database is one PostgreSQL database (`endpoint:port/database`); its Schemas are that database's schemas.

| Item | Details |
|---|---|
| Export | td-export 0.1.54+ writes PostgreSQL `.sql` (one file per schema). PostgreSQL output from 0.1.37–0.1.53 is rejected with the reason (re-export with 0.1.54 or later). Older PostgreSQL output is not recognized as PostgreSQL and is read as a MySQL definition |
| Files accepted | The schema `.sql` only. A PostgreSQL `.md` (no CHECK, types, sequences, functions, partitions) and `.cross-schema-fk.sql` are rejected with the reason |
| Objects compared | Tables (partitioned, partitions, foreign tables), columns, constraints (PK, UNIQUE, CHECK, EXCLUDE, FK), indexes, comments, views, materialized views, functions, procedures, sequences, types (enum, domain, composite, range), extensions. DDL for the reverse direction and for table, column, and index renames is generated as for MySQL. CI runs the generated DDL on real PostgreSQL 13, 17, and 18 |
| Database and Schema | The dialect is set by the first upload to a Database and cannot change; uploading the other kind to it is rejected. A Schema name must equal the schema name in the file's `/* Database : x */` header, because definitions embed it. Suggested name: `schema(endpoint_port@database).sql` → Database `endpoint:port/database`. Comparison is only between versions of the same dialect and the same schema name |
| Completeness | Drop statements for objects absent from TARGET are runnable SQL only when TARGET ends with `/* PostgreSQL database dump complete */`, written by td-export 0.1.61 and later. td-export 0.1.54–0.1.60 do not write it, so with those releases the DROP of an absent object is always a `[수동 확인 필요]` (manual check needed) comment with a note to re-export; re-exporting with 0.1.61 or later turns it into SQL. A truncated dump is never treated as complete |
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
