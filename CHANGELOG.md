# Changelog

## 2.1.0 — 2026-12-21

The “package workshop, complete” release: guided updates, a built-in template and patch editor, and a real quality/testing toolkit — all still running the official Void Linux tools.

### Highlights

- **Guided update wizard** (`U`, `:update wizard [pkg]`, or palette): discovers new versions from the GitHub API, `xbps-src update-check` and manual input; shows a full preview (new version, `revision=1`, rewritten distfiles with `${version}`/`URL>filename` handling, fresh checksums); downloads distfiles in the background and computes SHA-256 hashes (including `@` content checksums and multi-file checksums); applies changes with a backup under `hostdir/voidforge/backups`, preserving comments and functions; then runs `xlint`, static validation, `xbps-src fetch`, `extract` and `patch` (with the persisted build flags) and starts a `-Q pkg` build.
- **Wizard recovery**: a failed stage opens Diagnostics with the real findings and log line numbers; `u` restores the backup; `c` commits with the standard `pkgname: update to x.y.z` message; `p` re-prepares; `r`/`Ctrl+R` runs discovery again.
- **Built-in editor** (`E`, `:template studio [pkg]`, or palette): raw text buffer with live validation, undo/redo (`Ctrl+Z`/`Ctrl+Y`), search (`Ctrl+F`), cursor navigation and save (`Ctrl+S`/`F5`, automatic backup of the previous version); form mode for common template fields (version, revision, `short_desc`, maintainer, license, homepage, distfiles, checksum, depends*, `build_style`, options and more); snippet palette for subpackages, hooks, alternatives, `shlib_provides`, `provides`, `replaces` and options; patch editing with context-aware snippets (`F2` cycles Raw → Form → Snippets for templates, Raw → Snippets for patches).
- **Quality and testing toolkit** (`l` on a template, `:lint [staged] [pkg]`): runs `xlint` (working tree or `:pkg` git-index-staged template) and maps every finding to its line number on Diagnostics together with automatic static checks of common template issues.
- **Persisted build flags** (`:flags`, palette): `-Q`, `-K`, `-f`, `-g`, `-o <option>`, `-m <masterdir>`, `-a <arch>`, `-t`, `-r <repo>` stored as JSON in settings and passed to every real `xbps-src` run before the target. `:flags clear` resets them.
- **xbps query and inspection** (`:xbps …`): `show`, `show-files`, `show-options`, `show-deps`, `show-makedepends`, `show-shlib-provides`, `show-shlib-requires`, `show-avail`, `consistency-check`, `inspect [pkg|file.xbps]` (decompresses the zstd `.xbps` archive and reports metadata), and `install-test [pkg]` (a local install simulation in an isolated sandbox, cleaned up afterwards).
- **New palette entries** for the wizard, built-in editor, `xlint`, build flags, `xbps` queries and inspection.

### Quality gate

- 99 unit tests and 7 integration tests pass, covering the wizard rewrite/preview/checksum/apply/restore flow, stage ordering with flags and validation errors stopping before fetch, built-in editor buffers/snippets/search/save, xlint finding mapping, inspect report parsing, flags persistence, overlay key handling and rendering at multiple terminal sizes.

## 2.0.0 — 2026-12-19

The “simpler and more magical” release: every known 1.x bug fixed, rough edges removed, and a complete guide built into the application.

### Highlights

- **Complete in-app guide**: press `F1` or `?` anywhere for a scrollable guide covering all 10 screens, keys, mouse actions, commands, workflows, logs and settings.
- **Running version visible**: shown in the window header, Dashboard, Settings, Help and via `voidforge --version` (`-V`, `version`).
- **CLI flags**: `voidforge --help` (`-h`, `help`) prints usage; unknown arguments exit with status 2 and a clear message.
- **Always-current launcher**: installation docs now recommend linking `~/.local/bin/voidforge` to `target/release/voidforge`, so rebuilding immediately updates the `voidforge` command.
- **Build defaults**: the selected build phase defaults to `pkg`; pressing `b` builds the package instead of running `bootstrap`.
- **Visible action buttons**: **Edit template** / **Validate template** on Template and **Apply patch** / **Revert patch** on Patches are rendered and clickable.
- **Easier settings**: `:theme` toggles (also `:theme toggle` and `t` on Settings), `:confirm [on|off]`, `:check-installed [on|off]`, `:settings`, and palette entries for all of them. `:confirm off` bypasses confirmation dialogs.
- **Editor priority**: saved setting → `$EDITOR` → `micro`, ignoring empty values; `e` edits templates and patches.
- **Help overlay**: `F1` opens and closes the guide; scrolling with arrows, `j/k`, `PgUp/PgDn`, `Home/End`.

### Bug fixes

- **Distfiles direction fixed**: `distfiles` entries use Void's `URL>filename` order (previously reversed); plain URLs derive a safe filename.
- **Content checksums**: `checksum` entries prefixed with `@` are handled correctly by verification and GitHub detection.
- **Archive extraction**: `.zip`, `.gz`, `.bz2` and `.tar`/`.tar.gz`/`.tar.bz2` sources extract properly.
- **Patch application**: versioned masterdirs (`masterdir-<arch>` containing `.xbps_chroot_init`) are detected instead of assuming `masterdir`.
- **Patch from Git diff**: falls back to the extracted source tree when the workspace diff is empty; accepts an optional `[file]` argument to limit the patch to one file.
- **Release listing**: recursively finds `.xbps` outputs under `hostdir/<arch>/binpkgs` (including subdirectories) and records their location.
- **Repository indexing**: indexes each output directory that actually contains packages.
- **Release metadata**: `:release info <name>` queries metadata using the active workspace path.
- **Git branch creation**: `:git branch-new <name>` now creates *and switches to* the new branch, updates the workspace snapshot and reports it.
- **Git remote defaults**: fetch prefers the branch's tracked remote, then `origin`/`upstream`/`fork`; push prefers `fork`; pull performs a normal merge (`--no-rebase --no-edit`) instead of rejecting non-fast-forward histories.
- **Workspace switching**: `:workspace add`, `clone` and `use` no longer leave an out-of-range active index, stale package selection, old git data or a stuck loading flag.
- **Stale background snapshots**: Git snapshot events carry workspace and request IDs so late results cannot overwrite the newly selected workspace.
- **Selection refresh**: editor, patch, draft and remove-patch actions use a lightweight template reload instead of rescanning the entire workspace.
- **Dependencies**: repository package names are scanned once per workspace and reused for selection changes.
- **Build logs**: `:build logs [index]` loads up to 5,000 lines (matching the live tail); clearing and replacing logs correctly rewrap the view. `:release index` runs directly.
- **TUI hit-testing and rendering**: Template/Patches screens keep button rows visible on narrow terminals; empty logs explain the selected phase and description.

### Performance

- Parallel template scanning with a worker cap and single-threaded fast path for small repositories.
- Incremental wrapped-row updates for live build logs (no full re-wrap every frame).
- Cached repository dependency scan, cached tool detection and cached package filters.
- Lightweight refresh after external editor and patch actions; background git snapshots for stage/unstage/commit/branch operations.

### Quality gate

- 66 unit tests and 6 integration tests pass (including CLI `--version`/`--help`, workspace command, log epoch, help content, action buttons, palette, F1 and incremental log wrapping).
- `cargo fmt --all -- --check`, `cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings` and `cargo build --release` succeed.

## 1.1.0 — 2026-12-07

Upstream update detection and editor improvements:

- **Micro as the default editor**: templates now open in [`micro`](https://micro-editor.github.io) out of the box; `$EDITOR` and `:editor <command>` still override it.
- **Upstream update detection**: VoidForge discovers the GitHub project for a package from its `homepage` or `distfiles`, asks GitHub for the latest release (falling back to the newest tag), and compares it with the template version.
- **Per-package status markers**: the Packages list shows `↑` for an available update, `=` when up to date, and `?` when the status is unknown.
- **Upstream detail section**: the selected package shows its current and latest version, declared distfile checksums (with SHA-256 validity), homepage, GitHub link and any note.
- **Action buttons and commands**: the Packages screen has **Check updates** and **Open GitHub** buttons; the same actions are available with the `u` key, `:update check [name]` and `:update open`.
- Update checks run on a background thread, so the interface never blocks while a version is fetched.

Quality gate: 55 unit tests and 5 integration tests pass; fmt, clippy (`-D warnings`) and the release build succeed.

## 1.0.1 — 2026-11-27

Performance and responsiveness fix for large `void-packages` trees:

- **Eliminated startup freeze**: Git status snapshot now runs in a background thread instead of blocking the UI for minutes on repositories with thousands of packages. The Git screen shows a "loading..." indicator while data is collected.
- **Lazy workspace scanning**: Package templates are scanned only when a screen or command actually needs them, not at startup.
- **Cached tool detection**: Tool availability and versions are cached per workspace instead of being re-detected on every refresh.
- **Cached package filtering**: Filtered package lists are cached and only recomputed when the filter or package set changes.
- **Low-idle CPU usage**: The event loop now blocks on terminal events instead of busy-polling every 100 ms.
- Tool version lookups are cached across the process lifetime.

Quality gate: 28 unit tests and 5 integration tests pass; fmt, clippy (`-D warnings`) and the release build succeed.

## 1.0.0 — 2026-11-27

First stable public release.

- Native Rust TUI with ten working screens; no web view, localhost server, or mock data.
- Real `void-packages` workspace support: template scanning and validation, dependency and cycle analysis, patches, source verification, official `xbps-src` phases with live logs and cancellation, Git operations, diagnosis from stored logs, and local repository listing/indexing.
- SQLite settings, workspace index, build history, and automatic in-place migration.

Hardening completed for the stable release:

- Terminal state is restored on panics and editor failures; raw mode and the alternate screen never leak.
- Build logs stream with bounded flush waits and UTF-8-safe lines; noisy logs are capped and de-duplicated.
- Distfile and workspace paths are containment-checked, including symlinks; downloads reject symlink destinations and use timeouts.
- Template parsing handles multi-line quoted values, subpackage-local variables, shell parameter expansions, uppercase package names, `@` checksums, and versioned/virtual dependencies.
- Dependency detection compares exact installed package names and detects cycles across all four dependency fields without phantom subpackage nodes.
- Patch names and diff paths are validated; affected files are backed up with unique names and restored if `patch` fails.
- Git arguments are validated and passed after `--`; status parsing uses NUL-delimited porcelain output and understands renames.
- Repository indexing passes actual `.xbps` archives with `-f` and detects an empty index instead of reporting false success.
- Tool detection is architecture-aware and requires real successful version output.
- Navigation uses cached template data; the first screen no longer scans thousands of templates.

Quality gate: 28 unit tests, 5 integration tests against a fixture `void-packages` tree, GitHub Actions CI for fmt/check/test/clippy/release build, and the MIT license.

Supported target: Void Linux x86_64 with glibc. Builds must run as a normal user, never as root.
