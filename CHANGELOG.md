# Changelog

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

Quality gate: 28 unit tests and 5 integration tests pass; release build succeeds.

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
