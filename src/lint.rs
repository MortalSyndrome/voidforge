//! Official `xlint` integration.
//!
//! Void's `xlint` script scans a template for common packaging mistakes and
//! prints `argument:line: message` lines. VoidForge runs it, parses those
//! messages into [`Finding`]s with real line numbers, and surfaces them on the
//! Diagnostics screen.

use std::path::Path;
use std::process::Command;

use crate::error::{invalid, Error, Result};
use crate::models::{Finding, Severity};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LintMessage {
    pub file: String,
    pub line: usize,
    pub message: String,
    pub raw: String,
}

/// Which template set `xlint` should inspect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LintTarget {
    /// `xlint srcpkgs/<pkg>/template`
    Template,
    /// `xlint :<pkg>` — the template as staged in the git index
    Staged,
    /// `xlint :` — every template staged in the git index
    AllStaged,
}

/// Parse `xlint` output into structured messages. Paths may contain dots,
/// dashes and slashes; messages follow the second colon after the line number.
pub fn parse_xlint(output: &str) -> Vec<LintMessage> {
    let mut messages = Vec::new();
    for raw in output.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if let Some(message) = parse_line(line) {
            messages.push(message);
        } else {
            messages.push(LintMessage {
                file: String::new(),
                line: 0,
                message: line.trim().to_string(),
                raw: line.to_string(),
            });
        }
    }
    messages
}

fn parse_line(line: &str) -> Option<LintMessage> {
    // Find the first `:<digits>:` or `:<digits>, <digits>: ...` group.
    let bytes = line.as_bytes();
    let mut colon = None;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b':' {
            let rest = &line[index + 1..];
            let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
            if !digits.is_empty() {
                let after = &rest[digits.len()..];
                if after.starts_with(':') || after.starts_with(", ") {
                    colon = Some((index, digits));
                    break;
                }
            }
        }
    }
    let (index, digits) = colon?;
    let file = line[..index].to_string();
    let line_number: usize = digits.parse().unwrap_or(0);
    let rest = &line[index + 1 + digits.len()..];
    let message = if let Some(after) = rest.strip_prefix(':') {
        after.trim().to_string()
    } else if let Some(after) = rest.strip_prefix(", ") {
        // Multiple line numbers: `file:4, 7: message`; keep the first.
        after
            .split_once(':')
            .map(|(_, message)| message.trim().to_string())
            .unwrap_or_else(|| after.trim().to_string())
    } else {
        rest.trim().to_string()
    };
    Some(LintMessage {
        file,
        line: line_number,
        message,
        raw: line.to_string(),
    })
}

fn xlint_argument(package: &str, target: LintTarget) -> String {
    match target {
        LintTarget::Template => format!("srcpkgs/{package}/template"),
        LintTarget::Staged => format!(":{package}"),
        LintTarget::AllStaged => ":".into(),
    }
}

/// Run `xlint` inside a void-packages workspace and return its parsed output.
/// An exit code of 1 simply means lint findings were reported; only missing
/// binaries or unexpected failures become errors.
pub fn run(workspace: &Path, package: &str, target: LintTarget) -> Result<Vec<LintMessage>> {
    let argument = xlint_argument(package, target);
    let output = Command::new("xlint")
        .arg(&argument)
        .current_dir(workspace)
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                invalid("xlint is not installed or not on PATH")
            } else {
                Error::Io(error)
            }
        })?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let messages = parse_xlint(&stdout);
    if messages.is_empty() && !output.status.success() && !stderr.is_empty() {
        return Err(invalid(format!("xlint: {stderr}")));
    }
    if messages.is_empty() && !stderr.is_empty() && !output.status.success() {
        return Err(invalid(format!("xlint: {stderr}")));
    }
    Ok(messages)
}

/// Convert lint messages into diagnostics findings with line numbers.
pub fn findings(messages: &[LintMessage], heading: &str) -> Vec<Finding> {
    let mut findings: Vec<Finding> = messages
        .iter()
        .map(|message| {
            let title = if message.message.chars().count() > 60 {
                let short: String = message.message.chars().take(57).collect();
                format!("xlint: {short}...")
            } else if message.message.is_empty() {
                "xlint message".to_string()
            } else {
                format!("xlint: {}", message.message)
            };
            let detail = if message.line > 0 {
                format!("{} (line {})", message.message, message.line)
            } else {
                message.message.clone()
            };
            let mut finding = Finding::warning(title, detail).with_evidence(message.raw.clone());
            if message.line > 0 {
                finding = finding.at_line(message.line);
            }
            finding
        })
        .collect();
    if findings.is_empty() {
        findings.push(Finding::info(
            format!("{heading}: clean"),
            "xlint reported no issues".to_string(),
        ));
    }
    findings
}

/// Whether any finding in the set is a hard error.
pub fn has_errors(findings: &[Finding]) -> bool {
    findings
        .iter()
        .any(|finding| finding.severity == Severity::Error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_xlint_lines() {
        let output = "srcpkgs/foo/template:1: Header should be: # Template file for 'foo'\n\
                      srcpkgs/foo/template:9: variable set to empty string: version=\n\
                      srcpkgs/foo/template:12: 'distfiles' defined more than once: previously on line(s) 4, 7\n";
        let messages = parse_xlint(output);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].file, "srcpkgs/foo/template");
        assert_eq!(messages[0].line, 1);
        assert_eq!(
            messages[0].message,
            "Header should be: # Template file for 'foo'"
        );
        assert_eq!(messages[1].line, 9);
        assert_eq!(
            messages[1].message,
            "variable set to empty string: version="
        );
        assert_eq!(messages[2].line, 12);
        assert!(messages[2].message.contains("defined more than once"));
    }

    #[test]
    fn converts_messages_to_findings_with_line_numbers() {
        let messages = parse_xlint("template:4: short_desc should start uppercase\n");
        let items = findings(&messages, "xlint");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].severity, Severity::Warning);
        assert_eq!(items[0].line, Some(4));
        assert!(items[0].detail.contains("short_desc"));
        let clean = findings(&[], "xlint");
        assert_eq!(clean[0].severity, Severity::Info);
    }

    #[test]
    fn builds_staged_arguments() {
        assert_eq!(
            xlint_argument("foo", LintTarget::Template),
            "srcpkgs/foo/template"
        );
        assert_eq!(xlint_argument("foo", LintTarget::Staged), ":foo");
        assert_eq!(xlint_argument("foo", LintTarget::AllStaged), ":");
    }
}
