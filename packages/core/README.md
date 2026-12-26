# @tdm/core

English | [한국어](README.ko.md)

A package that reads td-export dumps (`.sql`, `.md`) into a schema model, compares two versions, and generates the MySQL 8.0/8.4 DDL that turns BASE into TARGET. PostgreSQL dumps (`.sql`) go through the `pg*` functions below, with their own model and diff types. The implementation is the Rust core (`crates/tdm-core`), built to WebAssembly by `npm run build:wasm` and embedded in the package. The TypeScript side holds the types, constants, error classes, and wrappers that pass the arguments to it as JSON. It has no runtime dependencies and does not use `node:` modules, so it runs on both the server and in the browser; a browser that blocks WebAssembly (a Content-Security-Policy without `'wasm-unsafe-eval'`, or WebAssembly turned off) cannot load it. The app only displays the generated DDL and lets you copy it; it never executes it.

## Public API

| Function | Input → Output | Description |
|---|---|---|
| `parseSqlDump(text)` | SQL dump → `{ model, warnings }` | Parses the raw `SHOW CREATE` output. Only objects that fail to parse are kept as `parseError` and `rawDdl` |
| `parseMdDump(text)` | MD definition → `{ model, warnings }` | The format is lossy, so the result carries `fidelity: 'partial'` and an `unknown` list |
| `printTable(t)`, `printView(v)` | Model → DDL string | Prints back in `SHOW CREATE` format |
| `diffSchemas(base, target, renames?)` | Two models → `SchemaDiff` | Table and view changes, rename candidates, and renames that could not be applied (`ignoredRenames`) |
| `generateDdl(diff)` | `SchemaDiff` → `Statement[]` | Generates statements in a fixed order that accounts for FK and view dependencies |
| `renderDdl(stmts, partial?)` | `Statement[]` → string | Adds a header comment per object, `notes`, and the trailing `;` on each statement |
| `applyScript(base, script, { schemaName, defaults? })` | Model + ALTER script → `ApplyResult` | Applies the script to a copy of the model the way MySQL 8.0/8.4 would, and stops at the first statement it cannot apply (no partial result). Success is `{ ok: true, model, applied, renames, defaults }`: the new model, the statement count, the BASE → result renames, and the Schema defaults used. Failure is `{ ok: false, error }`, where `error` has `index` (1-based; 0 when no single statement is at fault), `line`, `statement` (first 500 characters), and `reason`. Use a model parsed from a SQL dump |
| `printSqlDump(model)` | Model → SQL dump string | Prints a td-export 0.1.52 format dump meant to read back into the same model with `parseSqlDump`. That round trip is a design property, not a guarantee: objects that did not round-trip in the source dump (unparsable ones, or ones kept with `rawDdl`) stay as they are, and the server compares the re-read model with the result before saving. Throws `ApplyFailure` for a model it cannot print safely (for example a Schema name containing `*/`) |
| `pgParseDump(text)` | PostgreSQL SQL dump → `{ model, warnings, … }` | Reads a td-export PostgreSQL `.sql` into a `PgSchemaModel` (`dialect: 'postgresql'`) |
| `pgPrintModel(model)` | `PgSchemaModel` → `Record<string, string>` | Prints every object once, keyed by `pgObjectKey(kind, name)` |
| `pgObjectKey(kind, name)` | kind + name → string | The key of an object in the `pgPrintModel` result (names are case-sensitive) |
| `pgDiffSchemas(base, target, renames?)` | Two PostgreSQL models → `PgSchemaDiff` | Changes per object kind (tables, views, routines, sequences, types, extensions), with `dialect: 'postgresql'` |
| `pgGenerateDdl(diff)` | `PgSchemaDiff` → `Statement[]` | Generates the PostgreSQL statements; render them with `renderDdl` |

In a parse warning (`ParseWarning`), `code` is `'parse-error'` (parsing failed) or `'round-trip'` (the re-printed output differs from the original), and `kind` is `'table'`, `'view'`, or, for PostgreSQL, `'sequence'`, `'type'`, or `'extension'`. `suggestTarget` also returns the file's `dialect`.

For `applyScript`, `schemaName` is the Schema being edited (names qualified with another Schema are rejected), and `defaults` is `{ charset?, collation? }`, the Schema's default character set and collation, which a dump does not record. Omitted values come from `MYSQL_DEFAULTS` (`utf8mb4` / `utf8mb4_0900_ai_ci`), and giving only one of the two derives the other. A statement outside the supported scope fails with a `reason` that ends with a hint to re-export with td-export; the scope is in the [design document](../../docs/superpowers/specs/2026-10-13-alter-apply-design.md) (Korean).

The fields of `Statement` are as follows.

- `object`, `kind`, `op`: the target object and the type of change
- `sql`: SQL without a trailing `;`
- `comment`: if `true`, the statement is a notice with no SQL to run. `sql` consists only of `-- ` comment lines
- `notes`: notes placed above the statement, such as attributes that could not be verified because the source is MD

```ts
import { diffSchemas, generateDdl, parseSqlDump, renderDdl } from '@tdm/core';

// Compare two dumps and build the DDL text to run
const base = parseSqlDump(baseText).model;
const target = parseSqlDump(targetText).model;
const diff = diffSchemas(base, target);
const sql = renderDdl(generateDdl(diff), diff.partial);
```

## fidelity and unknown

- A SQL dump has `fidelity: 'full'`. All attributes are compared.
- An MD dump has `fidelity: 'partial'`. Attributes that are absent from MD are listed in the per-object `unknown` list. Examples: character set and collation, defaults that appear only as blank cells in the legacy format, generated column expressions, the kind of a `[Normal]` index, CHECK, and partitions.
- The MD default value (Default column) format is detected per file. If the Columns table contains at least one `NULL` or `''` cell, the file is treated as td-export 0.1.15 or later (v2).
  - v2: `NULL` is a nullable column with no default (`DEFAULT NULL`; no DEFAULT clause for text/blob/geometry or auto_increment). A blank cell is NOT NULL with no default, and `''` is an empty-string default. The string default `'NULL'` cannot be distinguished from `DEFAULT NULL`.
  - legacy (0.1.14 or earlier): NULL, empty string, and no default all appear as blank cells, so unless the type is one that certainly has no default, `default` is set to `unknown`.
- td-export 0.1.46+ escapes `\` `` ` `` `*` `<` and the `(` of `](` in cells and index/FK lines. The parser detects this per file from the backslash runs, separately from index-format detection: only an odd run before `` ` `` `*` `<` counts as new-format evidence (a UNC default such as `'\\\\srv'` is not evidence). New-format files are unescaped before defaults are read as SQL literals; older files keep the previous reading. When neither format can be proven, quoted defaults containing a backslash are marked `unknown`. Table names may contain spaces (`Order Items`).
- The Extra cell is the information_schema `EXTRA` attributes followed by the generation expression; only the leading attribute tokens are read, so text inside the expression (`'invisible'`) is not taken as an attribute.
- The diff does not compare an attribute that is `unknown` on either side; it records it in `TableDiff.skipped`. For generated columns from MD, whether the column is generated and its storage (VIRTUAL/STORED) are still compared; only the expression is skipped.
- Rename mappings may swap or chain names (a↔b, a→b→c, log→log_2025 + log_new→log). Column renames go into one ALTER (MySQL applies them simultaneously); table renames are grouped into one `RENAME TABLE` statement (cycles via a `__tdm_tmp_n` name) whose `related` lists every table; the temporary name avoids every table and view name on both sides (`SchemaDiff.objectNames`). Foreign keys are compared after applying table and referenced-column renames to the BASE reference (InnoDB moves the reference on rename), and auto-named checks and foreign keys `<old>_chk_N` / `<old>_ibfk_N` follow a table rename to `<new>_…_N` (the FK DROP runs before the rename and uses the old name). Renames that still collide are reported as `이름 충돌`, and all statements of the affected tables (including every table of an entangled rename group and tables whose FK changes reference them) become manual-check statements.
- Indexes, foreign keys and checks that referenced a dropped BASE column are rebuilt even when a column of the same name arrives (`name` dropped + `full_name→name`), because MySQL drops or shrinks them with the column. A table whose FK is re-added pins the indexes starting with the dropped FK's columns with `RENAME INDEX x TO x` (an FK-generated index is otherwise renamed to the re-added FK's name).
- Partitions: a dropped LIST partition whose values survive in TARGET is merged with `REORGANIZE PARTITION` instead of `DROP PARTITION`; values that vanish get a `[데이터 확인]` note (MySQL silently deletes those rows). Leading RANGE drops (retention) also carry a `[데이터 확인]` note. When the last RANGE upper bound shrinks (`MAXVALUE` → finite), REORGANIZE fails (error 1520), so a manual-check statement is emitted. Named HASH/KEY partitions use `COALESCE PARTITION n` / `ADD PARTITION (…)`, or a full `PARTITION BY` redefinition.
- When generating DDL, `unknown` attributes of TARGET are filled in with the values of the paired BASE object. Attributes that cannot be filled in are listed in the `notes` of the corresponding statement. If valid SQL cannot be produced, as with a generated column expression, a manual-check statement (`comment: true`) with the SQL commented out is generated.

## Testing

Run `npm run build:wasm` from the repository root first: it builds the Rust core into `packages/core/wasm` and needs Rust and wasm-bindgen-cli (see [Running the server](../../docs/server.md)). The root `npm test` and `npm run typecheck` run it for you.

```bash
npm test -w @tdm/core        # unit and golden tests
npm run typecheck -w @tdm/core   # typecheck: whole package + src only (types: [], no node: imports)
npm run test:mysql -w @tdm/core  # verify base + generated DDL = target on real MySQL 8.0/8.4 containers
TD_EXPORT=/path/to/td-export npm run test:pg -w @tdm/core  # the same on PostgreSQL 13/17/18 containers
docker compose -f packages/core/docker-compose.test.yml down   # clean up containers
```

`test:mysql` uses `docker-compose.test.yml` to start `mysql:8.0` (port 33080) and `mysql:8.4` (port 33084), bound to `127.0.0.1` only. The root password is `test`, used for testing only. Pulling the images from Docker Hub requires `docker login`. If you cannot log in, pull the images from another registry and apply local tags.

```bash
docker pull public.ecr.aws/docker/library/mysql:8.0
docker tag public.ecr.aws/docker/library/mysql:8.0 mysql:8.0
docker pull public.ecr.aws/docker/library/mysql:8.4
docker tag public.ecr.aws/docker/library/mysql:8.4 mysql:8.4
```

`test:pg` starts `postgres` 13, 17, and 18 from the same compose file (ports 55613, 55617, 55618; override with `PG13_PORT`, `PG17_PORT`, `PG18_PORT`), bound to `127.0.0.1` only, password `test`. It needs Docker and the td-export 0.1.59 binary (the release the sample files and CI use): set `TD_EXPORT=/path/to/td-export`, or leave it unset to use `td-export` from `PATH`. A missing binary fails with a message that names `TD_EXPORT`. Without `PG_IT=1` the PostgreSQL tests are skipped, so `npm test -w @tdm/core` never needs Docker. The `docker compose … down` above removes these containers too.

Golden scenarios live in `test/fixtures/scenarios/<name>/` (base.sql, target.sql, expected.sql). Registering one in `SCENARIOS` in `test/helpers.ts` runs it in both the golden test and the real MySQL test. MD TARGET scenarios (`test/fixtures/scenarios-md/`) are not executable round trips, so register them separately in `MD_SCENARIOS`; they run only in the golden test.
