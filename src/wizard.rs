//! Guided package update workflow.
//!
//! The wizard discovers candidate versions (GitHub API and the official
//! `xbps-src update-check` target, with manual input always allowed), builds a
//! preview of every change, downloads the new distfiles to compute fresh
//! checksums, applies the edits with a backup, and finally runs `xlint`,
//! validation, `fetch`/`extract`/`patch` and a `-Q pkg` build.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{invalid, Result};
use crate::models::{BuildFlags, Finding, Severity, TemplateInfo, Workspace};
use crate::{lint, package, source, template, template_edit, update};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionSource {
    GitHub,
    XbpsSrc,
    Manual,
}

impl VersionSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub API",
            Self::XbpsSrc => "xbps-src update-check",
            Self::Manual => "manual",
        }
    }
}

#[derive(Clone, Debug)]
pub struct VersionCandidate {
    pub version: String,
    pub source: VersionSource,
    pub detail: Option<String>,
}

/// Strip common tag decoration (`v1.2.3`, `pkgname-1.2.3`) so the result can
/// be written straight into `version=`.
pub fn clean_version(pkgname: &str, tag: &str) -> Option<String> {
    let text = tag.trim();
    if text.is_empty() {
        return None;
    }
    let token = text.split_whitespace().next().unwrap_or(text);
    if let Some(rest) = token.strip_prefix(pkgname) {
        let rest = rest.trim_start_matches(['-', '_', 'v', 'V']);
        if rest.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
            return Some(rest.to_string());
        }
    }
    let rest = token.trim_start_matches(['v', 'V']);
    if rest.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        return Some(rest.to_string());
    }
    let start = token.find(|ch: char| ch.is_ascii_digit())?;
    let candidate = &token[start..];
    if candidate.is_empty() {
        None
    } else {
        Some(candidate.to_string())
    }
}

/// Run the official `xbps-src update-check <pkg>` target and parse the
/// `pkg-old -> pkg-new` line(s). Returns the newest version found, if any.
pub fn xbps_update_check(workspace: &Path, package: &str) -> Result<Option<String>> {
    let executable = workspace.join("xbps-src");
    if !executable.is_file() {
        return Err(invalid("xbps-src not found in the workspace"));
    }
    let output = Command::new(&executable)
        .current_dir(workspace)
        .arg("update-check")
        .arg(package)
        .output()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(invalid(format!(
            "xbps-src update-check failed: {}",
            stderr.trim().lines().last().unwrap_or("unknown error")
        )));
    }
    let mut newest: Option<String> = None;
    for line in stdout.lines() {
        let Some((_, right)) = line.rsplit_once(" -> ") else {
            continue;
        };
        let right = right.trim();
        let version = right
            .strip_prefix(&format!("{package}-"))
            .unwrap_or(right)
            .to_string();
        if version.is_empty() {
            continue;
        }
        match &newest {
            Some(current) if update::compare_versions(&version, current) != Ordering::Greater => {}
            _ => newest = Some(version),
        }
    }
    if newest.is_none() {
        let lower = format!("{stdout}\n{stderr}").to_ascii_lowercase();
        if lower.contains("no version found") {
            return Err(invalid("xbps-src update-check: no version found"));
        }
        if lower.contains("error:") {
            let detail = stderr
                .lines()
                .chain(stdout.lines())
                .find(|line| line.to_ascii_lowercase().contains("error:"))
                .unwrap_or("unknown error");
            return Err(invalid(format!("xbps-src update-check: {}", detail.trim())));
        }
    }
    Ok(newest)
}

/// Query every discovery source. Network errors are returned as notes so the
/// wizard can still proceed with manual input.
pub fn discover(
    workspace: &Workspace,
    info: &TemplateInfo,
) -> (Vec<VersionCandidate>, Vec<String>) {
    let mut candidates: Vec<VersionCandidate> = Vec::new();
    let mut notes = Vec::new();
    let pkgname = info.name();

    if let Some(repo) = update::extract_github(info) {
        match update::latest_github_version(&repo) {
            Some(tag) => match clean_version(&pkgname, &tag) {
                Some(version) => candidates.push(VersionCandidate {
                    version,
                    source: VersionSource::GitHub,
                    detail: Some(format!("{repo} tag {tag}")),
                }),
                None => notes.push(format!("GitHub: tag `{tag}` has no version number")),
            },
            None => notes.push(format!(
                "GitHub: could not read the latest release or tag for {repo}"
            )),
        }
    } else {
        notes.push("GitHub: no GitHub repository found in homepage/distfiles".into());
    }

    match xbps_update_check(&workspace.path, &pkgname) {
        Ok(Some(version)) => candidates.push(VersionCandidate {
            version,
            source: VersionSource::XbpsSrc,
            detail: Some("official update-check target reported a newer release".into()),
        }),
        Ok(None) => notes.push("xbps-src update-check: already up to date".into()),
        Err(error) => notes.push(format!("xbps-src update-check: {error}")),
    }

    // De-duplicate by version, keeping the first source that reported it.
    let mut unique: Vec<VersionCandidate> = Vec::new();
    for candidate in candidates {
        if !unique.iter().any(|item| item.version == candidate.version) {
            unique.push(candidate);
        }
    }
    unique.sort_by(|a, b| update::compare_versions(&b.version, &a.version));
    (unique, notes)
}

fn expand_version(token: &str, version: &str) -> String {
    token
        .replace("${version}", version)
        .replace("$version", version)
}

fn replace_version(token: &str, old: &str, new: &str) -> (String, bool, bool) {
    let uses_var = token.contains("${version}") || token.contains("$version");
    if uses_var {
        return (token.to_string(), false, true);
    }
    if !old.is_empty() && token.contains(old) {
        return (token.replace(old, new), true, false);
    }
    (token.to_string(), false, false)
}

/// One distfile token after applying the version rewrite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DistfileChange {
    pub old_token: String,
    /// New raw token as it will be written into `distfiles=`.
    pub new_token: String,
    /// Fully expanded download URL for display.
    pub url: String,
    pub filename: String,
    /// Whether the token text changed.
    pub rewritten: bool,
    /// Whether the token delegates versioning to `${version}`.
    pub uses_version_var: bool,
    /// Whether the URL mentions neither the old version nor `${version}`.
    pub version_missing: bool,
    pub old_checksum: Option<String>,
    pub new_checksum: Option<String>,
    pub checksum_error: Option<String>,
}

impl DistfileChange {
    pub fn contents_checksum(&self) -> bool {
        self.old_checksum
            .as_deref()
            .is_some_and(|value| value.starts_with('@'))
    }
}

/// Rewrite a single raw distfile token (`URL`, or `URL>filename`).
pub fn rewrite_token(
    token: &str,
    old_version: &str,
    new_version: &str,
) -> (String, String, String, bool, bool, bool) {
    let (raw_url, raw_rename) = match token.rsplit_once('>') {
        Some((url, name)) => (url.trim(), Some(name.trim())),
        None => (token.trim(), None),
    };
    let (new_url, url_changed, url_uses_var) = replace_version(raw_url, old_version, new_version);
    let (new_rename, rename_changed, rename_uses_var) = match raw_rename {
        Some(name) if !name.is_empty() => {
            let (updated, changed, uses_var) = replace_version(name, old_version, new_version);
            (Some(updated), changed, uses_var)
        }
        _ => (None, false, false),
    };
    let new_token = match &new_rename {
        Some(name) => format!("{new_url}>{name}"),
        None => new_url.clone(),
    };
    let expanded_url = expand_version(&new_url, new_version);
    let filename = match &new_rename {
        Some(name) => expand_version(name, new_version),
        None => {
            let path = expanded_url
                .split(['?', '#'])
                .next()
                .unwrap_or(&expanded_url)
                .trim_end_matches('/');
            path.rsplit('/')
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or("source")
                .to_string()
        }
    };
    let rewritten = url_changed || rename_changed;
    let uses_version_var = url_uses_var || rename_uses_var;
    let version_missing = !uses_version_var && !rewritten;
    (
        new_token,
        expanded_url,
        filename,
        rewritten,
        uses_version_var,
        version_missing,
    )
}

/// The complete preview for an update.
#[derive(Clone, Debug)]
pub struct UpdatePlan {
    pub package: String,
    pub template_path: PathBuf,
    pub old_version: String,
    pub new_version: String,
    pub old_revision: String,
    pub new_revision: String,
    pub old_template: String,
    pub new_template: String,
    pub distfiles: Vec<DistfileChange>,
    pub notes: Vec<String>,
    pub errors: Vec<String>,
    pub ready: bool,
    pub commit_message: String,
}

impl UpdatePlan {
    pub fn preview(&self) -> String {
        let mut text = String::new();
        text.push_str(&format!("Package     {}\n", self.package));
        text.push_str(&format!(
            "Version     {} -> {}\n",
            display_or(&self.old_version, "(none)"),
            self.new_version
        ));
        text.push_str(&format!(
            "Revision    {} -> {}\n",
            display_or(&self.old_revision, "(none)"),
            self.new_revision
        ));
        text.push_str(&format!("Template    {}\n", self.template_path.display()));
        text.push_str(&format!("Commit      {}\n", self.commit_message));
        text.push('\n');
        text.push_str("Distfiles\n");
        if self.distfiles.is_empty() {
            text.push_str("  (template declares no distfiles)\n");
        }
        for (index, item) in self.distfiles.iter().enumerate() {
            let tag = if item.rewritten {
                "rewritten"
            } else if item.uses_version_var {
                "uses ${version}"
            } else if item.version_missing {
                "unchanged (no version in URL)"
            } else {
                "unchanged"
            };
            text.push_str(&format!("  {}. [{}]\n", index + 1, tag));
            if item.old_token != item.new_token {
                text.push_str(&format!("     old: {}\n", item.old_token));
            }
            text.push_str(&format!("     new: {}\n", item.new_token));
            text.push_str(&format!("     url: {}\n", item.url));
            text.push_str(&format!("     file: {}\n", item.filename));
            match (&item.old_checksum, &item.new_checksum) {
                (old, Some(new)) => {
                    text.push_str(&format!(
                        "     checksum: {} -> {}\n",
                        display_or(old.as_deref().unwrap_or(""), "(none)"),
                        new
                    ));
                }
                (old, None) => {
                    text.push_str(&format!(
                        "     checksum: {} -> (not computed yet)\n",
                        display_or(old.as_deref().unwrap_or(""), "(none)")
                    ));
                }
            }
            if let Some(error) = &item.checksum_error {
                text.push_str(&format!("     ERROR: {error}\n"));
            }
        }
        if !self.errors.is_empty() {
            text.push('\n');
            text.push_str("Errors\n");
            for error in &self.errors {
                text.push_str(&format!("  - {error}\n"));
            }
        }
        if !self.notes.is_empty() {
            text.push('\n');
            text.push_str("Notes\n");
            for note in &self.notes {
                text.push_str(&format!("  - {note}\n"));
            }
        }
        text.push('\n');
        if self.ready {
            text.push_str("Status      ready — press Enter on this pane to apply\n");
        } else {
            text.push_str("Status      not ready (fix errors, then re-prepare)\n");
        }
        text
    }
}

fn display_or(value: &str, fallback: &str) -> String {
    if value.trim().is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

/// Build a plan using a caller-supplied fetcher. The fetcher must return the
/// local path of the downloaded distfile for the given prepared template.
/// This keeps the network-free parts of the wizard directly testable.
pub fn prepare_with<F>(
    _workspace: &Path,
    info: &TemplateInfo,
    new_version: &str,
    mut fetch: F,
) -> Result<UpdatePlan>
where
    F: FnMut(&TemplateInfo, usize) -> Result<PathBuf>,
{
    let version = new_version.trim();
    if version.is_empty() || version.contains(char::is_whitespace) {
        return Err(invalid("version must be a non-empty single token"));
    }
    let package = info.name();
    let old_version = info.version().unwrap_or("").to_string();
    let old_revision = info.get("revision").unwrap_or("").to_string();
    let old_template = info.raw.clone();
    let mut notes = Vec::new();

    let raw_tokens = template_edit::raw_words(&info.raw, "distfiles");
    let tokens: Vec<String> = if raw_tokens.is_empty() {
        info.list("distfiles")
    } else {
        raw_tokens
    };
    let old_checksums = info.list("checksum");

    let mut changes: Vec<DistfileChange> = Vec::new();
    let mut new_raw_tokens: Vec<String> = Vec::new();
    let mut expanded_tokens: Vec<String> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let (new_token, url, filename, rewritten, uses_var, version_missing) =
            rewrite_token(token, &old_version, version);
        // Preserve a `URL>filename` rename with `${version}` expanded for the
        // download helper.
        let expanded = match new_token.rsplit_once('>') {
            Some((raw_url, raw_name)) => format!(
                "{}>{}",
                expand_version(raw_url, version),
                expand_version(raw_name, version)
            ),
            None => expand_version(&new_token, version),
        };
        if version_missing {
            notes.push(format!(
                "distfile {} does not mention {old_version} or ${{version}}; review the URL manually",
                index + 1
            ));
        }
        new_raw_tokens.push(new_token.clone());
        expanded_tokens.push(expanded);
        changes.push(DistfileChange {
            old_token: token.clone(),
            new_token,
            url,
            filename,
            rewritten,
            uses_version_var: uses_var,
            version_missing,
            old_checksum: old_checksums.get(index).cloned(),
            new_checksum: None,
            checksum_error: None,
        });
    }

    if changes.is_empty() {
        notes.push("template declares no distfiles; version and revision only".into());
    }

    let mut prepared = info.clone();
    prepared.vars.insert("version".into(), version.to_string());
    prepared.vars.insert("revision".into(), "1".into());
    prepared
        .vars
        .insert("distfiles".into(), expanded_tokens.join(" "));
    prepared.vars.insert("checksum".into(), String::new());

    let mut errors = Vec::new();
    for (index, change) in changes.iter_mut().enumerate() {
        let result = (|| -> Result<String> {
            let path = fetch(&prepared, index)?;
            let hash = if change.contents_checksum() {
                source::archive_contents_sha256(&path, &change.filename).ok_or_else(|| {
                    invalid(format!(
                        "could not hash archive contents: {}",
                        change.filename
                    ))
                })?
            } else {
                source::file_sha256(&path)?
            };
            Ok(if change.contents_checksum() {
                format!("@{hash}")
            } else {
                hash
            })
        })();
        match result {
            Ok(hash) => change.new_checksum = Some(hash),
            Err(error) => {
                let message = format!("{}: {error}", change.filename);
                change.checksum_error = Some(error.to_string());
                errors.push(message);
            }
        }
    }

    let all_checksums = changes.iter().all(|item| item.new_checksum.is_some());
    let ready = errors.is_empty() && all_checksums;

    let mut new_template = info.raw.clone();
    new_template = template_edit::set_scalar(&new_template, "version", version);
    new_template = template_edit::set_scalar(&new_template, "revision", "1");
    if !changes.is_empty() {
        new_template = template_edit::set_list(&new_template, "distfiles", &new_raw_tokens);
        if all_checksums {
            let checksums: Vec<String> = changes
                .iter()
                .map(|item| item.new_checksum.clone().unwrap_or_default())
                .collect();
            new_template = template_edit::set_list(&new_template, "checksum", &checksums);
        } else {
            notes.push("checksum= is left unchanged until every distfile is hashed".into());
        }
    }

    Ok(UpdatePlan {
        commit_message: format!("{package}: update to {version}"),
        package,
        template_path: info.path.clone(),
        old_version,
        new_version: version.to_string(),
        old_revision,
        new_revision: "1".into(),
        old_template,
        new_template,
        distfiles: changes,
        notes,
        errors,
        ready,
    })
}

/// Prepare an update plan: rewrite URLs, download every distfile and compute
/// fresh SHA-256 checksums. Nothing on disk in `srcpkgs` is modified.
pub fn prepare(workspace: &Path, info: &TemplateInfo, new_version: &str) -> Result<UpdatePlan> {
    prepare_with(workspace, info, new_version, |prepared, index| {
        source::download(workspace, prepared, index)
    })
}

/// A backup created before writing an updated template.
#[derive(Clone, Debug)]
pub struct Backup {
    pub package: String,
    pub template_path: PathBuf,
    pub backup_path: PathBuf,
    pub old_version: String,
    pub new_version: String,
}

pub fn backup_dir(workspace: &Path) -> PathBuf {
    workspace.join("hostdir").join("voidforge").join("backups")
}

/// Write an updated template after saving the original under
/// `hostdir/voidforge/backups`. Refuses to overwrite a template that changed
/// since the preview was prepared.
pub fn apply_plan(workspace: &Workspace, plan: &UpdatePlan) -> Result<Backup> {
    let current = fs::read_to_string(&plan.template_path)?;
    if current != plan.old_template {
        return Err(invalid(
            "template changed on disk since the preview was prepared; re-prepare before applying",
        ));
    }
    if !plan.ready {
        return Err(invalid(
            "update plan is not ready: every distfile must be downloaded and hashed",
        ));
    }
    let directory = backup_dir(&workspace.path);
    fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
    let backup_path = directory.join(format!("{}-{stamp}.template.bak", plan.package));
    fs::write(&backup_path, plan.old_template.as_bytes())?;
    // Atomic replacement in the same directory keeps the template readable if
    // anything interrupts the write.
    let temporary = plan.template_path.with_extension("voidforge-tmp");
    fs::write(&temporary, plan.new_template.as_bytes())?;
    if let Ok(metadata) = fs::metadata(&plan.template_path) {
        let _ = fs::set_permissions(&temporary, metadata.permissions());
    }
    fs::rename(&temporary, &plan.template_path)?;
    Ok(Backup {
        package: plan.package.clone(),
        template_path: plan.template_path.clone(),
        backup_path,
        old_version: plan.old_version.clone(),
        new_version: plan.new_version.clone(),
    })
}

/// Restore the original template from a backup.
pub fn restore_backup(backup: &Backup) -> Result<()> {
    let content = fs::read_to_string(&backup.backup_path)?;
    let temporary = backup.template_path.with_extension("voidforge-tmp");
    fs::write(&temporary, content)?;
    if let Ok(metadata) = fs::metadata(&backup.template_path) {
        let _ = fs::set_permissions(&temporary, metadata.permissions());
    }
    fs::rename(&temporary, &backup.template_path)?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct StageOutcome {
    pub ok: bool,
    pub failed_stage: Option<String>,
    pub detail: String,
    /// xlint and static-validation findings collected before staging.
    pub findings: Vec<Finding>,
}

/// Run `xlint` and static validation on the freshly written template, then
/// `xbps-src fetch`, `extract` and `patch` in order. Everything is appended to
/// `log_path` so Diagnostics can analyze a failure with real line numbers.
/// Validation errors stop before fetch; xlint findings are reported alongside
/// a successful stage run.
pub fn run_prepare_stages(
    workspace: &Workspace,
    package: &str,
    flags: &BuildFlags,
    log_path: &Path,
) -> StageOutcome {
    let workspace_path = &workspace.path;
    let executable = workspace_path.join("xbps-src");
    let mut log = match File::create(log_path) {
        Ok(file) => file,
        Err(error) => {
            return StageOutcome {
                ok: false,
                failed_stage: Some("fetch".into()),
                detail: format!("could not create log: {error}"),
                findings: Vec::new(),
            }
        }
    };
    let template_label = format!("srcpkgs/{package}/template");
    let template_path = workspace_path
        .join("srcpkgs")
        .join(package)
        .join("template");
    let mut findings: Vec<Finding> = Vec::new();

    // xlint is advisory: record its messages as Diagnostics findings but do
    // not block fetch/extract/patch on style warnings.
    let _ = writeln!(log, "=> xlint {template_label}");
    match lint::run(workspace_path, package, lint::LintTarget::Template) {
        Ok(messages) => {
            for message in &messages {
                let _ = writeln!(log, "{}", message.raw);
            }
            let heading = format!("xlint {template_label}");
            findings.extend(
                lint::findings(&messages, &heading)
                    .into_iter()
                    .filter(|finding| finding.severity != Severity::Info),
            );
        }
        Err(error) => {
            let _ = writeln!(log, "xlint unavailable: {error}");
        }
    }

    // Static validation runs against the exact template that was written.
    let _ = writeln!(log, "=> validate {template_label}");
    let validation: Vec<Finding> = match fs::read_to_string(&template_path) {
        Ok(text) => match package::parse_template_text(&template_path, &text) {
            Ok(info) => template::validate(&info, workspace)
                .into_iter()
                .filter(|finding| finding.severity != Severity::Info)
                .collect(),
            Err(error) => vec![Finding::error("template parse failed", error.to_string())],
        },
        Err(error) => vec![Finding::error(
            "template could not be read",
            error.to_string(),
        )],
    };
    for finding in &validation {
        let line = finding.line.filter(|line| *line > 0).unwrap_or(1);
        let _ = writeln!(
            log,
            "{template_label}:{line}: {}: {}",
            finding.title, finding.detail
        );
    }
    let validation_error = validation
        .iter()
        .find(|finding| finding.severity == Severity::Error)
        .cloned();
    findings.extend(validation);
    if let Some(error) = validation_error {
        let _ = log.flush();
        return StageOutcome {
            ok: false,
            failed_stage: Some("validate".into()),
            detail: error.detail.clone(),
            findings,
        };
    }

    for stage in ["fetch", "extract", "patch"] {
        let _ = writeln!(log, "=> xbps-src {stage} {package}");
        let _ = log.flush();
        let output = Command::new(&executable)
            .current_dir(workspace_path)
            .arg("-j")
            .arg("1")
            .args(flags.args())
            .arg(stage)
            .arg(package)
            .output();
        match output {
            Ok(output) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let _ = log.write_all(stdout.as_bytes());
                let _ = log.write_all(stderr.as_bytes());
                let _ = log.flush();
                if !output.status.success() {
                    let detail = stderr
                        .lines()
                        .chain(stdout.lines())
                        .rev()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("command failed")
                        .trim()
                        .to_string();
                    return StageOutcome {
                        ok: false,
                        failed_stage: Some(stage.into()),
                        detail,
                        findings,
                    };
                }
            }
            Err(error) => {
                let _ = writeln!(log, "ERROR: could not run xbps-src: {error}");
                let _ = log.flush();
                return StageOutcome {
                    ok: false,
                    failed_stage: Some(stage.into()),
                    detail: error.to_string(),
                    findings,
                };
            }
        }
    }
    StageOutcome {
        ok: true,
        failed_stage: None,
        detail: "xlint, validation, fetch, extract and patch completed".into(),
        findings,
    }
}

/// Standard commit message for a package update.
pub fn commit_message(package: &str, version: &str) -> String {
    format!("{package}: update to {version}")
}

/// Convenience for tests and callers that only need the rewritten template.
pub fn rewritten_template(info: &TemplateInfo, new_version: &str) -> String {
    let v = new_version.trim();
    let mut text = template_edit::set_scalar(&info.raw, "version", v);
    text = template_edit::set_scalar(&text, "revision", "1");
    let old = info.version().unwrap_or("");
    let raw_tokens = template_edit::raw_words(&info.raw, "distfiles");
    if !raw_tokens.is_empty() {
        let rewritten: Vec<String> = raw_tokens
            .iter()
            .map(|token| rewrite_token(token, old, v).0)
            .collect();
        text = template_edit::set_list(&text, "distfiles", &rewritten);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package;
    use std::collections::HashMap;

    fn sha(data: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    const TEMPLATE: &str = r#"# Template file for 'foo'
pkgname=foo
version=1.2.3
revision=4
short_desc="Foo tool"
maintainer="A <a@example.com>"
license="MIT"
homepage="https://example.com/foo"
distfiles="https://example.com/foo-1.2.3.tar.gz>foo-1.2.3.tar.gz \
 https://example.com/foo-extra-${version}.tar.gz"
checksum="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \
 bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
build_style=gnu-configure

post_install() {
	version=do-not-touch
}
"#;

    fn unique(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("vf-wizard-{tag}-{}-{id}", std::process::id()))
    }

    fn template_info() -> TemplateInfo {
        let dir = unique("tpl");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("template");
        fs::write(&path, TEMPLATE).unwrap();
        package::parse_template(&path).unwrap()
    }

    fn tar_bytes() -> Vec<u8> {
        let dir = unique("tar");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("foo-2.0.0")).unwrap();
        fs::write(dir.join("foo-2.0.0/README"), b"hello update").unwrap();
        let tarball = dir.join("foo-2.0.0.tar.gz");
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&tarball)
            .arg("-C")
            .arg(&dir)
            .arg("foo-2.0.0")
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = fs::read(&tarball).unwrap();
        let _ = fs::remove_dir_all(&dir);
        bytes
    }

    #[test]
    fn cleans_common_tag_shapes() {
        assert_eq!(clean_version("foo", "v1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(clean_version("foo", "foo-1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(clean_version("foo", "foo-v2.0").as_deref(), Some("2.0"));
        assert_eq!(clean_version("foo", "release-3.4").as_deref(), Some("3.4"));
        assert_eq!(clean_version("foo", "nightly"), None);
    }

    #[test]
    fn rewrites_urls_with_version_variables_and_renames() {
        let (token, url, filename, rewritten, uses_var, missing) = rewrite_token(
            "https://example.com/foo-1.2.3.tar.gz>foo-1.2.3.tar.gz",
            "1.2.3",
            "2.0.0",
        );
        assert_eq!(
            token,
            "https://example.com/foo-2.0.0.tar.gz>foo-2.0.0.tar.gz"
        );
        assert_eq!(url, "https://example.com/foo-2.0.0.tar.gz");
        assert_eq!(filename, "foo-2.0.0.tar.gz");
        assert!(rewritten && !uses_var && !missing);

        let (token, url, filename, rewritten, uses_var, missing) = rewrite_token(
            "https://example.com/foo-extra-${version}.tar.gz",
            "1.2.3",
            "2.0.0",
        );
        assert_eq!(token, "https://example.com/foo-extra-${version}.tar.gz");
        assert_eq!(url, "https://example.com/foo-extra-2.0.0.tar.gz");
        assert_eq!(filename, "foo-extra-2.0.0.tar.gz");
        assert!(!rewritten && uses_var && !missing);

        let (token, _, _, rewritten, uses_var, missing) =
            rewrite_token("https://example.com/static.tar.gz", "1.2.3", "2.0.0");
        assert_eq!(token, "https://example.com/static.tar.gz");
        assert!(!rewritten && !uses_var && missing);
    }

    #[test]
    fn builds_a_complete_plan_with_checksums_and_preserves_functions() {
        let info = template_info();
        let workspace = unique("ws");
        let _ = fs::remove_dir_all(&workspace);
        let data_dir = unique("data");
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).unwrap();
        let payload = tar_bytes();
        let plain = b"plain distfile".to_vec();
        let tar_path = data_dir.join("foo-2.0.0.tar.gz");
        let plain_path = data_dir.join("extra-2.0.0.tar.gz");
        fs::write(&tar_path, &payload).unwrap();
        fs::write(&plain_path, &plain).unwrap();

        let plan = prepare_with(&workspace, &info, "2.0.0", |prepared, index| {
            assert_eq!(prepared.get("version"), Some("2.0.0"));
            assert_eq!(prepared.list("distfiles").len(), 2);
            Ok(if index == 0 {
                tar_path.clone()
            } else {
                plain_path.clone()
            })
        })
        .unwrap();
        assert!(plan.ready, "errors: {:?}", plan.errors);
        assert_eq!(plan.new_version, "2.0.0");
        assert_eq!(plan.new_revision, "1");
        assert_eq!(plan.commit_message, "foo: update to 2.0.0");
        assert_eq!(plan.distfiles.len(), 2);
        // The first checksum was a plain file hash, the second had no `@`
        // prefix either (old checksums were plain hex).
        assert_eq!(
            plan.distfiles[0].new_checksum.as_deref(),
            Some(sha(&payload).as_str())
        );
        assert_eq!(
            plan.distfiles[1].new_checksum.as_deref(),
            Some(sha(&plain).as_str())
        );
        assert_eq!(
            plan.distfiles[0].new_token,
            "https://example.com/foo-2.0.0.tar.gz>foo-2.0.0.tar.gz"
        );
        assert_eq!(
            plan.distfiles[1].new_token,
            "https://example.com/foo-extra-${version}.tar.gz"
        );

        assert!(plan.new_template.contains("version=2.0.0\n"));
        assert!(plan.new_template.contains("revision=1\n"));
        assert!(plan.new_template.contains("foo-2.0.0.tar.gz"));
        assert!(plan.new_template.contains("${version}"));
        assert!(plan.new_template.contains(&sha(&plain)));
        assert!(plan.new_template.contains("version=do-not-touch"));
        assert!(plan.new_template.contains("# Template file for 'foo'"));
        // Preview includes every section.
        let preview = plan.preview();
        assert!(preview.contains("Version     1.2.3 -> 2.0.0"));
        assert!(preview.contains("Revision    4 -> 1"));
        assert!(preview.contains("Commit      foo: update to 2.0.0"));
        assert!(preview.contains("[uses ${version}]"));
        let _ = fs::remove_dir_all(&workspace);
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn handles_at_checksums_by_hashing_archive_contents() {
        let mut vars = HashMap::new();
        vars.insert("pkgname".to_string(), "foo".to_string());
        vars.insert("version".to_string(), "1.0".to_string());
        vars.insert("revision".to_string(), "1".to_string());
        vars.insert(
            "distfiles".to_string(),
            "https://example.com/foo-${version}.tar.gz".to_string(),
        );
        vars.insert(
            "checksum".to_string(),
            format!("@{}\n{}", "a".repeat(64), "b".repeat(64)),
        );
        // Only the first checksum is an @checksum.
        vars.insert("checksum".to_string(), format!("@{}", "a".repeat(64)));
        let info = TemplateInfo {
            path: PathBuf::from("/tmp/foo/template"),
            raw: "pkgname=foo\nversion=1.0\nrevision=1\ndistfiles=\"https://example.com/foo-${version}.tar.gz\"\nchecksum=\"@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"\n".into(),
            vars,
            lines: HashMap::new(),
            functions: Vec::new(),
            line_count: 5,
        };
        let data_dir = unique("at");
        let _ = fs::remove_dir_all(&data_dir);
        fs::create_dir_all(&data_dir).unwrap();
        let archive = data_dir.join("foo-2.0.tar.gz");
        fs::write(&archive, tar_bytes()).unwrap();
        let workspace = data_dir.join("ws");
        let plan = prepare_with(&workspace, &info, "2.0", |_, _| Ok(archive.clone())).unwrap();
        assert!(plan.ready, "errors: {:?}", plan.errors);
        let checksum = plan.distfiles[0].new_checksum.clone().unwrap();
        assert!(checksum.starts_with('@'));
        assert_ne!(checksum, format!("@{}", sha(&fs::read(&archive).unwrap())));
        assert_eq!(checksum, format!("@{}", sha(b"hello update").as_str()));
        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn apply_plan_backs_up_and_restores() {
        let root = unique("apply");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/foo")).unwrap();
        fs::create_dir_all(root.join("hostdir")).unwrap();
        let template_path = root.join("srcpkgs/foo/template");
        fs::write(&template_path, TEMPLATE).unwrap();
        let info = package::parse_template(&template_path).unwrap();
        let plan = prepare_with(&root, &info, "9.9.9", |_, index| {
            let path = root.join(format!("file{index}"));
            fs::write(&path, b"data").unwrap();
            Ok(path)
        })
        .unwrap();
        let ws = Workspace {
            id: 1,
            name: "w".into(),
            path: root.clone(),
            branch: String::new(),
            remotes: Vec::new(),
            valid: true,
            created_at: String::new(),
        };
        // Stale plan detection.
        let mut stale = plan.clone();
        stale.old_template.push_str("# changed\n");
        assert!(apply_plan(&ws, &stale).is_err());

        let backup = apply_plan(&ws, &plan).unwrap();
        assert!(backup.backup_path.is_file());
        let written = fs::read_to_string(&template_path).unwrap();
        assert!(written.contains("version=9.9.9"));
        assert!(written.contains("version=do-not-touch"));

        restore_backup(&backup).unwrap();
        assert_eq!(fs::read_to_string(&template_path).unwrap(), TEMPLATE);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn prepare_rejects_bad_versions_and_reports_download_errors() {
        let info = template_info();
        let root = unique("err");
        assert!(prepare_with(&root, &info, "  ", |_, _| Ok(PathBuf::new())).is_err());
        assert!(prepare_with(&root, &info, "1.0 beta", |_, _| Ok(PathBuf::new())).is_err());
        let plan = prepare_with(&root, &info, "2.0", |_, _| Err(invalid("network down"))).unwrap();
        assert!(!plan.ready);
        assert_eq!(plan.errors.len(), 2);
        assert!(!plan.new_template.contains("version=1.2.3"));
        // The old checksum block is left alone until hashing succeeds.
        assert!(plan.new_template.contains("aaaaaaaaaaaaaaaa"));
    }

    #[cfg(unix)]
    #[test]
    fn stages_validate_then_run_fetch_extract_patch_with_flags() {
        use std::os::unix::fs::PermissionsExt;

        let root = unique("stages");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/foo")).unwrap();
        fs::write(
            root.join("srcpkgs/foo/template"),
            format!(
                "pkgname=foo\nversion=1.0\nrevision=1\nshort_desc=\"Foo tool\"\nmaintainer=\"A <a@example.com>\"\nlicense=\"MIT\"\nhomepage=\"https://example.com/foo\"\ndistfiles=\"https://example.com/foo-${{version}}.tar.gz\"\nchecksum=\"{}\"\nbuild_style=gnu-configure\n",
                "a".repeat(64)
            ),
        )
        .unwrap();
        let script = root.join("xbps-src");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> xbps-calls.txt\nprintf 'stage ok for %s\\n' \"$*\"\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let ws = Workspace {
            id: 1,
            name: "w".into(),
            path: root.clone(),
            branch: String::new(),
            remotes: Vec::new(),
            valid: true,
            created_at: String::new(),
        };
        let flags = BuildFlags {
            force: true,
            check: crate::models::CheckMode::Target,
            ..Default::default()
        };
        let log_path = root.join("wizard.log");
        let outcome = run_prepare_stages(&ws, "foo", &flags, &log_path);
        assert!(outcome.ok, "{}", outcome.detail);
        assert!(outcome.failed_stage.is_none());
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("=> xlint srcpkgs/foo/template"), "{log}");
        assert!(log.contains("=> validate srcpkgs/foo/template"), "{log}");
        assert!(log.contains("=> xbps-src fetch foo"), "{log}");
        assert!(log.contains("=> xbps-src extract foo"), "{log}");
        assert!(log.contains("=> xbps-src patch foo"), "{log}");
        assert!(log.contains("stage ok for"), "{log}");
        let calls = fs::read_to_string(root.join("xbps-calls.txt")).unwrap();
        // xlint itself may call `xbps-src show-var XBPS_DISTDIR`; the three
        // staging invocations must still be exact and in order.
        let stages: Vec<&str> = calls
            .lines()
            .filter(|line| !line.starts_with("show-var"))
            .collect();
        assert_eq!(
            stages,
            vec![
                "-j 1 -Q -f fetch foo",
                "-j 1 -Q -f extract foo",
                "-j 1 -Q -f patch foo",
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stages_stop_on_validation_errors_before_running_xbps_src() {
        let root = unique("stages-invalid");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/foo")).unwrap();
        fs::write(
            root.join("srcpkgs/foo/template"),
            "pkgname=foo\nversion=1.0\nrevision=1\nshort_desc=\"Foo\"\nmaintainer=\"A <a@example.com>\"\nlicense=\"MIT\"\nhomepage=\"https://example.com\"\ndistfiles=\"https://example.com/foo-${version}.tar.gz\"\nchecksum=\"not-a-hash\"\nbuild_style=gnu-configure\n",
        )
        .unwrap();
        let ws = Workspace {
            id: 1,
            name: "w".into(),
            path: root.clone(),
            branch: String::new(),
            remotes: Vec::new(),
            valid: true,
            created_at: String::new(),
        };
        let log_path = root.join("wizard.log");
        let outcome = run_prepare_stages(&ws, "foo", &BuildFlags::default(), &log_path);
        assert!(!outcome.ok);
        assert_eq!(outcome.failed_stage.as_deref(), Some("validate"));
        assert!(outcome
            .findings
            .iter()
            .any(|finding| finding.severity == Severity::Error
                && finding.title == "invalid checksum"));
        let log = fs::read_to_string(&log_path).unwrap();
        assert!(log.contains("=> validate srcpkgs/foo/template"), "{log}");
        assert!(log.contains("invalid checksum"), "{log}");
        assert!(!log.contains("=> xbps-src fetch"), "{log}");
        assert!(!root.join("xbps-calls.txt").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
