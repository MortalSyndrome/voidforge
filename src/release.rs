use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{invalid, Error, Result};
use crate::models::{OutputPackage, Workspace};

pub fn output_dir(workspace: &Workspace) -> PathBuf {
    workspace.path.join("hostdir").join("binpkgs")
}

fn parse_filename(name: &str) -> (String, String) {
    let stem = name.strip_suffix(".xbps").unwrap_or(name);
    let without_arch = stem.rsplit_once('.').map(|(left, _)| left).unwrap_or(stem);
    let (name_version, revision) = match without_arch.rsplit_once('_') {
        Some((left, revision)) if revision.chars().all(|ch| ch.is_ascii_digit()) => {
            (left, revision)
        }
        _ => (without_arch, ""),
    };
    let package = name_version
        .rsplit_once('-')
        .filter(|(_, version)| version.chars().next().is_some_and(|ch| ch.is_ascii_digit()))
        .map(|(left, _)| left)
        .unwrap_or(name_version);
    let version_core = name_version
        .strip_prefix(&format!("{package}-"))
        .unwrap_or(name_version);
    let version = if revision.is_empty() {
        version_core.to_string()
    } else {
        format!("{version_core}_{revision}")
    };
    (package.to_string(), version)
}

fn collect_packages(
    root: &Path,
    current: &Path,
    depth: usize,
    packages: &mut Vec<OutputPackage>,
) -> Result<()> {
    if depth > 8 {
        return Ok(());
    }
    for entry in fs::read_dir(current)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_packages(root, &path, depth + 1, packages)?;
            continue;
        }
        if path.extension().and_then(|value| value.to_str()) != Some("xbps") {
            continue;
        }
        let filename = entry.file_name().to_string_lossy().into_owned();
        let (name, version) = parse_filename(&filename);
        let location = path
            .parent()
            .and_then(|parent| parent.strip_prefix(root).ok())
            .map(|relative| {
                if relative.as_os_str().is_empty() {
                    ".".to_string()
                } else {
                    relative.to_string_lossy().replace('\\', "/")
                }
            })
            .unwrap_or_else(|| ".".into());
        packages.push(OutputPackage {
            name,
            path: path.clone(),
            size: meta.len(),
            version,
            location,
        });
    }
    Ok(())
}

/// List every `.xbps` archive under `hostdir/binpkgs`, including per-PR and
/// per-branch subdirectories. Local builds frequently write into subdirectories
/// (for example `hostdir/binpkgs/pr64082/`), which the old top-level-only scan
/// silently missed.
pub fn list(workspace: &Workspace) -> Result<Vec<OutputPackage>> {
    let dir = output_dir(workspace);
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut packages = Vec::new();
    collect_packages(&dir, &dir, 0, &mut packages)?;
    packages.sort_by(|a, b| {
        a.location
            .cmp(&b.location)
            .then(a.name.cmp(&b.name))
            .then(a.version.cmp(&b.version))
            .then(a.path.cmp(&b.path))
    });
    Ok(packages)
}

/// Register packages in every directory that actually contains `.xbps` files.
/// Each directory is its own repository, so `xbps-rindex` is invoked once per
/// directory instead of on an empty top-level folder.
pub fn index(workspace: &Workspace) -> Result<String> {
    let packages = list(workspace)?;
    if packages.is_empty() {
        return Err(invalid(format!(
            "no .xbps packages found under {}",
            output_dir(workspace).display()
        )));
    }
    let root = output_dir(workspace);
    let mut groups: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for package in packages {
        if let Some(parent) = package.path.parent() {
            groups
                .entry(parent.to_path_buf())
                .or_default()
                .push(package.path);
        }
    }
    let mut reports = Vec::new();
    let mut total = 0usize;
    for (directory, mut archives) in groups {
        archives.sort();
        archives.dedup();
        total += archives.len();
        let absolute: Vec<String> = archives
            .iter()
            .map(|path| {
                path.canonicalize()
                    .unwrap_or_else(|_| path.clone())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        let output = Command::new("xbps-rindex")
            .arg("-a")
            .arg("-f")
            .args(&absolute)
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if !output.status.success()
            || stdout.contains("index: 0 packages registered")
            || stderr.contains("index: 0 packages registered")
        {
            return Err(Error::Command {
                cmd: format!(
                    "xbps-rindex -a -f ({} package(s) in {})",
                    archives.len(),
                    directory.display()
                ),
                message: format!("{stdout} {stderr}").trim().to_string(),
                code: output.status.code(),
            });
        }
        let relative = directory
            .strip_prefix(&root)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| ".".into());
        let detail = stdout
            .lines()
            .last()
            .filter(|line| !line.trim().is_empty())
            .unwrap_or("ok");
        reports.push(format!("{relative}: {detail}"));
    }
    Ok(format!(
        "indexed {total} package(s) across {} repositor{} ({})",
        reports.len(),
        if reports.len() == 1 { "y" } else { "ies" },
        reports.join("; ")
    ))
}

pub fn metadata(workspace: &Workspace, name: &str) -> Result<String> {
    let packages = list(workspace)?;
    let package = packages
        .iter()
        .find(|package| package.name == name)
        .ok_or_else(|| invalid(format!("built package not found: {name}")))?;
    let dir = package
        .path
        .parent()
        .ok_or_else(|| invalid("invalid package path"))?;
    let repo = format!("--repository={}", dir.display());
    let output = Command::new("xbps-query")
        .arg(&repo)
        .args([
            "-p",
            "pkgver,filename-size,architecture,license,short_desc",
            "--",
            name,
        ])
        .output()?;
    if !output.status.success() {
        return Err(Error::Command {
            cmd: format!("xbps-query {repo} {name}"),
            message: format!(
                "{} (run :release index first so this directory has a repository index)",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            code: output.status.code(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_filename() {
        let (name, version) = parse_filename("foo-1.2.3_1.x86_64.xbps");
        assert_eq!(name, "foo");
        assert_eq!(version, "1.2.3_1");
        let (name, version) = parse_filename("python3-foo_bar-1.2.3_2.noarch.xbps");
        assert_eq!(name, "python3-foo_bar");
        assert_eq!(version, "1.2.3_2");
    }

    #[test]
    fn lists_packages_in_nested_directories() {
        let base = std::env::temp_dir().join(format!("vf-release-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let binpkgs = base.join("hostdir/binpkgs");
        fs::create_dir_all(binpkgs.join("pr64082/bootstrap")).unwrap();
        fs::write(binpkgs.join("root-1.0_1.x86_64.xbps"), b"x").unwrap();
        fs::write(binpkgs.join("pr64082/fmt-12.1.0_1.x86_64.xbps"), b"xx").unwrap();
        fs::write(
            binpkgs.join("pr64082/bootstrap/cmake-4.1.2_1.x86_64.xbps"),
            b"xxx",
        )
        .unwrap();
        let workspace = Workspace {
            id: 0,
            name: "w".into(),
            path: base.clone(),
            branch: String::new(),
            remotes: vec![],
            valid: true,
            created_at: String::new(),
        };
        let listed = list(&workspace).unwrap();
        assert_eq!(listed.len(), 3);
        let fmt = listed.iter().find(|item| item.name == "fmt").unwrap();
        assert_eq!(fmt.location, "pr64082");
        assert_eq!(fmt.version, "12.1.0_1");
        let cmake = listed.iter().find(|item| item.name == "cmake").unwrap();
        assert_eq!(cmake.location, "pr64082/bootstrap");
        fs::remove_dir_all(&base).ok();
    }
}
