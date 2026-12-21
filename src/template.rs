use std::collections::HashSet;

use crate::models::{Finding, Severity, TemplateInfo, Workspace};
use crate::package::dependency_name;

const REQUIRED: [&str; 7] = [
    "pkgname",
    "version",
    "revision",
    "short_desc",
    "maintainer",
    "license",
    "homepage",
];

// Names from void-packages/common/build-style (without the .sh suffix),
// plus common aliases. Keeping this list in sync avoids false warnings on
// perfectly valid upstream templates.
const KNOWN_STYLES: &[&str] = &[
    "R-cran",
    "cabal",
    "cargo",
    "cmake",
    "configure",
    "fetch",
    "fetch-only",
    "gem",
    "gemspec",
    "gnu-configure",
    "gnu-makefile",
    "gnu",
    "go",
    "haskell-stack",
    "make",
    "meson",
    "meta",
    "perl-ModuleBuild",
    "perl-module",
    "python-module",
    "python2-module",
    "python3-module",
    "python3-pep517",
    "qmake",
    "raku-dist",
    "ruby-module",
    "scons",
    "sip-build",
    "slashpackage",
    "texmf",
    "tree-sitter",
    "void-cross",
    "waf",
    "waf3",
    "zig-build",
];

fn valid_maintainer(value: &str) -> bool {
    let Some(open) = value.rfind('<') else {
        return false;
    };
    let Some(close) = value.rfind('>') else {
        return false;
    };
    if open == 0 || close <= open + 1 || close + 1 != value.len() {
        return false;
    }
    let name = value[..open].trim();
    let email = &value[open + 1..close];
    if name.is_empty() || email.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.')
}

fn valid_homepage(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.contains('$') {
        return true;
    }
    trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("ftp://")
        || trimmed.starts_with("git://")
}

fn build_style_exists(workspace: &Workspace, style: &str) -> bool {
    workspace
        .path
        .join("common")
        .join("build-style")
        .join(format!("{style}.sh"))
        .is_file()
}

pub fn validate(info: &TemplateInfo, workspace: &Workspace) -> Vec<Finding> {
    let mut findings = Vec::new();
    for field in REQUIRED {
        let value = info.get(field).unwrap_or("").trim();
        let finding = if value.is_empty() {
            Finding::error(
                format!("missing {field}"),
                format!("Add a real value for {field} before running xbps-src"),
            )
        } else {
            Finding::info(format!("{field} present"), format!("{field} = {value}"))
        };
        findings.push(finding.at_line(*info.lines.get(field).unwrap_or(&0)));
    }

    let name = info.get("pkgname").unwrap_or("").trim();
    if !name.is_empty() && !crate::package::valid_name(name) {
        findings.push(
            Finding::error(
                "invalid pkgname",
                "Package names must contain only ASCII letters, digits, +, -, _ or .",
            )
            .at_line(*info.lines.get("pkgname").unwrap_or(&0)),
        );
    }

    if let Some(version) = info.version() {
        if version.is_empty() || version.contains(char::is_whitespace) {
            findings.push(
                Finding::error(
                    "suspicious version",
                    "version must be a single non-empty token",
                )
                .at_line(*info.lines.get("version").unwrap_or(&0)),
            );
        }
    }

    if let Some(revision) = info.get("revision") {
        if !revision.is_empty() && !revision.chars().all(|c| c.is_ascii_digit()) {
            findings.push(
                Finding::warning(
                    "unusual revision",
                    "revision is normally a positive integer",
                )
                .at_line(*info.lines.get("revision").unwrap_or(&0)),
            );
        } else if revision.trim() == "0" {
            findings.push(
                Finding::warning("zero revision", "revision normally starts at 1")
                    .at_line(*info.lines.get("revision").unwrap_or(&0)),
            );
        }
    }

    if let Some(desc) = info.get("short_desc") {
        let length = desc.chars().count();
        if length > 72 {
            findings.push(
                Finding::warning(
                    "short_desc is long",
                    format!("short_desc is {length} characters; keep it at 72 or fewer"),
                )
                .at_line(*info.lines.get("short_desc").unwrap_or(&0)),
            );
        }
    }

    if let Some(maintainer) = info.get("maintainer") {
        if !maintainer.trim().is_empty() && !valid_maintainer(maintainer) {
            findings.push(
                Finding::warning(
                    "unusual maintainer format",
                    "Use the form `Name <email@example.com>`",
                )
                .at_line(*info.lines.get("maintainer").unwrap_or(&0)),
            );
        }
    }

    if let Some(homepage) = info.get("homepage") {
        if !homepage.trim().is_empty() && !valid_homepage(homepage) {
            findings.push(
                Finding::warning("unusual homepage", "homepage is normally an http(s):// URL")
                    .at_line(*info.lines.get("homepage").unwrap_or(&0)),
            );
        }
    }

    let pkgname = info.get("pkgname").unwrap_or("").trim();
    if let Some(directory) = info
        .path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
    {
        if !pkgname.is_empty() && directory != pkgname {
            findings.push(
                Finding::warning(
                    "pkgname does not match directory",
                    format!("template is in srcpkgs/{directory} but pkgname is {pkgname}"),
                )
                .at_line(*info.lines.get("pkgname").unwrap_or(&0)),
            );
        }
    }

    if let Some(style) = info.get("build_style") {
        if !style.is_empty()
            && !build_style_exists(workspace, style)
            && !KNOWN_STYLES.contains(&style)
        {
            findings.push(Finding::warning(
                "unrecognized build_style",
                format!("Verify that {style} exists in common/build-style"),
            ));
        }
    }

    let has_distfiles = !info.list("distfiles").is_empty();
    let checksum = info.get("checksum").unwrap_or("").trim();
    if has_distfiles {
        if checksum.is_empty() {
            findings.push(
                Finding::error(
                    "missing checksum",
                    "distfiles are declared but checksum is empty",
                )
                .at_line(*info.lines.get("checksum").unwrap_or(&0)),
            );
        } else {
            // A checksum may be one hash for every distfile or one per
            // distfile. An `@` prefix asks xbps-src to hash archive contents.
            let invalid = checksum
                .split_whitespace()
                .filter(|token| !token.contains('$'))
                .find(|token| {
                    let hash = token.strip_prefix('@').unwrap_or(token);
                    hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit())
                });
            if let Some(token) = invalid {
                findings.push(
                    Finding::error(
                        "invalid checksum",
                        format!(
                            "`{token}` is not a 64-character SHA256 value (an optional @ prefix is allowed)"
                        ),
                    )
                    .at_line(*info.lines.get("checksum").unwrap_or(&0)),
                );
            }
            let declared = info.list("distfiles").len();
            let checksums = checksum
                .split_whitespace()
                .filter(|token| !token.contains('$'))
                .count();
            if declared > 1 && checksums > 0 && checksums != declared {
                findings.push(
                    Finding::warning(
                        "checksum count mismatch",
                        format!(
                            "{declared} distfiles are declared but {checksums} checksum(s) are present"
                        ),
                    )
                    .at_line(*info.lines.get("checksum").unwrap_or(&0)),
                );
            }
        }
    } else if !checksum.is_empty() {
        // R-cran templates get their distfiles from the build style, so the
        // checksum is correct even with no explicit `distfiles` assignment.
        if info.get("build_style") == Some("R-cran") {
            findings.push(Finding::info(
                "checksum from build style",
                "distfiles are supplied implicitly by the R-cran build style",
            ));
        } else {
            findings.push(Finding::warning(
                "checksum without distfiles",
                "No distfiles were declared for this checksum",
            ));
        }
    }

    if info.get("version").is_some_and(|value| value.contains('$')) {
        findings.push(Finding::warning(
            "unresolved variable",
            "version still contains a shell variable after expansion",
        ));
    }
    for field in ["pkgname", "distfiles", "checksum", "homepage"] {
        if let Some(value) = info.get(field) {
            if value.contains('$') {
                findings.push(
                    Finding::warning(
                        "unresolved variable",
                        format!("{field} still contains `$` after static expansion"),
                    )
                    .at_line(*info.lines.get(field).unwrap_or(&0)),
                );
            }
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    for kind in ["depends", "makedepends", "hostmakedepends", "checkdepends"] {
        let line = *info.lines.get(kind).unwrap_or(&0);
        for item in info.list(kind) {
            let dependency = dependency_name(&item);
            if dependency.is_empty() {
                continue;
            }
            let is_virtual = item.trim_start().starts_with("virtual?");
            if !seen.insert(format!("{kind}:{dependency}")) {
                findings.push(
                    Finding::warning(
                        "duplicate dependency",
                        format!("{dependency} appears more than once in {kind}"),
                    )
                    .at_line(line),
                );
            }
            // Virtual dependencies are satisfied by a provider's `provides`
            // field, so there is no srcpkgs directory to look for.
            if !is_virtual
                && dependency != name
                && !workspace.path.join("srcpkgs").join(&dependency).is_dir()
            {
                findings.push(
                    Finding::info(
                        "dependency not in repository",
                        format!("{dependency} is referenced by {kind} but has no srcpkgs entry; it may be installed or virtual"),
                    )
                    .at_line(line)
                    .with_evidence(dependency),
                );
            }
        }
    }

    // Duplicate detection already happened in the loop above; repeating it
    // here produced two identical warnings for every duplicated `depends` entry.

    let errors = findings
        .iter()
        .filter(|finding| finding.severity == Severity::Error)
        .count();
    findings.push(Finding::info(
        "static validation only",
        format!(
            "{} error(s); static checks cannot guarantee an xbps-src build succeeds",
            errors
        ),
    ));
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn template(text: &str) -> TemplateInfo {
        TemplateInfo {
            path: PathBuf::from("template"),
            raw: text.into(),
            vars: HashMap::from([
                ("pkgname".into(), "foo".into()),
                ("version".into(), "1.0".into()),
                ("revision".into(), "1".into()),
                ("short_desc".into(), "test".into()),
                ("maintainer".into(), "test <t@e>".into()),
                ("license".into(), "MIT".into()),
                ("homepage".into(), "https://example.com".into()),
            ]),
            lines: HashMap::new(),
            functions: vec![],
            line_count: 7,
        }
    }

    #[test]
    fn reports_missing_fields() {
        let workspace = Workspace {
            id: 0,
            name: "w".into(),
            path: PathBuf::from("/tmp/w"),
            branch: String::new(),
            remotes: vec![],
            valid: true,
            created_at: String::new(),
        };
        let findings = validate(&TemplateInfo::default(), &workspace);
        assert!(findings.iter().any(|f| f.title == "missing pkgname"));
    }

    #[test]
    fn accepts_complete_template() {
        let workspace = Workspace {
            id: 0,
            name: "w".into(),
            path: PathBuf::from("/tmp/w"),
            branch: String::new(),
            remotes: vec![],
            valid: true,
            created_at: String::new(),
        };
        let findings = validate(&template(""), &workspace);
        assert!(!findings.iter().any(|f| f.severity == Severity::Error));
    }

    #[test]
    fn accepts_contents_checksum_and_virtual_dependency() {
        let workspace = Workspace {
            id: 0,
            name: "w".into(),
            path: PathBuf::from("/tmp/w"),
            branch: String::new(),
            remotes: vec![],
            valid: true,
            created_at: String::new(),
        };
        let mut info = template("");
        info.vars.insert("distfiles".into(), "foo.tar.gz".into());
        info.vars.insert(
            "checksum".into(),
            "@aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        );
        info.vars.insert("depends".into(), "virtual?python3".into());
        let findings = validate(&info, &workspace);
        assert!(!findings.iter().any(|f| f.title == "invalid checksum"));
        assert!(!findings
            .iter()
            .any(|f| f.title == "dependency not in repository"));
    }
}
