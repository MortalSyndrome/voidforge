use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub struct HostInfo {
    pub os_pretty: String,
    pub os_id: String,
    pub os_version: String,
    pub kernel: String,
    pub arch: String,
    pub libc: String,
    pub supported: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ToolStatus {
    pub name: String,
    pub found: bool,
    pub version: Option<String>,
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct SystemMetrics {
    pub cpu_percent: f32,
    pub memory_total: u64,
    pub memory_used: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub disks: Vec<DiskInfo>,
}

#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub path: PathBuf,
    pub branch: String,
    pub remotes: Vec<String>,
    pub valid: bool,
    pub created_at: String,
}

#[derive(Clone, Debug, Default)]
pub struct TemplateInfo {
    pub path: PathBuf,
    pub raw: String,
    pub vars: HashMap<String, String>,
    pub lines: HashMap<String, usize>,
    pub functions: Vec<String>,
    pub line_count: usize,
}

impl TemplateInfo {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.vars.get(key).map(String::as_str)
    }

    pub fn list(&self, key: &str) -> Vec<String> {
        self.get(key)
            .map(|value| value.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    }

    pub fn name(&self) -> String {
        self.get("pkgname").unwrap_or("unknown").to_string()
    }

    pub fn version(&self) -> Option<&str> {
        self.get("version")
    }

    pub fn subpackages(&self) -> Vec<String> {
        self.functions
            .iter()
            .filter(|name| name.ends_with("_package"))
            .cloned()
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct PackageEntry {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub build_style: Option<String>,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub evidence: Option<String>,
    pub line: Option<usize>,
    pub verified: bool,
}

impl Finding {
    pub fn error(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            title: title.into(),
            detail: detail.into(),
            evidence: None,
            line: None,
            verified: true,
        }
    }

    pub fn warning(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            title: title.into(),
            detail: detail.into(),
            evidence: None,
            line: None,
            verified: true,
        }
    }

    /// A pattern-based guess from a log line. It has evidence, but it is not a
    /// verified inspection of a file or a process result, so `verified` stays
    /// false and the UI shows it as inferred.
    pub fn inferred(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            title: title.into(),
            detail: detail.into(),
            evidence: None,
            line: None,
            verified: false,
        }
    }

    pub fn info(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity: Severity::Info,
            title: title.into(),
            detail: detail.into(),
            evidence: None,
            line: None,
            verified: false,
        }
    }

    pub fn with_evidence(mut self, evidence: impl Into<String>) -> Self {
        self.evidence = Some(evidence.into());
        self
    }

    pub fn at_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }
}

/// Whether xbps-src should run the `check` target for a build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckMode {
    /// Do not pass `-Q`/`-K`.
    #[default]
    Off,
    /// `-Q`: run the check stage for the target package only.
    Target,
    /// `-K`: run the check stage for the target and its dependencies.
    Full,
}

impl CheckMode {
    pub fn flag(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Target => Some("-Q"),
            Self::Full => Some("-K"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Target => "-Q (target package)",
            Self::Full => "-K (target + dependencies)",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "off" | "none" | "no" => Some(Self::Off),
            "q" | "-q" | "target" | "on" => Some(Self::Target),
            "k" | "-k" | "full" | "all" => Some(Self::Full),
            _ => None,
        }
    }
}

/// Extra flags passed to `xbps-src` before the target. These mirror the
/// official command-line switches: `-Q`, `-K`, `-f`, `-g`, `-o`, `-m`, `-a`,
/// `-t` and `-r`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildFlags {
    pub check: CheckMode,
    /// `-f`: force running the target stage (configure/build/install/pkg).
    pub force: bool,
    /// `-g`: build `-dbg` packages with debugging symbols.
    pub debug_pkgs: bool,
    /// `-o <opt,~opt2,...>`: package build options.
    pub options: String,
    /// `-m <masterdir>`: use an alternate masterdir.
    pub masterdir: String,
    /// `-a <arch>`: cross-build for another architecture/word size.
    pub cross: String,
    /// `-t`: use a temporary masterdir for this run.
    pub temp_masterdir: bool,
    /// `-r <repo>`: build against an alternate repository.
    pub alt_repo: String,
}

impl BuildFlags {
    /// Arguments to insert before the xbps-src target.
    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(flag) = self.check.flag() {
            args.push(flag.to_string());
        }
        if self.force {
            args.push("-f".into());
        }
        if self.debug_pkgs {
            args.push("-g".into());
        }
        if !self.options.trim().is_empty() {
            args.push("-o".into());
            args.push(self.options.trim().to_string());
        }
        if !self.masterdir.trim().is_empty() {
            args.push("-m".into());
            args.push(self.masterdir.trim().to_string());
        }
        if !self.cross.trim().is_empty() {
            args.push("-a".into());
            args.push(self.cross.trim().to_string());
        }
        if self.temp_masterdir {
            args.push("-t".into());
        }
        if !self.alt_repo.trim().is_empty() {
            args.push("-r".into());
            args.push(self.alt_repo.trim().to_string());
        }
        args
    }

    pub fn describe(&self) -> String {
        let args = self.args();
        if args.is_empty() {
            "none".to_string()
        } else {
            args.join(" ")
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DepKind {
    Depends,
    Makedepends,
    Hostmakedepends,
    Checkdepends,
}

impl DepKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            DepKind::Depends => "depends",
            DepKind::Makedepends => "makedepends",
            DepKind::Hostmakedepends => "hostmakedepends",
            DepKind::Checkdepends => "checkdepends",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Dependency {
    pub name: String,
    pub kind: DepKind,
    pub in_repository: bool,
    pub installed: bool,
    /// Virtual dependencies are satisfied by a provider's `provides` field.
    pub virtual_dep: bool,
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildOp {
    Bootstrap,
    BinaryBootstrap,
    Fetch,
    Extract,
    Patch,
    Configure,
    Build,
    Check,
    Install,
    Package,
    Clean,
}

impl BuildOp {
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "bootstrap" => Some(Self::Bootstrap),
            "binary-bootstrap" | "binarybootstrap" => Some(Self::BinaryBootstrap),
            "fetch" => Some(Self::Fetch),
            "extract" => Some(Self::Extract),
            "patch" => Some(Self::Patch),
            "configure" => Some(Self::Configure),
            "build" => Some(Self::Build),
            "check" => Some(Self::Check),
            "install" => Some(Self::Install),
            "pkg" | "package" => Some(Self::Package),
            "clean" => Some(Self::Clean),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Bootstrap => "bootstrap",
            Self::BinaryBootstrap => "binary-bootstrap",
            Self::Fetch => "fetch",
            Self::Extract => "extract",
            Self::Patch => "patch",
            Self::Configure => "configure",
            Self::Build => "build",
            Self::Check => "check",
            Self::Install => "install",
            Self::Package => "pkg",
            Self::Clean => "clean",
        }
    }

    pub fn all() -> &'static [BuildOp] {
        &[
            Self::Bootstrap,
            Self::BinaryBootstrap,
            Self::Fetch,
            Self::Extract,
            Self::Patch,
            Self::Configure,
            Self::Build,
            Self::Check,
            Self::Install,
            Self::Package,
            Self::Clean,
        ]
    }

    /// Index of the `pkg` phase, the sensible default for day-to-day builds.
    pub fn default_index() -> usize {
        9
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Bootstrap => "Build a clean bootstrap chroot",
            Self::BinaryBootstrap => "Create a bootstrapped chroot from binaries",
            Self::Fetch => "Download distfiles",
            Self::Extract => "Extract distfiles into the build directory",
            Self::Patch => "Apply patches from srcpkgs",
            Self::Configure => "Run the configure step",
            Self::Build => "Compile the package",
            Self::Check => "Run the test suite",
            Self::Install => "Install into the fake destdir",
            Self::Package => "Create the .xbps binary package",
            Self::Clean => "Remove build artifacts for the package",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BuildRecord {
    pub id: i64,
    pub workspace: String,
    pub package: String,
    pub operation: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_seconds: Option<i64>,
    pub log_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct GitChange {
    pub status: String,
    pub path: String,
}

#[derive(Clone, Debug, Default)]
pub struct GitSnapshot {
    pub branch: String,
    pub remotes: Vec<String>,
    pub changes: Vec<GitChange>,
    pub log: Vec<String>,
    pub diff: String,
}

#[derive(Clone, Debug)]
pub struct OutputPackage {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub version: String,
    /// Directory under `hostdir/binpkgs`, or "." for the repository root.
    pub location: String,
}

/// Whether a package's template version is behind its upstream release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateStatus {
    /// The template version is at or ahead of the latest upstream release.
    UpToDate,
    /// The template version is older than the latest upstream release.
    NeedsUpdate,
    /// The upstream version could not be determined (no GitHub link, no
    /// releases/tags, or a network error).
    Unknown,
    /// The check failed with an error that should be surfaced to the user.
    Error,
}

impl UpdateStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::UpToDate => "up to date",
            Self::NeedsUpdate => "needs update",
            Self::Unknown => "unknown",
            Self::Error => "error",
        }
    }
}

/// One declared distfile checksum and whether it is a well-formed SHA-256 value.
#[derive(Clone, Debug)]
pub struct ChecksumInfo {
    pub filename: String,
    pub hash: Option<String>,
    pub valid: bool,
}

/// The result of checking one package against its upstream project.
#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub name: String,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub status: UpdateStatus,
    pub homepage: Option<String>,
    pub github_url: Option<String>,
    pub checksums: Vec<ChecksumInfo>,
    /// A short note explaining an `Unknown`/`Error` status.
    pub detail: Option<String>,
}
