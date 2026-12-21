//! Surgical edits to Void package templates.
//!
//! The update wizard and the built-in editor must change top-level
//! assignments (`version`, `revision`, `distfiles`, `checksum`, ...) without
//! disturbing comments, helper functions or subpackage functions. This module
//! tracks assignment spans at brace depth zero, including quoted and
//! backslash-continued values, and replaces only those spans.

use std::sync::OnceLock;

use regex::Regex;

fn assignment_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z_][A-Za-z0-9_]*)=(.*)$").unwrap())
}

fn function_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z0-9_]+)\(\)\s*\{").unwrap())
}

/// One top-level assignment in a template, in zero-based physical line numbers
/// (`start..=end`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssignmentSpan {
    pub key: String,
    pub start: usize,
    pub end: usize,
    /// Shell value after `=`, comments stripped, physical lines joined with a
    /// single space, line continuations removed. Quoting and `${...}` are
    /// preserved verbatim so callers can rewrite tokens without expanding
    /// template variables.
    pub value: String,
    /// Trailing `# comment` from the last physical line of the assignment.
    pub comment: Option<String>,
}

/// Strip an unquoted shell comment from one physical line, updating the
/// cross-line quote state. Returns `(code, comment)`.
fn split_comment(line: &str, quote: &mut Option<char>) -> (String, Option<String>) {
    let mut code = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' {
            code.push(ch);
            if index + 1 < chars.len() {
                index += 1;
                code.push(chars[index]);
            }
            index += 1;
            continue;
        }
        match *quote {
            Some(expected) => {
                code.push(ch);
                if ch == expected {
                    *quote = None;
                }
                index += 1;
            }
            None if ch == '\'' || ch == '"' => {
                *quote = Some(ch);
                code.push(ch);
                index += 1;
            }
            None if ch == '#' => {
                let comment: String = chars[index + 1..].iter().collect();
                return (code, Some(comment.trim_end().to_string()));
            }
            None => {
                code.push(ch);
                index += 1;
            }
        }
    }
    (code, None)
}

fn brace_delta(line: &str) -> i32 {
    let mut delta = 0;
    let mut quote = None;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        match quote {
            Some(expected) => {
                if ch == expected {
                    quote = None;
                }
            }
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == '{' => delta += 1,
            None if ch == '}' => delta -= 1,
            None => {}
        }
    }
    delta
}

fn trailing_backslashes(text: &str) -> usize {
    text.chars().rev().take_while(|ch| *ch == '\\').count()
}

/// Parse every top-level assignment span in a template.
pub fn assignment_spans(text: &str) -> Vec<AssignmentSpan> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut spans = Vec::new();
    let mut depth = 0i32;
    let mut continuing = false;
    let mut index = 0usize;
    while index < lines.len() {
        let raw_line = lines[index].trim_end_matches('\r');
        if continuing {
            continuing = false;
            index += 1;
            continue;
        }
        if depth > 0 {
            depth += brace_delta(raw_line);
            if depth < 0 {
                depth = 0;
            }
            index += 1;
            continue;
        }
        let trimmed = raw_line.trim_start();
        if function_regex().is_match(trimmed) {
            depth = brace_delta(raw_line).max(1);
            index += 1;
            continue;
        }
        let Some(captures) = assignment_regex().captures(trimmed) else {
            index += 1;
            continue;
        };
        let key = captures[1].to_string();
        let first_rest = captures[2].to_string();
        let start = index;
        let mut parts: Vec<String> = Vec::new();
        let mut comment: Option<String> = None;
        let mut line_quote: Option<char> = None;
        let mut first = true;
        loop {
            let current = lines[index].trim_end_matches('\r');
            let rest = if first {
                first = false;
                first_rest.as_str()
            } else {
                current.trim_start()
            };
            let (code, line_comment) = split_comment(rest, &mut line_quote);
            let code = code.trim_end();
            let (without_continuation, had_backslash) = if trailing_backslashes(code) % 2 == 1 {
                (code[..code.len().saturating_sub(1)].trim_end(), true)
            } else {
                (code, false)
            };
            let piece = without_continuation.trim();
            if !piece.is_empty() {
                parts.push(piece.to_string());
            }
            if line_comment.is_some() {
                comment = line_comment;
            }
            let quote_open = line_quote.is_some();
            if had_backslash || quote_open {
                index += 1;
                if index >= lines.len() {
                    break;
                }
            } else {
                break;
            }
        }
        spans.push(AssignmentSpan {
            key,
            start,
            end: index,
            value: parts.join(" "),
            comment,
        });
        index += 1;
    }
    spans
}

/// Raw shell value of a top-level assignment (quotes and `${...}` intact).
pub fn raw_assignment(text: &str, key: &str) -> Option<String> {
    assignment_spans(text)
        .into_iter()
        .find(|span| span.key == key)
        .map(|span| span.value)
}

/// Split a shell value into words, honouring single/double quotes and
/// backslash escapes while keeping `${...}` untouched.
pub fn split_words(raw: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut has_word = false;
    let mut quote: Option<char> = None;
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        match quote {
            Some(expected) => {
                if ch == '\\' && expected == '"' {
                    if let Some(next) = chars.get(index + 1) {
                        current.push(*next);
                        has_word = true;
                        index += 2;
                        continue;
                    }
                }
                if ch == expected {
                    quote = None;
                } else {
                    current.push(ch);
                }
                has_word = true;
            }
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                has_word = true;
            }
            None if ch == '\\' => {
                if let Some(next) = chars.get(index + 1) {
                    current.push(*next);
                    has_word = true;
                    index += 2;
                    continue;
                }
            }
            None if ch.is_whitespace() => {
                if has_word || !current.is_empty() {
                    words.push(std::mem::take(&mut current));
                    has_word = false;
                }
            }
            None => {
                current.push(ch);
                has_word = true;
            }
        }
        index += 1;
    }
    if has_word || !current.is_empty() {
        words.push(current);
    }
    words
}

/// Words of a raw assignment as the template author wrote them. Void templates
/// usually write multi-line lists as one quoted string
/// (`distfiles="url1 \\\n url2"`); the outer quotes are unwrapped and the
/// contents split, yielding the individual list entries.
pub fn raw_words(text: &str, key: &str) -> Vec<String> {
    let Some(value) = raw_assignment(text, key) else {
        return Vec::new();
    };
    let trimmed = value.trim();
    let inner = if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    split_words(inner)
}

/// Replace a top-level assignment, preserving the trailing comment and every
/// other line in the file. Missing assignments are inserted after the last
/// top-level assignment (or at the top when there is none).
pub fn set_assignment(text: &str, key: &str, raw_value: &str) -> String {
    let (trailing_newline, body) = match text.strip_suffix('\n') {
        Some(body) => (true, body),
        None => (false, text),
    };
    let mut lines: Vec<String> = body.split('\n').map(str::to_string).collect();
    let spans = assignment_spans(text);
    if let Some(span) = spans.iter().find(|span| span.key == key) {
        let replacement = match &span.comment {
            Some(comment) => format!("{key}={raw_value} #{comment}"),
            None => format!("{key}={raw_value}"),
        };
        lines.splice(span.start..=span.end, std::iter::once(replacement));
    } else {
        let insert_at = spans
            .iter()
            .map(|span| span.end + 1)
            .max()
            .unwrap_or_else(|| {
                if lines.len() == 1 && lines[0].is_empty() {
                    0
                } else {
                    // Insert before the first function when the template has
                    // functions but no assignments yet.
                    text.lines()
                        .position(|line| function_regex().is_match(line.trim_start()))
                        .unwrap_or(lines.len())
                }
            });
        lines.insert(insert_at, format!("{key}={raw_value}"));
    }
    let mut result = lines.join("\n");
    if trailing_newline {
        result.push('\n');
    }
    result
}

/// Quote a value for safe assignment when it contains shell metacharacters.
pub fn quote_value(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\'' | '\\' | '#' | ';' | '&'));
    if !needs_quotes {
        return value.to_string();
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Format a list value (`distfiles`, `checksum`, `depends`, ...) the way Void
/// templates normally write it.
pub fn format_list(words: &[String]) -> String {
    match words {
        [] => String::new(),
        [one] => quote_value(one),
        many => {
            let joined = many
                .iter()
                .map(|word| word.replace('"', "\\\""))
                .collect::<Vec<_>>()
                .join(" ");
            format!("\"{joined}\"")
        }
    }
}

/// Set a list assignment from individual words.
pub fn set_list(text: &str, key: &str, words: &[String]) -> String {
    set_assignment(text, key, &format_list(words))
}

/// Set a scalar assignment, preserving the original quoting style when the old
/// value was quoted.
pub fn set_scalar(text: &str, key: &str, value: &str) -> String {
    let formatted = match raw_assignment(text, key) {
        Some(old) if old.starts_with('"') => format!("\"{}\"", value.replace('"', "\\\"")),
        Some(old) if old.starts_with('\'') => format!("'{}'", value.replace('\'', "'\\''")),
        _ => quote_value(value),
    };
    set_assignment(text, key, &formatted)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"# Template file for 'foo'
pkgname=foo
version=1.0.0
revision=2
short_desc="Foo # not a comment"
maintainer="A <a@example.com>"
homepage="https://example.com"
license="MIT"
distfiles="https://example.com/foo-1.0.0.tar.gz>foo-1.0.0.tar.gz \
 https://example.com/extra-${version}.tar.gz"
checksum="aaaa \
 bbbb"
build_style=gnu-configure

# keep me
post_install() {
	version=local
	sed -i 's/foo/#foo/' "$DESTDIR/foo"
}

foo-devel_package() {
	depends="foo>=${version}_${revision}"
}
"#;

    #[test]
    fn finds_top_level_assignments_and_ignores_functions() {
        let spans = assignment_spans(SAMPLE);
        let keys: Vec<&str> = spans.iter().map(|span| span.key.as_str()).collect();
        assert!(keys.contains(&"pkgname"));
        assert!(keys.contains(&"distfiles"));
        assert_eq!(keys.iter().filter(|key| **key == "version").count(), 1);
        let version = spans.iter().find(|span| span.key == "version").unwrap();
        assert_eq!(version.value, "1.0.0");
        let distfiles = spans.iter().find(|span| span.key == "distfiles").unwrap();
        assert_eq!(distfiles.start, 8);
        assert_eq!(distfiles.end, 9);
        assert_eq!(
            distfiles.value,
            "\"https://example.com/foo-1.0.0.tar.gz>foo-1.0.0.tar.gz https://example.com/extra-${version}.tar.gz\""
        );
        let desc = spans.iter().find(|span| span.key == "short_desc").unwrap();
        assert_eq!(desc.value, "\"Foo # not a comment\"");
        assert!(desc.comment.is_none());
    }

    #[test]
    fn replaces_multiline_values_and_preserves_comments_and_functions() {
        let words = vec![
            "https://example.com/foo-2.0.0.tar.gz>foo-2.0.0.tar.gz".to_string(),
            "https://example.com/extra-2.0.0.tar.gz".to_string(),
        ];
        let updated = set_list(SAMPLE, "distfiles", &words);
        assert!(updated.contains(&format!("distfiles=\"{}\"", words.join(" "))));
        assert!(updated.contains("# keep me"));
        assert!(updated.contains("version=local"));
        assert!(updated.contains("post_install() {"));
        assert!(updated.contains("depends=\"foo>=${version}_${revision}\""));
        assert!(!updated.contains("extra-${version}"));
        let reparsed = assignment_spans(&updated);
        let distfiles = reparsed
            .iter()
            .find(|span| span.key == "distfiles")
            .unwrap();
        assert_eq!(distfiles.start, distfiles.end);
    }

    #[test]
    fn preserves_inline_comments_and_appends_missing_keys() {
        let text = "pkgname=foo # name\nversion=\"1.0\"\n";
        let updated = set_scalar(text, "version", "2.0");
        assert!(updated.contains("version=\"2.0\""));
        let updated = set_scalar(&updated, "revision", "1");
        assert!(updated.ends_with("revision=1\n"));
        let updated = set_assignment(&updated, "pkgname", "bar");
        assert!(updated.contains("pkgname=bar # name"));
    }

    #[test]
    fn splits_raw_words_without_expanding_variables() {
        let words = raw_words(SAMPLE, "distfiles");
        assert_eq!(words.len(), 2);
        assert_eq!(words[1], "https://example.com/extra-${version}.tar.gz");
        let words = split_words("a 'b c' \"d \\\"e\\\"\"");
        assert_eq!(words, vec!["a", "b c", "d \"e\""]);
    }
}
