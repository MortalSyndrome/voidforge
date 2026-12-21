//! Inspection helpers for built `.xbps` archives.
//!
//! `.xbps` files are zstd-compressed tarballs. Most systems have `7z` (7-Zip)
//! available, which can decode zstd; we pipe its output through `tar` to list
//! files and read `props.plist` / `files.plist`. Metadata queries use
//! `xbps-query` when the output directory has been indexed.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{invalid, Error, Result};
use crate::models::{OutputPackage, Workspace};
use crate::source;

fn seven_zip() -> &'static str {
    static FOUND: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        for candidate in ["7z", "7zz", "7za"] {
            if Command::new(candidate)
                .arg("i")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
            {
                return candidate;
            }
        }
        "7z"
    })
}

fn decompress_spawn(archive: &Path) -> Result<std::process::Child> {
    Command::new(seven_zip())
        .arg("e")
        .arg("-so")
        .arg(archive)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                invalid("7z (7-Zip) is required to inspect .xbps archives")
            } else {
                Error::Io(error)
            }
        })
}

/// List every member inside a `.xbps` archive.
pub fn archive_entries(archive: &Path) -> Result<Vec<String>> {
    let mut seven = decompress_spawn(archive)?;
    let stdout = seven
        .stdout
        .take()
        .ok_or_else(|| invalid("could not read 7z output"))?;
    let tar = Command::new("tar")
        .args(["-tf", "-"])
        .stdin(Stdio::from(stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let output = tar.wait_with_output()?;
    let _ = seven.wait();
    if !output.status.success() {
        return Err(invalid(format!(
            "could not list archive {} (is 7z able to decode zstd?)",
            archive.display()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.trim().trim_start_matches("./").to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

/// Read one member (for example `props.plist`) out of a `.xbps` archive.
pub fn archive_entry(archive: &Path, entry: &str) -> Result<String> {
    let mut seven = decompress_spawn(archive)?;
    let stdout = seven
        .stdout
        .take()
        .ok_or_else(|| invalid("could not read 7z output"))?;
    let mut tar = Command::new("tar")
        .args(["-xOf", "-", entry])
        .stdin(Stdio::from(stdout))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut bytes = Vec::new();
    if let Some(mut pipe) = tar.stdout.take() {
        let _ = pipe.read_to_end(&mut bytes);
    }
    let status = tar.wait()?;
    let _ = seven.wait();
    if !status.success() {
        return Err(invalid(format!(
            "archive {} has no readable `{entry}` member",
            archive.display()
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn decode_xml(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Read a scalar `<key>name</key><string>value</string>` from a plist.
pub fn plist_string(plist: &str, key: &str) -> Option<String> {
    let marker = format!("<key>{key}</key>");
    let after = plist.split_once(&marker)?.1;
    let rest = after.trim_start();
    if let Some(inner) = rest.strip_prefix("<string>") {
        let end = inner.find("</string>")?;
        return Some(decode_xml(inner[..end].trim()));
    }
    if let Some(inner) = rest.strip_prefix("<integer>") {
        let end = inner.find("</integer>")?;
        return Some(inner[..end].trim().to_string());
    }
    None
}

/// Read a `<key>name</key><array><string>...</string>...</array>` from a plist.
pub fn plist_array(plist: &str, key: &str) -> Vec<String> {
    let marker = format!("<key>{key}</key>");
    let Some((_, after)) = plist.split_once(&marker) else {
        return Vec::new();
    };
    let rest = after.trim_start();
    let Some(rest) = rest.strip_prefix("<array>") else {
        return Vec::new();
    };
    let Some(end) = rest.find("</array>") else {
        return Vec::new();
    };
    let body = &rest[..end];
    let mut values = Vec::new();
    let mut remaining = body;
    while let Some((_, after_open)) = remaining.split_once("<string>") {
        let Some((value, rest)) = after_open.split_once("</string>") else {
            break;
        };
        values.push(decode_xml(value.trim()));
        remaining = rest;
    }
    values
}

fn parse_pkgver(archive: &Path) -> String {
    let name = archive
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let stem = name.strip_suffix(".xbps").unwrap_or(name);
    // The archive name is `<pkgver>.<architecture>.xbps`; architectures never
    // contain a dot (x86_64, i686, aarch64, noarch, x86_64-musl, ...), so the
    // last dot separates the package version from the architecture.
    match stem.rsplit_once('.') {
        Some((pkgver, _arch)) => pkgver.to_string(),
        None => stem.to_string(),
    }
}

fn run_capture(program: &str, args: &[&str]) -> Option<(bool, String, String)> {
    let output = Command::new(program).args(args).output().ok()?;
    Some((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

fn query_metadata(repo: &Path, pkgver: &str) -> Option<String> {
    let repository = format!("--repository={}", repo.display());
    let (ok, stdout, stderr) = run_capture(
        "xbps-query",
        &[
            "-i",
            "-R",
            &repository,
            "-p",
            "pkgver,architecture,filename-size,installed_size,license,maintainer,run_depends,shlib-requires,shlib-provides,short_desc",
            "--",
            pkgver,
        ],
    )?;
    if ok && !stdout.is_empty() {
        Some(stdout)
    } else {
        let _ = stderr;
        None
    }
}

fn deps_diff(plist: &str, pkgname: &str) -> String {
    let deps = plist_array(plist, "run_depends");
    if deps.is_empty() {
        return "Dependencies  (none declared)".into();
    }
    let installed = Command::new("xbps-query")
        .args(["-p", "run_depends", "--", pkgname])
        .output()
        .ok();
    let installed_deps: Vec<String> = installed
        .filter(|output| output.status.success())
        .map(|output| {
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut text = String::from("Dependencies\n");
    for dep in &deps {
        let marker = if installed_deps.is_empty() {
            "built-only"
        } else if installed_deps.iter().any(|installed| installed == dep) {
            "same"
        } else if installed_deps.iter().any(|installed| {
            let name = crate::package::dependency_name(dep);
            crate::package::dependency_name(installed) == name
        }) {
            "different version"
        } else {
            "new"
        };
        text.push_str(&format!("  {dep:<32} {marker}\n"));
    }
    text
}

/// Build a full report for one built output package.
pub fn xbps_report(workspace: &Workspace, package: &OutputPackage) -> String {
    let _ = workspace;
    let mut text = String::new();
    text.push_str(&format!("Package     {}\n", package.name));
    text.push_str(&format!("Version     {}\n", package.version));
    text.push_str(&format!("Location    {}\n", package.location));
    text.push_str(&format!("Path        {}\n", package.path.display()));
    text.push_str(&format!("Size        {} bytes\n", package.size));
    match source::file_sha256(&package.path) {
        Ok(hash) => text.push_str(&format!("SHA-256     {hash}\n")),
        Err(error) => text.push_str(&format!("SHA-256     unavailable ({error})\n")),
    }
    text.push('\n');

    let pkgver = parse_pkgver(&package.path);
    let repo = package
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    text.push_str(&format!("Archive member check (pkgver {pkgver})\n"));
    match archive_entries(&package.path) {
        Ok(entries) => {
            let payload: Vec<&String> = entries
                .iter()
                .filter(|entry| {
                    !matches!(
                        entry.as_str(),
                        "props.plist"
                            | "files.plist"
                            | "INSTALL"
                            | "REMOVE"
                            | "INSTALL.msg"
                            | "REMOVE.msg"
                    )
                })
                .collect();
            text.push_str(&format!(
                "  {} member(s) in archive, {} payload file(s)\n",
                entries.len(),
                payload.len()
            ));
            for entry in payload.iter().take(40) {
                text.push_str(&format!("  {entry}\n"));
            }
            if payload.len() > 40 {
                text.push_str(&format!("  ... {} more\n", payload.len() - 40));
            }
        }
        Err(error) => text.push_str(&format!("  ERROR: {error}\n")),
    }
    text.push('\n');

    text.push_str("Metadata (xbps-query)\n");
    match query_metadata(&repo, &pkgver) {
        Some(metadata) => {
            for line in metadata.lines() {
                text.push_str(&format!("  {line}\n"));
            }
        }
        None => {
            text.push_str(
                "  repository index not available; run :release index (showing props.plist)\n",
            );
        }
    }
    text.push('\n');

    match archive_entry(&package.path, "./props.plist") {
        Ok(plist) => {
            text.push_str("props.plist\n");
            if let Some(pkgver) = plist_string(&plist, "pkgver") {
                text.push_str(&format!("  pkgver: {pkgver}\n"));
            }
            if let Some(arch) = plist_string(&plist, "architecture") {
                text.push_str(&format!("  architecture: {arch}\n"));
            }
            if let Some(size) = plist_string(&plist, "installed_size") {
                text.push_str(&format!("  installed_size: {size}\n"));
            }
            if let Some(desc) = plist_string(&plist, "short_desc") {
                text.push_str(&format!("  short_desc: {desc}\n"));
            }
            text.push('\n');
            text.push_str(&deps_diff(&plist, &package.name));
            let provides = plist_array(&plist, "provides");
            let shlib_provides = plist_array(&plist, "shlib-provides");
            let shlib_requires = plist_array(&plist, "shlib-requires");
            if !provides.is_empty() {
                text.push_str(&format!("Provides      {}\n", provides.join(", ")));
            }
            if !shlib_provides.is_empty() {
                text.push_str(&format!("shlib-provides {}\n", shlib_provides.join(", ")));
            }
            if !shlib_requires.is_empty() {
                text.push_str(&format!("shlib-requires {}\n", shlib_requires.join(", ")));
            }
        }
        Err(error) => text.push_str(&format!("props.plist    unavailable ({error})\n")),
    }
    text.push('\n');
    match archive_entry(&package.path, "./files.plist") {
        Ok(plist) => {
            let files = plist_array(&plist, "file");
            text.push_str(&format!(
                "files.plist\n  {} file/directory entries\n",
                files.len()
            ));
            for file in files.iter().take(30) {
                text.push_str(&format!("  {file}\n"));
            }
            if files.len() > 30 {
                text.push_str(&format!("  ... {} more\n", files.len() - 30));
            }
        }
        Err(_) => text.push_str("files.plist    unavailable\n"),
    }
    text
}

/// Inspect an arbitrary `.xbps` path (absolute or workspace-relative).
pub fn xbps_file_report(workspace: &Workspace, path: &Path) -> Result<String> {
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace.path.join(path)
    };
    let canonical = resolved
        .canonicalize()
        .map_err(|error| invalid(format!("cannot open {}: {error}", resolved.display())))?;
    if canonical.extension().and_then(|value| value.to_str()) != Some("xbps") {
        return Err(invalid("inspect file expects a .xbps archive"));
    }
    let package = OutputPackage {
        name: parse_pkgver(&canonical)
            .rsplit_once('-')
            .map(|(name, _)| name.to_string())
            .unwrap_or_else(|| parse_pkgver(&canonical)),
        version: parse_pkgver(&canonical),
        path: canonical.clone(),
        size: std::fs::metadata(&canonical)
            .map(|meta| meta.len())
            .unwrap_or(0),
        location: canonical
            .parent()
            .and_then(|parent| parent.strip_prefix(&workspace.path).ok())
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| ".".into()),
    };
    Ok(xbps_report(workspace, &package))
}

/// Result of a local install test.
#[derive(Clone, Debug)]
pub struct InstallTest {
    pub ok: bool,
    pub report: String,
}

/// Test-install a built package locally. First the dependency solver runs a
/// dry-run against host repositories; then a sandboxed install is attempted
/// into a throwaway root directory. Unmet base-system dependencies are
/// reported plainly rather than hidden.
pub fn local_install_test(
    workspace: &Workspace,
    package: &OutputPackage,
    sandbox_root: &Path,
) -> InstallTest {
    let repo = package
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.path.join("hostdir/binpkgs"));
    let repository = format!("--repository={}", repo.display());
    let mut report = String::new();
    report.push_str(&format!("Package     {}\n", package.name));
    report.push_str(&format!("Archive     {}\n", package.path.display()));
    report.push_str(&format!("Repository  {}\n\n", repo.display()));

    let _ = std::fs::remove_dir_all(sandbox_root);
    let mut ok = true;

    // 1. Solver dry-run against the host system's installed packages.
    let dry = run_capture(
        "xbps-install",
        &["-i", "-n", "-R", &repository, "-y", &package.name],
    );
    report.push_str("1. Solver dry-run against host packages\n");
    match &dry {
        Some((success, stdout, stderr)) => {
            report.push_str(&format!(
                "   xbps-install -i -n -R {} -y {}\n",
                repo.display(),
                package.name
            ));
            if !stdout.is_empty() {
                for line in stdout.lines() {
                    report.push_str(&format!("   {line}\n"));
                }
            }
            if !stderr.is_empty() {
                for line in stderr.lines() {
                    report.push_str(&format!("   {line}\n"));
                }
            }
            if !success {
                ok = false;
            }
        }
        None => {
            ok = false;
            report.push_str("   xbps-install is not available\n");
        }
    }
    report.push('\n');

    // 2. Sandbox install into a throwaway root directory.
    if std::fs::create_dir_all(sandbox_root).is_ok() {
        let root_arg = sandbox_root.to_string_lossy().into_owned();
        let installed = run_capture(
            "xbps-install",
            &[
                "-i",
                "-r",
                &root_arg,
                "-R",
                &repository,
                "-y",
                &package.name,
            ],
        );
        report.push_str("2. Sandbox install into an empty root\n");
        match &installed {
            Some((success, stdout, stderr)) => {
                report.push_str(&format!(
                    "   xbps-install -i -r {} -R {} -y {}\n",
                    sandbox_root.display(),
                    repo.display(),
                    package.name
                ));
                if !stdout.is_empty() {
                    for line in stdout.lines() {
                        report.push_str(&format!("   {line}\n"));
                    }
                }
                if !stderr.is_empty() {
                    for line in stderr.lines() {
                        report.push_str(&format!("   {line}\n"));
                    }
                }
                if *success {
                    let installed_bin = std::fs::read_dir(sandbox_root)
                        .map(|entries| entries.count())
                        .unwrap_or(0);
                    report.push_str(&format!(
                        "   installed into empty root; {installed_bin} top-level entries\n"
                    ));
                } else {
                    ok = false;
                    report.push_str(
                        "   Note: an empty root does not provide base libraries (for example glibc),\n   so dependency resolution can fail even for a valid package. The dry-run above\n   and the archive inspection confirm the package itself.\n",
                    );
                }
            }
            None => {
                ok = false;
                report.push_str("   xbps-install is not available\n");
            }
        }
    } else {
        ok = false;
        report.push_str("2. Sandbox install — could not create the sandbox directory\n");
    }
    let _ = std::fs::remove_dir_all(sandbox_root);
    report.push('\n');
    report.push_str(if ok {
        "Result      PASS\n"
    } else {
        "Result      NEEDS ATTENTION (see notes above)\n"
    });
    InstallTest { ok, report }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROPS: &str = r#"<?xml version="1.0"?><plist><dict>
<key>pkgname</key><string>hello</string>
<key>pkgver</key><string>hello-2.12.3_1</string>
<key>run_depends</key><array><string>glibc&gt;=2.41_1</string><string>foo</string></array>
<key>shlib-requires</key><array><string>libc.so.6</string></array>
</dict></plist>"#;

    #[test]
    fn parses_plist_scalars_and_arrays() {
        assert_eq!(plist_string(PROPS, "pkgname").as_deref(), Some("hello"));
        assert_eq!(
            plist_string(PROPS, "pkgver").as_deref(),
            Some("hello-2.12.3_1")
        );
        assert_eq!(
            plist_array(PROPS, "run_depends"),
            vec!["glibc>=2.41_1".to_string(), "foo".to_string()]
        );
        assert_eq!(plist_array(PROPS, "shlib-requires"), vec!["libc.so.6"]);
        assert!(plist_array(PROPS, "missing").is_empty());
    }

    #[test]
    fn extracts_pkgver_from_archive_names() {
        assert_eq!(
            parse_pkgver(Path::new("/x/hello-2.12.3_1.x86_64.xbps")),
            "hello-2.12.3_1"
        );
        assert_eq!(
            parse_pkgver(Path::new("/x/python3-foo-1.0_12.noarch.xbps")),
            "python3-foo-1.0_12"
        );
    }
}
