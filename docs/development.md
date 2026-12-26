# Development

**English** · [한국어](development.ko.md) · [Back to README](../README.md)

## Project layout

| Package | Role |
|---|---|
| `packages/core` | Parser, printer, diff, DDL generator, ALTER apply: the Rust core built to WebAssembly and embedded, with TypeScript types and wrappers (zero runtime dependencies, used by the web app) — [README](../packages/core/README.md) |
| `crates/` | Rust core (`tdm-core`) and its WebAssembly binding (`tdm-core-wasm`); `npm run build:wasm` embeds it in `packages/core` |
| `crates/tdm-server` | Rust API server (axum + SQLite): auth, uploads, serves the built web app; calls `tdm-core` directly — [README](../crates/tdm-server/README.md) |
| `apps/web` | React UI (tree, GitHub-style diff, DDL, upload, history, accounts) |
| `apps/desktop` | Tauri desktop app: runs `tdm-server` and the web app in one window, with the tray and the data folder; its own Cargo workspace (`src-tauri`) — [Desktop app](desktop.md) |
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

Every pull request to `main` runs the typecheck, tests, build, and the MySQL and PostgreSQL DDL tests. Merging it computes the product version and puts two tags on that commit: `vX.Y.N` (server) and `desktop-vX.Y.N` (desktop app). Changes that only touch documentation (`*.md`, `docs/`), `LICENSE` or `.gitignore` do not create a version.

The `vX.Y.N` tag starts the `docker` workflow on GitHub Actions. It starts the `linux/amd64` image once to check that it becomes healthy, publishes a Docker image (`linux/amd64`, `linux/arm64`) with that version to GHCR, and then calls the `desktop` workflow. GitHub Releases are made only for the desktop app. To rebuild a version, run the workflow by hand (`workflow_dispatch`) and choose its tag.

`latest` only moves when the commit is still the head of `main`. The `X.Y` image tag only moves when the version is the highest `vX.Y.*` patch on the remote; the `X.Y.Z` and short-SHA tags are always pushed. If the `vX.Y.Z` tag on the remote points at another commit, the image job fails before pushing.

**Versioning**: `major.minor` comes from `apps/web/package.json`; the patch number is the latest `vX.Y.*` tag + 1 (starting at 0) — see `scripts/next-version.mjs`. To start a new minor/major line, change the version in `apps/web/package.json`. The version shown in the header and footer is the one injected at build time (`APP_VERSION`); local builds derive it from git tags (`scripts/local-version.mjs`): `0.1.2` on a tagged commit, `0.1.2-dev+3.44e9b27` when 3 commits past the tag (`.dirty` if there are uncommitted changes), and `<package.json version>-dev` when git or tags are unavailable (e.g. a local `docker compose` build). Pushing a `v*` tag manually (it must be `vX.Y.Z`) builds an image for that tag without creating a new version.

**Desktop app**: after the `docker` workflow publishes the image for a `v*` tag, it calls the `desktop` workflow with the same version, so every server version also gets a desktop release. The `desktop` workflow builds the web app once, runs `cargo fmt --check`, clippy and the tests of the desktop crate (the root workspace does not include it), and builds the macOS dmg on `macos-26` and the Windows installer on `windows-latest`. It uploads both files to the `desktop-vX.Y.Z` Release, which is marked as latest; a re-run replaces the files. You can also start it by hand (`workflow_dispatch`): on `main` it takes the version from the `vX.Y.Z` tag on that commit (it fails without one); on other branches or tags it builds version `0.0.0` and keeps the files as workflow artifacts only.
