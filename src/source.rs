use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::error::{invalid, Error, Result};
use crate::models::TemplateInfo;
use crate::utils::path::in_workspace;

#[derive(Clone, Debug)]
pub struct Distfile {
    pub filename: String,
    pub url: String,
    pub expected: Option<String>,
}

fn filename_from_url(url: &str) -> String {
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/');
    let name = path.rsplit('/').next().unwrap_or(path);
    if name.is_empty() {
        "source".to_string()
    } else {
        name.to_string()
    }
}

/// Void templates declare renamed distfiles as `URL>filename` (the upstream
/// URL first, then the local filename after `>`). Plain URLs use the last path
/// component as the filename.
pub fn distfiles(info: &TemplateInfo) -> Vec<Distfile> {
    let checksums: Vec<String> = info.list("checksum");
    info.list("distfiles")
        .into_iter()
        .enumerate()
        .map(|(index, token)| {
            let (url, filename) = match token.rsplit_once('>') {
                Some((url, name)) => {
                    let url = url.trim().to_string();
                    let name = name.trim();
                    let filename = if name.is_empty() || name.contains('/') || name.contains('\\') {
                        filename_from_url(&url)
                    } else {
                        name.to_string()
                    };
                    (url, filename)
                }
                None => {
                    let url = token.trim().to_string();
                    let filename = filename_from_url(&url);
                    (url, filename)
                }
            };
            Distfile {
                filename,
                url,
                expected: checksums.get(index).map(|value| value.to_string()),
            }
        })
        .collect()
}

pub fn cache_dir(workspace: &Path, info: &TemplateInfo) -> PathBuf {
    workspace.join("hostdir").join("sources").join(format!(
        "{}-{}",
        info.name(),
        info.get("version").unwrap_or("unknown")
    ))
}

fn sha256(path: &Path) -> Result<String> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Find a distfile without following symlinks or walking into a symlink loop.
/// Templates and cached trees are user-controlled data, so neither recursion
/// nor hashing may escape the cache directory.
fn find_file(root: &Path, name: &str) -> Option<PathBuf> {
    let mut visited = HashSet::new();
    find_file_inner(root, name, 0, &mut visited)
}

fn find_file_inner(
    root: &Path,
    name: &str,
    depth: usize,
    visited: &mut HashSet<PathBuf>,
) -> Option<PathBuf> {
    if depth > 8 || !visited.insert(root.canonicalize().ok()?) {
        return None;
    }
    let direct = root.join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&direct) {
        if meta.is_file() {
            return Some(direct);
        }
    }
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if let Some(found) = find_file_inner(&path, name, depth + 1, visited) {
                return Some(found);
            }
        } else if path.file_name().and_then(|value| value.to_str()) == Some(name) {
            return Some(path);
        }
    }
    None
}

/// Distfile names come from a template that may be edited by anyone. Never
/// let one escape the `hostdir/sources` cache directory.
fn safe_filename(name: &str) -> Result<&str> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(invalid(format!("unsafe distfile name: {name}")));
    }
    Ok(name)
}

/// Resolve the cache directory and make sure a symlinked template name cannot
/// turn it into a pointer outside the workspace.
fn safe_cache_dir(workspace: &Path, info: &TemplateInfo) -> Result<PathBuf> {
    let directory = cache_dir(workspace, info);
    std::fs::create_dir_all(&directory)?;
    let real = directory
        .canonicalize()
        .map_err(|_| invalid("could not resolve the source cache directory"))?;
    if !in_workspace(&real, workspace) {
        return Err(invalid("source cache escapes the workspace"));
    }
    Ok(real)
}

pub fn download(workspace: &Path, info: &TemplateInfo, index: usize) -> Result<PathBuf> {
    let files = distfiles(info);
    let item = files
        .get(index)
        .ok_or_else(|| invalid("distfile index is out of range"))?;
    let filename = safe_filename(&item.filename)?;
    let directory = safe_cache_dir(workspace, info)?;
    let destination = directory.join(filename);
    if let Ok(meta) = std::fs::symlink_metadata(&destination) {
        if meta.file_type().is_symlink() {
            return Err(invalid(format!(
                "refusing to write through a symlink: {}",
                destination.display()
            )));
        }
    }
    let output = Command::new("curl")
        .args([
            "-fL",
            "--retry",
            "2",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "-o",
        ])
        .arg(&destination)
        .arg("--")
        .arg(&item.url)
        .output()?;
    if !output.status.success() {
        return Err(Error::Command {
            cmd: format!("curl {}", item.url),
            message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            code: output.status.code(),
        });
    }
    Ok(destination)
}

pub fn verify(workspace: &Path, info: &TemplateInfo) -> Vec<(Distfile, Option<String>, bool)> {
    let directory = match safe_cache_dir(workspace, info) {
        Ok(directory) => directory,
        Err(_) => return Vec::new(),
    };
    distfiles(info)
        .into_iter()
        .map(|item| {
            let actual = find_file(&directory, &item.filename).and_then(|path| {
                let expected = item.expected.as_deref()?;
                if expected.starts_with('@') {
                    archive_contents_sha256(&path, &item.filename)
                } else {
                    sha256(&path).ok()
                }
            });
            let matches = match (&item.expected, &actual) {
                (Some(expected), Some(actual)) => {
                    let expected = expected.strip_prefix('@').unwrap_or(expected);
                    expected.eq_ignore_ascii_case(actual)
                }
                _ => false,
            };
            (item, actual, matches)
        })
        .collect()
}

/// SHA-256 of a file on disk.
pub fn file_sha256(path: &Path) -> Result<String> {
    sha256(path)
}

/// Hash a distfile already present in the workspace source cache. `contents`
/// selects Void's `@checksum` mode (hash the decompressed archive contents).
pub fn hash_distfile(
    workspace: &Path,
    info: &TemplateInfo,
    index: usize,
    contents: bool,
) -> Result<String> {
    let files = distfiles(info);
    let item = files
        .get(index)
        .ok_or_else(|| invalid("distfile index is out of range"))?;
    let filename = safe_filename(&item.filename)?;
    let directory = safe_cache_dir(workspace, info)?;
    let path = find_file(&directory, filename)
        .ok_or_else(|| invalid(format!("downloaded distfile not found: {filename}")))?;
    if contents {
        archive_contents_sha256(&path, filename)
            .ok_or_else(|| invalid(format!("could not hash archive contents: {filename}")))
    } else {
        sha256(&path)
    }
}

/// Stream an extractor's stdout into SHA-256. Void's `@checksum` hashes the
/// decompressed archive contents (the same pipeline as xbps-src's fetch hook).
pub fn archive_contents_sha256(path: &Path, filename: &str) -> Option<String> {
    let lower = filename.to_ascii_lowercase();
    let mut command = if lower.ends_with(".zip") {
        let mut cmd = Command::new("unzip");
        cmd.arg("-p").arg(path);
        cmd
    } else if lower.ends_with(".gz") && !lower.ends_with(".tar.gz") && !lower.ends_with(".tgz") {
        let mut cmd = Command::new("gzip");
        cmd.arg("-dc").arg(path);
        cmd
    } else if lower.ends_with(".bz2") && !lower.ends_with(".tar.bz2") && !lower.ends_with(".tbz") {
        let mut cmd = Command::new("bzip2");
        cmd.arg("-dc").arg(path);
        cmd
    } else if lower.ends_with(".patch") || lower.ends_with(".diff") || lower.ends_with(".txt") {
        return sha256(path).ok();
    } else {
        let mut cmd = Command::new("tar");
        cmd.arg("-xO").arg("-f").arg(path);
        cmd
    };
    command.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = stdout.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let status = child.wait().ok()?;
    if !status.success() {
        return None;
    }
    Some(
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

pub fn extract(workspace: &Path, info: &TemplateInfo, filename: &str) -> Result<PathBuf> {
    let filename = safe_filename(filename)?;
    let directory = safe_cache_dir(workspace, info)?;
    let archive = find_file(&directory, filename)
        .ok_or_else(|| invalid(format!("archive not found: {filename}")))?;
    let target = directory.join("extracted");
    std::fs::create_dir_all(&target)?;
    let is_zip = filename.to_ascii_lowercase().ends_with(".zip");
    let mut command = if is_zip {
        let mut cmd = Command::new("unzip");
        cmd.args(["-q", "-o"]).arg(&archive).arg("-d").arg(&target);
        cmd
    } else {
        let mut cmd = Command::new("tar");
        cmd.arg("-xf").arg(&archive).arg("-C").arg(&target);
        cmd
    };
    let output = command.output()?;
    if !output.status.success() {
        return Err(Error::Command {
            cmd: if is_zip {
                format!("unzip -o {}", archive.display())
            } else {
                format!("tar -xf {}", archive.display())
            },
            message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            code: output.status.code(),
        });
    }
    Ok(target)
}

fn github_segment(segment: &str) -> Result<&str> {
    let segment = segment.strip_suffix(".git").unwrap_or(segment);
    if segment.is_empty()
        || segment == "."
        || segment == ".."
        || !segment
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
    {
        return Err(invalid(format!("invalid GitHub URL segment: {segment}")));
    }
    Ok(segment)
}

pub fn github_latest(repo_url: &str) -> Result<String> {
    let trimmed = repo_url.trim_end_matches('/');
    let prefix = "https://github.com/";
    let path = trimmed
        .strip_prefix(prefix)
        .ok_or_else(|| invalid("expected a https://github.com/owner/repo URL"))?;
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 {
        return Err(invalid("GitHub URL must include owner and repository"));
    }
    let owner = github_segment(parts[0])?;
    let repo = github_segment(parts[1])?;
    let api = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let output = Command::new("curl")
        .args(["-fsSL", "--max-time", "20", &api])
        .output()?;
    if !output.status.success() {
        return Err(Error::Command {
            cmd: format!("curl {api}"),
            message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            code: output.status.code(),
        });
    }
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    value
        .get("tag_name")
        .and_then(|tag| tag.as_str())
        .map(str::to_string)
        .ok_or_else(|| invalid("GitHub response has no tag_name"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn rejects_unsafe_distfile_names() {
        assert!(safe_filename("foo.tar.gz").is_ok());
        assert!(safe_filename("../escape").is_err());
        assert!(safe_filename("a/b").is_err());
        assert!(safe_filename("..").is_err());
    }

    #[test]
    fn validates_github_segments() {
        assert_eq!(github_segment("void-linux").unwrap(), "void-linux");
        assert_eq!(
            github_segment("void-packages.git").unwrap(),
            "void-packages"
        );
        assert!(github_segment("..").is_err());
        assert!(github_segment("repo?x=1").is_err());
    }

    #[test]
    fn parses_renamed_distfile_url_then_filename() {
        let info = TemplateInfo {
            vars: HashMap::from([
                (
                    "distfiles".into(),
                    "https://example.com/archive/v1.0.tar.gz>renamed-1.0.tar.gz".into(),
                ),
                ("checksum".into(), "abc".into()),
            ]),
            ..Default::default()
        };
        let files = distfiles(&info);
        assert_eq!(files[0].filename, "renamed-1.0.tar.gz");
        assert_eq!(files[0].url, "https://example.com/archive/v1.0.tar.gz");
        assert_eq!(files[0].expected.as_deref(), Some("abc"));
    }

    #[test]
    fn derives_filename_from_plain_url() {
        let info = TemplateInfo {
            vars: HashMap::from([(
                "distfiles".into(),
                "https://example.com/releases/foo-1.2.tar.xz?download=1".into(),
            )]),
            ..Default::default()
        };
        let files = distfiles(&info);
        assert_eq!(files[0].filename, "foo-1.2.tar.xz");
        assert_eq!(
            files[0].url,
            "https://example.com/releases/foo-1.2.tar.xz?download=1"
        );
    }
}
