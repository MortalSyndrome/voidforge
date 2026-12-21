<div align="center">

<img src="banner.svg" alt="VoidForge — the visual package workshop for Void Linux" width="100%">

# VoidForge

**The Integrated Package Development Environment for Void Linux**

A native Rust terminal workspace for package development, real builds, diagnostics and repository maintenance.

[![CI](https://github.com/MortalSyndrome/voidforge/actions/workflows/ci.yml/badge.svg?style=flat-square)](https://github.com/MortalSyndrome/voidforge/actions/workflows/ci.yml)
![MIT](https://img.shields.io/badge/LICENSE-MIT-2EA043?style=flat-square)
![Rust](https://img.shields.io/badge/RUST-1.89%2B-2EA043?style=flat-square)
![Void Linux](https://img.shields.io/badge/TARGET-VOID_LINUX-2EA043?style=flat-square)
![Version](https://img.shields.io/badge/VERSION-2.1.0-2EA043?style=flat-square)

**Rust · Ratatui · Crossterm · SQLite · xbps-src**

[Features](#features) · [Installation](#installation) · [Getting Started](#getting-started) · [Commands](#command-reference) · [Releases](https://github.com/MortalSyndrome/voidforge/releases/latest) · [Persian Quickstart](docs/quickstart-fa.md) · [راهنمای فارسی](READMEFA.md)

</div>

---

## Table of Contents

- [About](#about)
- [Project Status](#project-status)
- [What's New in 2.1.0](#whats-new-in-210)
- [What's New in 2.0.0](#whats-new-in-200)
- [Features](#features)
- [Performance and Reliability](#performance-and-reliability)
- [Installation](#installation)
- [Getting Started](#getting-started)
- [Screens and Navigation](#screens-and-navigation)
- [Command Reference](#command-reference)
- [Storage](#storage)
- [Safety and Limitations](#safety-and-limitations)
- [Troubleshooting](#troubleshooting)
- [Development and Testing](#development-and-testing)
- [Roadmap](#roadmap)
- [License](#license)

## About

VoidForge makes package development on Void Linux organized, fast and pleasant. Instead of jumping between a template, a build terminal, log files, diagnostic tools and Git commands, you get one native terminal workspace while the official Void Linux toolchain still does the real work.

VoidForge reads real `srcpkgs` templates from disk, runs official `xbps-src` phases, captures build output, manages patches and explains failures using actual build logs.

**VoidForge is not a simulator.** It never invents mock build output or replaces the underlying package tools. Every build, diagnostic, patch operation and repository action works with real files and real utilities.

> **Persian users:** for a short, practical Persian tutorial see [`docs/quickstart-fa.md`](docs/quickstart-fa.md); the complete Persian guide is in [`READMEFA.md`](READMEFA.md).

## Project Status

**Stable release · Version 2.1.0** — see the [latest release](https://github.com/MortalSyndrome/voidforge/releases/latest) and the [changelog](CHANGELOG.md).

Version 2.1 completes the package workshop: a guided update wizard, a built-in template and patch editor, persisted build flags, `xlint` diagnostics with line numbers, and a real `xbps` query/inspection toolkit.

| Area | Status |
| --- | --- |
| Package and template management | Complete |
| Workspace management (`add`, `clone`, `use`, switch) | Complete |
| Dependency inspection, caching and cycle detection | Complete |
| Patch creation, `from-git`, apply/revert with backups | Complete |
| Source verification, download and extraction (`zip`, `gz`, `bz2`, `tar`) | Complete |
| Real `xbps-src` build execution with live logs | Complete |
| Build diagnostics with log evidence | Complete |
| Git integration (`branch-new`, fetch/pull/push defaults) | Complete |
| Release archive inspection (recursive) and indexing | Complete |
| Upstream update detection (version, checksum, GitHub link) | Complete |
| Mouse, clickable buttons and full panel navigation | Implemented |
| Complete in-app guide (`F1` / `?`) | Implemented |
| Always-current `voidforge` launcher + `--version` / `--help` | Implemented |
| Guided update wizard (GitHub, `update-check`, manual) | Implemented |
| Built-in editor (raw, form, snippets, search, undo/redo) | Implemented |
| `xlint`, validation, `xbps` queries, `.xbps` inspection and install test | Implemented |
| Persisted `xbps-src` build flags (`-Q`, `-K`, `-f`, `-g`, `-o`, `-m`, `-a`, `-t`, `-r`) | Implemented |

## What's New in 2.1.0

### Guided updates, built-in editor and quality tools

- **Update wizard** — press `U`, run `:update wizard [pkg]`, or pick it from the command palette. It discovers candidate versions from the GitHub API, `xbps-src update-check` and manual input, shows a complete preview (new version, `revision=1`, rewritten distfiles with `${version}` and `URL>filename`, fresh SHA-256 checksums), and downloads distfiles in the background to hash them. Applying saves a backup under `hostdir/voidforge/backups`, edits only top-level assignments (comments and functions stay intact), runs `xlint`, static validation, `xbps-src fetch`/`extract`/`patch` with your flags, and starts a `-Q pkg` build. `c` commits with the standard `pkgname: update to x.y.z` message; `u` restores the backup; a failed stage opens Diagnostics with the real findings.
- **Built-in editor** — press `E` or run `:template studio [pkg]`. Edit templates and patches without leaving VoidForge: raw buffer with live validation, undo/redo (`Ctrl+Z`/`Ctrl+Y`), search (`Ctrl+F`), cursor navigation, save (`Ctrl+S`/`F5`) with automatic backup, a form mode for common template fields (version, revision, `short_desc`, maintainer, license, homepage, distfiles, checksum, depends*, `build_style`, options…), and snippets for subpackages, hooks, alternatives, `shlib_provides`, `provides`, `replaces` and options. `F2` cycles modes (Raw → Form → Snippets for templates, Raw → Snippets for patches).
- **Lint and validation** — press `l` on a template or run `:lint [staged] [pkg]`. `xlint` runs on the working tree (or the git-index-staged `:pkg` template) and every finding appears on Diagnostics with its line number, alongside automatic static checks for common template mistakes.
- **Persisted build flags** — `:flags` (or the palette) configures `-Q`, `-K`, `-f`, `-g`, `-o <option>`, `-m <masterdir>`, `-a <arch>`, `-t` and `-r <repo>`. Flags are stored as JSON in settings and passed to every real `xbps-src` run before the target; `:flags clear` resets them, and the Build Center title shows the active flags.
- **xbps queries and inspection** — `:xbps show|show-files|show-options|show-deps|show-makedepends|show-shlib-provides|show-shlib-requires|show-avail|consistency-check [pkg]` queries `xbps-query` against the active workspace. `:xbps inspect [pkg|file.xbps]` decompresses the zstd `.xbps` archive and reports its metadata, and `:xbps install-test [pkg]` runs a local install simulation in an isolated sandbox that is cleaned up afterwards.

## What's New in 2.0.0

### Simpler and more magical

- **Complete in-app guide** — press `F1` or `?` anywhere to open the new scrollable guide with every screen, key, mouse action, command and workflow. `voidforge --help` and `voidforge --version` now work from the shell too.
- **Version everywhere** — the running version appears in the window header, Dashboard, Settings and Help.
- **Sensible defaults** — the highlighted build phase now defaults to `pkg`; `b` builds a package instead of starting with `bootstrap`.
- **Fewer hidden controls** — **Edit template** / **Validate template** buttons now appear on the Template screen, and **Apply patch** / **Revert patch** buttons appear on the Patches screen. They are clickable as well as available through keys and commands.
- **Simple toggles** — `:theme` (no argument), `:theme toggle`, `t` on Settings, `:confirm [on|off]` and `:check-installed [on|off]` make preferences quick to change.
- **Better command palette** — includes theme, confirmation, installed-package checks and patch-from-git actions.
- **Clearer editing** — `e` opens the selected template or patch from Packages, Template and Patches. Editor priority is: saved setting → `$EDITOR` → `micro`.
- **Build Center clarity** — the empty log panel names the selected phase and explains it; stored logs load up to **5,000 lines**.

### Bug fixes and reliability

- **Distfiles parsing fixed** — `URL>filename` is interpreted in the real Void order, `@` content checksums are supported, and archives in `zip`, `gzip`, `bzip2` and `tar` formats extract correctly.
- **Patch application fixed** — versioned masterdirs such as `masterdir-x86_64` are detected, `:patch apply` / `:patch revert` work against the extracted source, and `:patch from-git <name>.patch [file]` can limit the diff to one file.
- **Release tools fixed** — `.xbps` archives are found recursively under `hostdir/<arch>/binpkgs`, `:release index` indexes each output directory, and `:release info <name>` reads metadata from the active workspace.
- **Git operations improved** — `:git branch-new` creates *and switches to* the branch; fetch prefers the branch upstream remote; push prefers `fork`; pull can merge instead of failing on non-fast-forward updates.
- **Workspace bugs fixed** — `:workspace add`, `:workspace clone` and `:workspace use` now select the right workspace, reset package/git state and start a fresh background snapshot.
- **No stale UI data** — background Git snapshots carry request/workspace identifiers, older results are ignored, dependency repository scans are cached, and filtered package lists are invalidated correctly.
- **Faster, smoother TUI** — templates scan in parallel, build logs append incrementally instead of re-wrapping every frame, and editor/patch/git actions no longer rescan thousands of templates unnecessarily.

See the [changelog](CHANGELOG.md) for the complete list.

## Features

### Package Studio
- Browse, search and filter real `srcpkgs` templates.
- Create, duplicate, rename and inspect packages.
- View package variables and subpackage functions.
- Validate templates statically and open them in an external editor or the built-in editor.
- Click **Edit template** / **Validate template** directly on the Template screen.
- Run `xlint` checks with line-numbered findings on Diagnostics.

### Update Wizard
- Discover candidate versions from the GitHub API, `xbps-src update-check` and manual input.
- Preview every change — version, `revision=1`, rewritten distfiles and fresh checksums — before writing anything.
- Hash downloaded distfiles automatically, including `@` content checksums and multiple files.
- Apply with a backup, restore it with `u`, commit with `c` (`pkgname: update to x.y.z`), then build with `-Q pkg`.

### Built-in Editor
- Edit templates and patches in-app: raw buffer, form fields, snippets, live validation, undo/redo, search and save with backup.
- Switch modes with `F2`; save with `Ctrl+S` or `F5`; leave overlays with `Esc`.

### Quality and Testing
- Persisted `xbps-src` flags: `-Q`, `-K`, `-f`, `-g`, `-o`, `-m`, `-a`, `-t`, `-r`.
- `xbps-query` targets: `show`, `show-files`, `show-options`, `show-deps`, `show-makedepends`, `show-shlib-provides`, `show-shlib-requires`, `show-avail`, `consistency-check`.
- Inspect built `.xbps` archives and test local installs in an isolated sandbox.

### Update Detection
- Discover a package's GitHub project from `homepage` or `distfiles`.
- Compare the template version with the latest release or tag.
- See per-package markers: `↑` update available, `=` up to date, `?` unknown.
- Inspect checksums (including SHA-256 validity), homepage and GitHub link.
- Jump to the upstream page with **Open GitHub** or `:update open`.

### Dependency Analysis
- Inspect `depends`, `makedepends`, `hostmakedepends` and `checkdepends`.
- Detect dependency cycles across the workspace.
- Cache repository scans so selection stays instant.

### Patch Workshop
- Browse and preview existing patches; click **Apply patch** / **Revert patch**.
- Create drafts, generate patches from Git diffs (whole workspace, one file, or extracted source), apply and revert with backups.

### Build Center
- Execute official `xbps-src` phases with configurable parallelism.
- Stream real build output live with `FOLLOW` / `PAUSED` state.
- Cancel active builds; browse history and load up to 5,000 log lines.
- Inspect generated `.xbps` archives recursively, including subdirectories.

### Diagnostics
- Analyze real build logs with cited line numbers.
- Inspect template and workspace validation findings.
- Jump from a failed build straight to Diagnostics.

### Git Integration
- Inspect status and diffs loaded in the background without freezing the UI.
- Stage, unstage, commit, create/switch branches (`branch-new`), fetch, pull and push.
- Smart defaults: fetch follows the branch upstream, push prefers your `fork` remote.
- Confirmation prompts for destructive or remote actions (configurable with `:confirm`).

### Workspace and Repository Management
- Register, clone, switch, validate and refresh multiple local package repositories.
- List release archives recursively and index each local repository directory with `xbps-rindex`.
- Query package metadata from the active workspace.

### Terminal Experience
- Ten dedicated screens with keyboard and mouse navigation.
- Clickable sidebar entries, tabs, list rows, buttons and palette entries.
- Independent scrolling for lists, previews, diffs, diagnostics and logs.
- Searchable command palette (`Ctrl+K`).
- Dark and light themes, switchable with `:theme` or `t` on Settings.
- Complete built-in guide (`F1` or `?`).

## Performance and Reliability

- Git snapshots run in the background; stale results are ignored via request identifiers.
- Templates are scanned in parallel, and small repositories stay on a single thread to avoid overhead.
- Dependency repository names are cached per workspace.
- Build logs are appended incrementally to wrapped rows instead of being re-wrapped every frame.
- Editing a template, applying a patch or committing no longer triggers a full workspace rescan.
- Tool detection and tool versions are cached.
- Terminal event polling blocks while idle instead of busy-waiting.

## Installation

### Requirements

- Void Linux x86_64 with glibc.
- Rust and Cargo 1.89 or newer.
- A local `void-packages` checkout.
- `xbps-src`, `xbps`, `xbps-query` and `xbps-rindex`.
- `git`, `patch`, `curl`, `tar`, `bash` and `ninja`.

Install the prerequisites:

```bash
sudo xbps-install -S rust git curl tar bash patch ninja xbps xbps-src
```

Clone the official package repository:

```bash
git clone https://github.com/void-linux/void-packages.git ~/void-packages
```

### Build and keep `voidforge` up to date

The recommended setup builds from your local clone and links `voidforge` to that build, so every rebuild is immediately what the `voidforge` command runs:

```bash
git clone https://github.com/MortalSyndrome/voidforge.git ~/voidforge
cd ~/voidforge
cargo build --release

mkdir -p ~/.local/bin
ln -sf "$PWD/target/release/voidforge" ~/.local/bin/voidforge
```

Make sure `~/.local/bin` appears **before** `/usr/local/bin` in your `PATH` (Void Linux does this by default). Then verify:

```bash
voidforge --version
voidforge --help
```

After pulling new source, `cargo build --release` updates the same linked executable — `voidforge` always launches the newest build. You can also use:

```bash
cargo install --path . --force
```

**Important:** Run VoidForge as your normal user. Never run the application itself with `sudo`. Package builds must remain unprivileged.

## Getting Started

Register your package workspace:

```text
:workspace add ~/void-packages
```

Or clone a repository from inside VoidForge:

```text
:workspace clone https://github.com/void-linux/void-packages.git void-packages
```

Validate the workspace:

```text
:workspace validate
```

Browse packages, pick a template, then build it (the default phase is `pkg`):

```text
:build pkg hello
```

If a build fails, inspect logs and diagnostics:

```text
:build logs
:diagnose last
```

Review and commit your changes:

```text
:git status
:git diff
:git stage srcpkgs/hello/template
:git commit "hello: update to 1.1"
```

Need help inside the app? Press `F1` or `?` for the complete guide.

## Screens and Navigation

| Key | Screen |
| --- | --- |
| `1` | Dashboard |
| `2` | Workspaces |
| `3` | Packages |
| `4` | Template |
| `5` | Dependencies |
| `6` | Patches |
| `7` | Build Center |
| `8` | Diagnostics |
| `9` | Git & Repos |
| `0` | Settings |

### Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `1`–`0` | Switch screens |
| `Tab` / `Shift+Tab` | Change panel focus |
| `j` / `k` or arrow keys | Navigate or scroll |
| `PageUp` / `PageDown` | Scroll by page |
| `Home` / `End` | Beginning / end or resume log following |
| `Enter` | Activate selection, confirm dialog or load log |
| `Esc` | Close overlay, dialog, command line or message |
| `:` | Open the command interface |
| `/` | Filter packages |
| `Ctrl+K` | Open the command palette |
| `?` or `F1` | Open or close the complete guide |
| `e` | Edit selected template (also works from Patches) |
| `E` | Open the built-in template editor |
| `U` | Open the guided update wizard |
| `l` | Lint the selected template with `xlint` |
| `v` | Validate selected template |
| `b` | Build selected package with the highlighted phase |
| `u` | Check selected package for upstream updates |
| `x` | Cancel active build |
| `r` | Rescan workspace data |
| `t` | Toggle theme while on Settings |
| `q` / `Ctrl+C` | Quit (confirmation if a build is active) |

**Wizard keys** (`U`): `Tab`/`Shift+Tab` move between version, candidates and preview; `Enter` prepares the plan or applies it from the preview; `p` re-prepares; `r`/`Ctrl+R` runs discovery again; `c` commits the applied update; `u` restores the backup; `Esc` closes.

**Editor keys** (`E`): `F2` cycles Raw/Form/Snippets (templates) or Raw/Snippets (patches); `Ctrl+Z`/`Ctrl+Y` undo/redo; `Ctrl+F` search; `Ctrl+S`/`F5` save with backup; `Esc` returns to Raw or closes.

**Inspect overlay** (`:xbps inspect`): arrows/`j`/`k`, `PgUp`/`PgDn`, `Home`/`End` scroll; `Esc`/`q`/`Enter` closes.

### Mouse interaction

- Click sidebar entries and tabs to switch screens.
- Click panels, list rows, palette entries and action buttons to activate them.
- Use the wheel to scroll the panel under the pointer.
- Overlays and confirmation dialogs capture interaction while open.

## Command Reference

### Workspaces

```text
:workspace add <path>
:workspace clone <url> [name]
:workspace use <name>
:workspace validate
:workspace refresh
:workspace remove <name>
```

### Packages and templates

```text
:pkg list
:pkg new <name>
:pkg duplicate <source> <target>
:pkg rename <old> <new>
:pkg open <name>
:template validate
:template edit
:template studio [pkg]
:lint [staged] [pkg]
```

### Dependencies and patches

```text
:deps
:deps cycles
:patch list
:patch new <name>.patch
:patch from-git <name>.patch [file]
:patch apply <name>.patch
:patch revert <name>.patch
:patch remove <name>.patch
```

### Sources and builds

```text
:source verify
:source download [index]
:source extract [filename]
:source github <url>
:build <phase> [package]
:build cancel
:build logs [index]
```

`index 0` is the newest stored build. Logs load up to 5,000 lines.

### Diagnostics, updates and releases

```text
:diagnose last
:diagnose <build-id>
:update check [name]
:update open
:update wizard [pkg]
:flags [clear|-Q|-K|-f|-g|-o <opt>|-m <dir>|-a <arch>|-t|-r <repo>]
:xbps show|show-files|show-options|show-deps|show-makedepends|show-shlib-provides|show-shlib-requires|show-avail|consistency-check [pkg]
:xbps inspect [pkg|file.xbps]
:xbps install-test [pkg]
:release list
:release index
:release info <name>
```

### Git

```text
:git status
:git diff
:git stage <path>
:git unstage <path>
:git commit <message>
:git branch
:git branch-new <name>
:git checkout <branch>
:git fetch [remote]
:git pull [remote] [branch]
:git push [remote] [branch]
:git tag
```

`:git push` prefers a `fork` remote when present; `:git fetch` prefers the branch upstream remote, then `origin`, `upstream`, `fork`.

### General and settings

```text
:settings
:theme [dark|light|toggle]
:jobs <1-64>
:editor <command>
:confirm [on|off]
:check-installed [on|off]
:view <screen>
:filter <text>
:help
:clear
:quit
```

`:theme`, `:confirm` and `:check-installed` toggle when called without an argument. The external editor priority is: saved setting → `$EDITOR` → [`micro`](https://micro-editor.github.io).

## Storage

| Location | Contents |
| --- | --- |
| `~/.local/share/voidforge/voidforge.sqlite3` | Settings, workspace index and history |
| `~/.local/share/voidforge/logs/` | Timestamped build logs |
| `$XDG_DATA_HOME/voidforge/` | Alternative XDG data location |
| Your `void-packages` directory | Templates, patches, sources and build artifacts |

Removing a workspace entry does not delete the repository from disk.

## Safety and Limitations

- The supported target is Void Linux x86_64 with glibc.
- Builds use the real local `xbps-src` toolchain as your user, never as root.
- Static validation cannot guarantee that a package will build successfully.
- Git commands use argument arrays rather than shell-generated command strings.
- Remote Git operations require confirmation unless you disable it with `:confirm off`.
- Patch operations validate paths and keep backups; rejected hunks remain as `.rej` files for inspection.
- Network operations use bounded timeouts and never prompt interactively for credentials.
- `:confirm off` makes destructive actions immediate — enable it again when doing risky work.

## Troubleshooting

**VoidForge reports that it is not running in a terminal.**

Run it inside a real terminal (TTY). Check the shell flags with `voidforge --version` or `voidforge --help`.

**No packages appear.**

Check the active workspace and verify `srcpkgs` exists:

```text
:workspace validate
```

**`voidforge` still runs an old version.**

Check which executable is first in your `PATH` and confirm the symlink points to your latest release build:

```bash
type -a voidforge
voidforge --version
ln -sf ~/voidforge/target/release/voidforge ~/.local/bin/voidforge
```

**Required tools are missing.**

Install them with `xbps-install` and refresh the workspace with `r`.

**A build fails.**

Inspect the log and diagnostics:

```text
:build logs
:diagnose last
```

**The terminal looks incorrect after an unexpected exit.**

Run `reset` (or `stty sane`).

## Development and Testing

VoidForge is written in Rust and uses Ratatui and Crossterm for the terminal interface, with SQLite for persistent application data.

Run the project quality checks:

```bash
cargo fmt --all -- --check
cargo check --all-targets
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
cargo build --release
```

The 2.1.0 quality gate includes **99 unit tests** and **7 integration tests** against a fixture `void-packages` tree. GitHub Actions runs formatting, compilation, tests, Clippy and the release build on every push and pull request.

Contributions, bug reports and suggestions are welcome. When reporting an issue, include your Void Linux version, the exact steps to reproduce it, `voidforge --version` output and the relevant log lines.

## Roadmap

VoidForge 2.1 delivers the complete package workshop: guided updates, built-in template and patch editing, linting, persisted build flags and xbps inspection. Future work may expand cross-architecture testing, dependency analysis, diagnostics and pull-request preparation. These are goals, not promises for the current release.

The guiding principle remains: **more capability without unnecessary complexity.**

## License

VoidForge is released under the [MIT License](LICENSE).

<div align="center">

**Built for Void Linux. Written in Rust. Designed for package developers.**

<sub>An independent community project, not an official Void Linux project.</sub>

</div>
