//! Upstream update detection.
//!
//! VoidForge can look at a package template, work out which upstream project it
//! comes from, ask that project for its latest release, and compare the two
//! versions. It also surfaces the declared distfile checksums (and whether they
//! are well-formed SHA-256 values) so a maintainer can see at a glance what a
//! version bump will need.
//!
//! The network access is deliberately small and bounded: a single `curl` call
//! per source with a hard timeout, exactly like the rest of the application.
//! Nothing here blocks the user interface; callers run it on a worker thread.

use std::cmp::Ordering;
use std::process::Command;

use crate::models::{ChecksumInfo, TemplateInfo, UpdateInfo, UpdateStatus};
use crate::source;

/// Split a GitHub URL (web, `git://`, or `git@host:` form) into `(owner, repo)`.
/// Returns `None` for anything that is not a GitHub repository URL.
pub fn github_owner_repo(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://github.com/")
        .or_else(|| trimmed.strip_prefix("http://github.com/"))
        .or_else(|| trimmed.strip_prefix("git://github.com/"))
        .or_else(|| trimmed.strip_prefix("git@github.com:"))
        .or_else(|| trimmed.strip_prefix("ssh://git@github.com/"))?;
    let path = rest.strip_suffix(".git").unwrap_or(rest);
    // Drop any trailing sub-path (tree/, releases/, blob/, ...) and query.
    let path = path.split(['?', '#']).next().unwrap_or(path);
    let mut parts = path.split('/').filter(|segment| !segment.is_empty());
    let owner = parts.next()?;
    let repo = parts.next()?;
    if valid_segment(owner) && valid_segment(repo) {
        Some((owner.to_string(), repo.to_string()))
    } else {
        None
    }
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

/// Best-effort extraction of the upstream GitHub repository from a template.
/// The `homepage` field wins; otherwise the first distfile hosted on GitHub is
/// used (many Void templates only set `homepage` to a docs page).
pub fn extract_github(info: &TemplateInfo) -> Option<String> {
    if let Some(home) = info.get("homepage") {
        if let Some((owner, repo)) = github_owner_repo(home) {
            return Some(format!("https://github.com/{owner}/{repo}"));
        }
    }
    for distfile in source::distfiles(info) {
        if let Some((owner, repo)) = github_owner_repo(&distfile.url) {
            return Some(format!("https://github.com/{owner}/{repo}"));
        }
    }
    None
}

/// Return the declared distfile checksums and whether each is a valid SHA-256
/// value. An `@` prefix (hash the archive contents) is accepted, matching
/// xbps-src and [`crate::template::validate`].
pub fn checksums(info: &TemplateInfo) -> Vec<ChecksumInfo> {
    source::distfiles(info)
        .into_iter()
        .map(|distfile| {
            let valid = distfile
                .expected
                .as_deref()
                .map(is_valid_sha256)
                .unwrap_or(false);
            ChecksumInfo {
                filename: distfile.filename,
                hash: distfile.expected,
                valid,
            }
        })
        .collect()
}

/// A well-formed checksum is 64 hexadecimal characters, optionally prefixed
/// with `@` to request hashing of the archive contents.
pub fn is_valid_sha256(value: &str) -> bool {
    let hash = value.strip_prefix('@').unwrap_or(value);
    hash.len() == 64 && hash.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// Ask GitHub for the latest release tag, falling back to the newest tag when a
/// project publishes no "latest" release. Returns `None` on any failure so the
/// caller can report an `Unknown` status instead of an error.
pub fn latest_github_version(repo_url: &str) -> Option<String> {
    let (owner, repo) = github_owner_repo(repo_url)?;
    let releases = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    if let Some(tag) = github_api_tag(&releases) {
        return Some(tag);
    }
    let tags = format!("https://api.github.com/repos/{owner}/{repo}/tags?per_page=1");
    github_api_tag(&tags)
}

/// Fetch a GitHub API endpoint and pull a version tag out of either a single
/// release object (`tag_name`) or an array of tags (`name`).
fn github_api_tag(api: &str) -> Option<String> {
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "20"])
        .arg(api)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    if let Some(tag) = value.get("tag_name").and_then(|tag| tag.as_str()) {
        return Some(tag.to_string());
    }
    if let Some(first) = value.as_array().and_then(|items| items.first()) {
        if let Some(name) = first.get("name").and_then(|name| name.as_str()) {
            return Some(name.to_string());
        }
    }
    None
}

/// Normalise a version or release tag for comparison. GitHub tags often look
/// like `v1.2.3`, `release-1.2.3` or `project-v1.2.3`; compare the version
/// portion that starts at the first digit. Pure text tags fall back to
/// case-insensitive text.
fn normalize_version(version: &str) -> String {
    let trimmed = version.trim().to_ascii_lowercase();
    if let Some(first_digit) = trimmed.find(|ch: char| ch.is_ascii_digit()) {
        trimmed[first_digit..].to_string()
    } else {
        trimmed
    }
}

/// Split a version into alternating digit / non-digit chunks (`1.2.3` →
/// `["1", ".", "2", ".", "3"]`).
fn version_chunks(version: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_is_digit: Option<bool> = None;
    for ch in version.chars() {
        let is_digit = ch.is_ascii_digit();
        if current_is_digit == Some(is_digit) {
            current.push(ch);
        } else {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            current.push(ch);
            current_is_digit = Some(is_digit);
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn is_numeric(chunk: &str) -> bool {
    chunk.chars().next().is_some_and(|ch| ch.is_ascii_digit())
}

/// Drop trailing zero numeric components (`1.0.0` == `1.0` == `1`) while
/// keeping meaningful suffixes such as `1.0-rc1` or `1.0.1`.
fn trim_trailing_zero_chunks(mut chunks: Vec<String>) -> Vec<String> {
    loop {
        while chunks.last().is_some_and(|chunk| !is_numeric(chunk)) {
            chunks.pop();
        }
        let is_zero = chunks
            .last()
            .is_some_and(|chunk| is_numeric(chunk) && chunk.chars().all(|ch| ch == '0'));
        if is_zero {
            chunks.pop();
            continue;
        }
        break;
    }
    chunks
}

/// Compare two version strings numerically where possible, so `1.2.10` is
/// newer than `1.2.9` and `1.0` equals `1.0.0`. Non-numeric chunks fall back
/// to case-insensitive lexical ordering.
pub fn compare_versions(left: &str, right: &str) -> Ordering {
    let left = trim_trailing_zero_chunks(version_chunks(&normalize_version(left)));
    let right = trim_trailing_zero_chunks(version_chunks(&normalize_version(right)));
    for (a, b) in left.iter().zip(right.iter()) {
        let ordering = if is_numeric(a) && is_numeric(b) {
            let a_num: u128 = a.parse().unwrap_or(0);
            let b_num: u128 = b.parse().unwrap_or(0);
            a_num.cmp(&b_num)
        } else {
            a.cmp(b)
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

/// Check one parsed template against its upstream project. This performs at most
/// one or two bounded network calls and is safe to run on a worker thread.
pub fn check(info: &TemplateInfo) -> UpdateInfo {
    let current_version = info.version().map(str::to_string);
    let homepage = info.get("homepage").map(str::to_string);
    let github_url = extract_github(info);
    let checksums = checksums(info);

    let mut status = UpdateStatus::Unknown;
    let mut latest_version = None;
    let mut detail = None;

    match &github_url {
        Some(repo) => match latest_github_version(repo) {
            Some(tag) => {
                latest_version = Some(tag.clone());
                if let Some(current) = &current_version {
                    status = match compare_versions(current, &tag) {
                        Ordering::Less => UpdateStatus::NeedsUpdate,
                        _ => UpdateStatus::UpToDate,
                    };
                } else {
                    detail = Some("template has no version field".into());
                }
            }
            None => {
                detail = Some("could not read the latest version from GitHub".into());
            }
        },
        None => {
            detail = Some("no GitHub repository found in the template".into());
        }
    }

    UpdateInfo {
        name: info.name(),
        current_version,
        latest_version,
        status,
        homepage,
        github_url,
        checksums,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn info(vars: &[(&str, &str)]) -> TemplateInfo {
        TemplateInfo {
            vars: vars
                .iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect::<HashMap<_, _>>(),
            ..Default::default()
        }
    }

    #[test]
    fn parses_github_urls() {
        assert_eq!(
            github_owner_repo("https://github.com/void-linux/void-packages"),
            Some(("void-linux".into(), "void-packages".into()))
        );
        assert_eq!(
            github_owner_repo("https://github.com/foo/bar.git"),
            Some(("foo".into(), "bar".into()))
        );
        assert_eq!(
            github_owner_repo("git@github.com:foo/bar.git"),
            Some(("foo".into(), "bar".into()))
        );
        assert_eq!(github_owner_repo("https://example.com/foo"), None);
    }

    #[test]
    fn extracts_github_from_homepage_then_distfiles() {
        let from_home = info(&[("homepage", "https://github.com/a/b")]);
        assert_eq!(
            extract_github(&from_home).as_deref(),
            Some("https://github.com/a/b")
        );

        let from_distfile = info(&[(
            "distfiles",
            "https://github.com/c/d/archive/x.tar.gz>x.tar.gz",
        )]);
        assert_eq!(
            extract_github(&from_distfile).as_deref(),
            Some("https://github.com/c/d")
        );
    }

    #[test]
    fn validates_checksums() {
        assert!(is_valid_sha256(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ));
        assert!(is_valid_sha256(
            "@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        ));
        assert!(!is_valid_sha256("abc"));
        assert!(!is_valid_sha256(
            "gggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggggg"
        ));
    }

    #[test]
    fn compares_versions_numerically() {
        assert_eq!(compare_versions("1.2.9", "1.2.10"), Ordering::Less);
        assert_eq!(compare_versions("v2.0", "1.9.9"), Ordering::Greater);
        assert_eq!(compare_versions("1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(compare_versions("1.0", "1.0.0"), Ordering::Equal);
        assert_eq!(compare_versions("release-1.2.3", "1.2.3"), Ordering::Equal);
        assert_eq!(compare_versions("proj-v2.0.1", "2.0.0"), Ordering::Greater);
        assert_eq!(compare_versions("1.2.3-rc1", "1.2.3"), Ordering::Greater);
    }

    #[test]
    fn collects_checksums_with_validity() {
        let valid = "a".repeat(64);
        let template = info(&[
            ("version", "1.0"),
            ("distfiles", "good.tar.gz bad.tar.gz none.tar.gz"),
            ("checksum", &format!("{valid} not-a-hash")),
        ]);
        let checksums = checksums(&template);
        assert_eq!(checksums.len(), 3);
        assert_eq!(checksums[0].filename, "good.tar.gz");
        assert!(checksums[0].valid);
        assert_eq!(checksums[1].filename, "bad.tar.gz");
        assert!(!checksums[1].valid);
        assert_eq!(checksums[2].filename, "none.tar.gz");
        assert!(checksums[2].hash.is_none());
        assert!(!checksums[2].valid);
    }

    #[test]
    fn check_without_github_is_unknown_and_offline() {
        let template = info(&[("pkgname", "offline"), ("version", "1.0")]);
        let result = check(&template);
        assert_eq!(result.name, "offline");
        assert_eq!(result.current_version.as_deref(), Some("1.0"));
        assert_eq!(result.status, UpdateStatus::Unknown);
        assert!(result.github_url.is_none());
        assert!(result.latest_version.is_none());
        assert!(result.detail.is_some());
    }
}
