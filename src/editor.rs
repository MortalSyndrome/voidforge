//! Built-in text editor state for templates and patches.
//!
//! The buffer, undo/redo history, search and form-field mapping are pure data
//! structures so they can be unit-tested without a terminal. Rendering and key
//! handling live in the TUI modules.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{invalid, Result};
use crate::models::{Finding, TemplateInfo, Workspace};
use crate::package;
use crate::patches;
use crate::template;
use crate::template_edit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorKind {
    Template,
    Patch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    Raw,
    Form,
    Snippets,
    Search,
}

#[derive(Clone, Debug)]
struct Snapshot {
    lines: Vec<String>,
    cursor_line: usize,
    cursor_col: usize,
}

/// A multiline text buffer with a character-indexed cursor.
#[derive(Clone, Debug)]
pub struct TextBuffer {
    pub lines: Vec<String>,
    pub cursor_line: usize,
    pub cursor_col: usize,
}

impl TextBuffer {
    pub fn from_text(text: &str) -> Self {
        let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        Self {
            lines,
            cursor_line: 0,
            cursor_col: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn line(&self, index: usize) -> &str {
        self.lines.get(index).map(String::as_str).unwrap_or("")
    }

    pub fn clamp(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.cursor_line = self.cursor_line.min(self.lines.len() - 1);
        let len = self.lines[self.cursor_line].chars().count();
        self.cursor_col = self.cursor_col.min(len);
    }

    fn byte_at(&self, line: usize, col: usize) -> usize {
        self.line(line)
            .char_indices()
            .nth(col)
            .map(|(index, _)| index)
            .unwrap_or_else(|| self.line(line).len())
    }

    pub fn insert_char(&mut self, ch: char) {
        self.clamp();
        let byte = self.byte_at(self.cursor_line, self.cursor_col);
        self.lines[self.cursor_line].insert(byte, ch);
        self.cursor_col += 1;
    }

    pub fn insert_str(&mut self, text: &str) {
        for ch in text.chars() {
            if ch == '\n' {
                self.insert_newline_raw();
            } else if ch != '\r' {
                self.insert_char(ch);
            }
        }
    }

    fn insert_newline_raw(&mut self) {
        self.clamp();
        let byte = self.byte_at(self.cursor_line, self.cursor_col);
        let rest = self.lines[self.cursor_line].split_off(byte);
        self.cursor_line += 1;
        self.lines.insert(self.cursor_line, rest);
        self.cursor_col = 0;
    }

    /// Insert a newline carrying over the current line's indentation.
    pub fn insert_newline(&mut self) {
        self.clamp();
        let line = self.lines[self.cursor_line].clone();
        let indent: String = line
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .collect();
        let byte = self.byte_at(self.cursor_line, self.cursor_col);
        let rest = self.lines[self.cursor_line].split_off(byte);
        self.cursor_line += 1;
        self.lines
            .insert(self.cursor_line, format!("{indent}{rest}"));
        self.cursor_col = indent.chars().count();
    }

    pub fn insert_tab(&mut self) {
        self.insert_char('\t');
    }

    pub fn backspace(&mut self) {
        self.clamp();
        if self.cursor_col > 0 {
            let start = self.byte_at(self.cursor_line, self.cursor_col - 1);
            let end = self.byte_at(self.cursor_line, self.cursor_col);
            self.lines[self.cursor_line].replace_range(start..end, "");
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            let current = self.lines.remove(self.cursor_line);
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
            self.lines[self.cursor_line].push_str(&current);
        }
    }

    pub fn delete(&mut self) {
        self.clamp();
        let len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col < len {
            let start = self.byte_at(self.cursor_line, self.cursor_col);
            let end = self.byte_at(self.cursor_line, self.cursor_col + 1);
            self.lines[self.cursor_line].replace_range(start..end, "");
        } else if self.cursor_line + 1 < self.lines.len() {
            let next = self.lines.remove(self.cursor_line + 1);
            self.lines[self.cursor_line].push_str(&next);
        }
    }

    pub fn move_left(&mut self) {
        self.clamp();
        if self.cursor_col > 0 {
            self.cursor_col -= 1;
        } else if self.cursor_line > 0 {
            self.cursor_line -= 1;
            self.cursor_col = self.lines[self.cursor_line].chars().count();
        }
    }

    pub fn move_right(&mut self) {
        self.clamp();
        let len = self.lines[self.cursor_line].chars().count();
        if self.cursor_col < len {
            self.cursor_col += 1;
        } else if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
            self.cursor_col = 0;
        }
    }

    pub fn move_up(&mut self) {
        self.clamp();
        self.cursor_line = self.cursor_line.saturating_sub(1);
        self.clamp();
    }

    pub fn move_down(&mut self) {
        self.clamp();
        if self.cursor_line + 1 < self.lines.len() {
            self.cursor_line += 1;
        }
        self.clamp();
    }

    pub fn move_home(&mut self) {
        self.clamp();
        let line = &self.lines[self.cursor_line];
        self.cursor_col = line
            .chars()
            .take_while(|ch| *ch == ' ' || *ch == '\t')
            .count();
    }

    pub fn move_end(&mut self) {
        self.clamp();
        self.cursor_col = self.lines[self.cursor_line].chars().count();
    }

    pub fn move_page(&mut self, delta: isize, page: usize) {
        self.clamp();
        let step = page.max(1) as isize;
        let next = (self.cursor_line as isize + delta * step)
            .clamp(0, self.lines.len().saturating_sub(1) as isize);
        self.cursor_line = next as usize;
        self.clamp();
    }

    /// Find `query` at or after `(line, col)`. Returns the line and character
    /// column of the match start.
    pub fn find(&self, query: &str, from: (usize, usize)) -> Option<(usize, usize)> {
        if query.is_empty() {
            return None;
        }
        let query_chars: Vec<char> = query.chars().collect();
        let (start_line, start_col) = from;
        for (offset, line) in self.lines.iter().enumerate().skip(start_line) {
            let chars: Vec<char> = line.chars().collect();
            let begin = if offset == start_line {
                start_col.min(chars.len())
            } else {
                0
            };
            if chars.len() < query_chars.len() {
                continue;
            }
            for col in begin..=chars.len().saturating_sub(query_chars.len()) {
                if chars[col..col + query_chars.len()] == query_chars[..] {
                    return Some((offset, col));
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct FormField {
    pub key: &'static str,
    pub hint: &'static str,
    pub value: String,
    pub present: bool,
}

/// Fields exposed by the structured form editor.
pub const FORM_FIELDS: &[(&str, &str)] = &[
    ("pkgname", "package name"),
    ("version", "upstream version"),
    ("revision", "template revision (starts at 1)"),
    ("build_style", "xbps-src build style"),
    ("short_desc", "one-line description"),
    ("maintainer", "Name <email>"),
    ("license", "SPDX license expression"),
    ("homepage", "upstream URL"),
    ("distfiles", "source URLs (space separated)"),
    ("checksum", "SHA-256 per distfile (@ = archive contents)"),
    ("build_options", "declared build options"),
    ("build_options_default", "default enabled options"),
    ("depends", "runtime dependencies"),
    ("hostmakedepends", "host build dependencies"),
    ("makedepends", "target build dependencies"),
    ("checkdepends", "test dependencies"),
];

fn is_scalar_field(key: &str) -> bool {
    matches!(
        key,
        "pkgname" | "version" | "revision" | "build_style" | "maintainer" | "license" | "homepage"
    )
}

fn format_field(key: &str, value: &str) -> String {
    let trimmed = value.trim();
    if key == "short_desc" {
        if trimmed.is_empty() {
            return "\"\"".into();
        }
        return format!("\"{}\"", trimmed.replace('"', "\\\""));
    }
    if is_scalar_field(key) {
        return template_edit::quote_value(trimmed);
    }
    let words: Vec<String> = trimmed.split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        "\"\"".into()
    } else {
        template_edit::format_list(&words)
    }
}

fn parse_fields(text: &str, path: &Path) -> (Vec<FormField>, Option<TemplateInfo>) {
    let info = package::parse_template_text(path, text);
    let fields = FORM_FIELDS
        .iter()
        .map(|(key, hint)| {
            let raw = template_edit::raw_assignment(text, key).unwrap_or_default();
            let present = template_edit::raw_assignment(text, key).is_some();
            let value = info
                .as_ref()
                .ok()
                .and_then(|parsed| parsed.get(key))
                .map(str::to_string)
                .unwrap_or_else(|| template_edit::split_words(&raw).join(" "));
            FormField {
                key,
                hint,
                value,
                present,
            }
        })
        .collect();
    (fields, info.ok())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnippetSet {
    Template,
    Patch,
}

pub struct Snippet {
    pub name: &'static str,
    pub description: &'static str,
    pub body: &'static str,
}

pub const TEMPLATE_SNIPPETS: &[Snippet] = &[
    Snippet {
        name: "Subpackage function",
        description: "Create a <pkgname>-tools_package() stub",
        body: "{pkgname}-tools_package() {\n\tpkgdesc=\"Tools for {pkgname}\"\n\tdepends=\"${depends}\"\n}\n",
    },
    Snippet {
        name: "pre_configure",
        description: "Hook that runs before configure",
        body: "pre_configure() {\n\t:\n}\n",
    },
    Snippet {
        name: "post_install",
        description: "Install license or extra files",
        body: "post_install() {\n\tvlicense COPYING\n}\n",
    },
    Snippet {
        name: "do_check",
        description: "Custom test hook",
        body: "do_check() {\n\t:\n}\n",
    },
    Snippet {
        name: "alternatives",
        description: "Register an alternatives group",
        body: "alternatives=\"{pkgname}:{pkgname}:/usr/bin/{pkgname}\"\n",
    },
    Snippet {
        name: "shlib_provides",
        description: "Export a shared library name",
        body: "shlib_provides=\"lib{pkgname}.so\"\n",
    },
    Snippet {
        name: "provides",
        description: "Provide a virtual command",
        body: "provides=\"cmd:{pkgname}-${version}_${revision}\"\n",
    },
    Snippet {
        name: "replaces",
        description: "Replace an older package",
        body: "replaces=\"{pkgname}>=0\"\n",
    },
    Snippet {
        name: "build_options",
        description: "Declare and enable build options",
        body: "build_options=\"opt1 opt2\"\nbuild_options_default=\"opt1\"\n",
    },
];

pub const PATCH_SNIPPETS: &[Snippet] = &[
    Snippet {
        name: "Unified diff header",
        description: "Start a new file patch",
        body: "--- a/file\n+++ b/file\n@@ -1,1 +1,1 @@\n-old line\n+new line\n",
    },
    Snippet {
        name: "New file patch",
        description: "Create a new file from /dev/null",
        body: "--- /dev/null\n+++ b/new-file\n@@ -0,0 +1,1 @@\n+new line\n",
    },
];

pub fn snippets_for(kind: EditorKind) -> &'static [Snippet] {
    match kind {
        EditorKind::Template => TEMPLATE_SNIPPETS,
        EditorKind::Patch => PATCH_SNIPPETS,
    }
}

pub fn render_snippet(snippet: &Snippet, package: &str) -> String {
    snippet.body.replace("{pkgname}", package)
}

/// One open editor session.
pub struct EditorSession {
    pub kind: EditorKind,
    pub package: String,
    pub path: PathBuf,
    pub buffer: TextBuffer,
    pub saved_text: String,
    pub mode: EditorMode,
    pub fields: Vec<FormField>,
    pub field_index: usize,
    pub snippet_index: usize,
    pub search_query: String,
    pub search_start: Option<(usize, usize)>,
    pub message: Option<String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pub validation: Vec<Finding>,
    pub dirty: bool,
    pub scroll_line: usize,
}

impl EditorSession {
    pub fn open_template(workspace: &Workspace, package: &str, path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        let (fields, _) = parse_fields(&text, path);
        let validation = match package::parse_template_text(path, &text) {
            Ok(info) => template::validate(&info, workspace),
            Err(error) => vec![Finding::error("template parse failed", error.to_string())],
        };
        let mut session = Self {
            kind: EditorKind::Template,
            package: package.to_string(),
            path: path.to_path_buf(),
            buffer: TextBuffer::from_text(&text),
            saved_text: text,
            mode: EditorMode::Raw,
            fields,
            field_index: 0,
            snippet_index: 0,
            search_query: String::new(),
            search_start: None,
            message: None,
            undo: Vec::new(),
            redo: Vec::new(),
            validation,
            dirty: false,
            scroll_line: 0,
        };
        session.buffer.clamp();
        Ok(session)
    }

    pub fn open_patch(package: &str, path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)?;
        let validation = patches::validate(&text);
        let mut session = Self {
            kind: EditorKind::Patch,
            package: package.to_string(),
            path: path.to_path_buf(),
            buffer: TextBuffer::from_text(&text),
            saved_text: text,
            mode: EditorMode::Raw,
            fields: Vec::new(),
            field_index: 0,
            snippet_index: 0,
            search_query: String::new(),
            search_start: None,
            message: None,
            undo: Vec::new(),
            redo: Vec::new(),
            validation,
            dirty: false,
            scroll_line: 0,
        };
        session.buffer.clamp();
        Ok(session)
    }

    pub fn title(&self) -> String {
        let kind = match self.kind {
            EditorKind::Template => "Template editor",
            EditorKind::Patch => "Patch editor",
        };
        format!("{kind} — {} — {}", self.package, self.path.display())
    }

    pub fn snippets(&self) -> &'static [Snippet] {
        snippets_for(self.kind)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.buffer.lines.clone(),
            cursor_line: self.buffer.cursor_line,
            cursor_col: self.buffer.cursor_col,
        }
    }

    pub fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(snapshot) = self.undo.pop() else {
            return false;
        };
        self.redo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.buffer.lines = snapshot.lines;
        self.buffer.cursor_line = snapshot.cursor_line;
        self.buffer.cursor_col = snapshot.cursor_col;
        self.buffer.clamp();
        self.after_change();
    }

    fn after_change(&mut self) {
        self.dirty = self.buffer.text() != self.saved_text;
    }

    /// Refresh live validation after any edit (template or patch).
    pub fn refresh_validation(&mut self, workspace: Option<&Workspace>) {
        let text = self.buffer.text();
        match self.kind {
            EditorKind::Template => {
                let Some(workspace) = workspace else {
                    return;
                };
                match package::parse_template_text(&self.path, &text) {
                    Ok(info) => self.validation = template::validate(&info, workspace),
                    Err(error) => {
                        self.validation =
                            vec![Finding::error("template parse failed", error.to_string())]
                    }
                }
                let (fields, _) = parse_fields(&text, &self.path);
                // Preserve the selected field index; values reflect the buffer.
                self.fields = fields;
            }
            EditorKind::Patch => {
                self.validation = patches::validate(&text);
            }
        }
    }

    /// Insert typed text in raw mode.
    pub fn insert_char(&mut self, ch: char, workspace: Option<&Workspace>) {
        self.checkpoint();
        if ch == '\n' {
            self.buffer.insert_newline();
        } else {
            self.buffer.insert_char(ch);
        }
        self.after_change();
        self.refresh_validation(workspace);
    }

    pub fn insert_pasted(&mut self, text: &str, workspace: Option<&Workspace>) {
        self.checkpoint();
        self.buffer.insert_str(text);
        self.after_change();
        self.refresh_validation(workspace);
    }

    pub fn backspace(&mut self, workspace: Option<&Workspace>) {
        self.checkpoint();
        self.buffer.backspace();
        self.after_change();
        self.refresh_validation(workspace);
    }

    pub fn delete(&mut self, workspace: Option<&Workspace>) {
        self.checkpoint();
        self.buffer.delete();
        self.after_change();
        self.refresh_validation(workspace);
    }

    /// Change the value of the selected form field and rewrite that top-level
    /// assignment in the buffer.
    pub fn set_field_value(&mut self, value: &str, workspace: Option<&Workspace>) {
        let Some(field) = self.fields.get_mut(self.field_index) else {
            return;
        };
        if field.value == value {
            return;
        }
        field.value = value.to_string();
        let key = field.key;
        let raw = format_field(key, value);
        self.checkpoint();
        let text = self.buffer.text();
        let updated = template_edit::set_assignment(&text, key, &raw);
        self.buffer = TextBuffer::from_text(&updated);
        self.buffer.cursor_line = self.buffer.cursor_line.min(self.buffer.lines.len() - 1);
        self.buffer.clamp();
        self.after_change();
        self.refresh_validation(workspace);
    }

    pub fn edit_field_char(&mut self, ch: char, workspace: Option<&Workspace>) {
        let Some(field) = self.fields.get(self.field_index) else {
            return;
        };
        if ch.is_control() {
            return;
        }
        let mut value = field.value.clone();
        value.push(ch);
        self.set_field_value(&value, workspace);
    }

    pub fn edit_field_backspace(&mut self, workspace: Option<&Workspace>) {
        let Some(field) = self.fields.get(self.field_index) else {
            return;
        };
        let mut value = field.value.clone();
        if value.pop().is_some() {
            self.set_field_value(&value, workspace);
        }
    }

    pub fn insert_snippet(&mut self, workspace: Option<&Workspace>) {
        let snippets = self.snippets();
        let Some(snippet) = snippets.get(self.snippet_index) else {
            return;
        };
        let body = render_snippet(snippet, &self.package);
        self.checkpoint();
        self.buffer.insert_str(&body);
        self.mode = EditorMode::Raw;
        self.after_change();
        self.refresh_validation(workspace);
    }

    pub fn find_next(&mut self, query: &str) -> bool {
        if query.is_empty() {
            return false;
        }
        let from = self
            .search_start
            .unwrap_or((self.buffer.cursor_line, self.buffer.cursor_col + 1));
        // First try from the current cursor, then wrap from the top.
        let current = (self.buffer.cursor_line, self.buffer.cursor_col + 1);
        let found = self
            .buffer
            .find(query, current)
            .or_else(|| self.buffer.find(query, (0, 0)));
        match found {
            Some((line, col)) => {
                if self.search_start.is_none() {
                    self.search_start = Some(from);
                }
                self.buffer.cursor_line = line;
                self.buffer.cursor_col = col + query.chars().count();
                true
            }
            None => false,
        }
    }

    /// Count validation findings by severity.
    pub fn counts(&self) -> (usize, usize) {
        let errors = self
            .validation
            .iter()
            .filter(|item| item.severity == crate::models::Severity::Error)
            .count();
        let warnings = self
            .validation
            .iter()
            .filter(|item| item.severity == crate::models::Severity::Warning)
            .count();
        (errors, warnings)
    }

    /// Write the buffer to disk, keeping a timestamped backup of the previous
    /// content. Returns the backup path, if one was created.
    pub fn save(&mut self, workspace: &Workspace) -> Result<Option<PathBuf>> {
        if !self.dirty && self.path.is_file() {
            self.message = Some("no changes to save".into());
            return Ok(None);
        }
        let backup_path = if self.path.is_file() {
            let directory = workspace
                .path
                .join("hostdir")
                .join("voidforge")
                .join("backups");
            fs::create_dir_all(&directory)?;
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f");
            let extension = match self.kind {
                EditorKind::Template => "template",
                EditorKind::Patch => "patch",
            };
            let path = directory.join(format!("{}-{stamp}.{extension}.bak", self.package));
            fs::write(&path, self.saved_text.as_bytes())?;
            Some(path)
        } else {
            None
        };
        let text = self.buffer.text();
        if let Some(parent) = self.path.parent() {
            if !parent.is_dir() {
                return Err(invalid("target directory no longer exists"));
            }
        }
        let temporary = self.path.with_extension("voidforge-tmp");
        fs::write(&temporary, text.as_bytes())?;
        fs::rename(&temporary, &self.path)?;
        self.saved_text = text;
        self.dirty = false;
        self.refresh_validation(Some(workspace));
        Ok(backup_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace_at(root: &Path) -> Workspace {
        Workspace {
            id: 1,
            name: "w".into(),
            path: root.to_path_buf(),
            branch: String::new(),
            remotes: Vec::new(),
            valid: true,
            created_at: String::new(),
        }
    }

    const TEMPLATE: &str = "# Template file for 'foo'\npkgname=foo\nversion=1.0\nrevision=1\nshort_desc=\"Foo\"\nmaintainer=\"A <a@example.com>\"\nlicense=\"MIT\"\nhomepage=\"https://example.com\"\ndistfiles=https://example.com/foo-${version}.tar.gz\nchecksum=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nbuild_style=gnu-configure\n";

    fn temp_paths(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("vf-editor-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/foo")).unwrap();
        let path = root.join("srcpkgs/foo/template");
        (root, path)
    }

    #[test]
    fn buffer_edits_multibyte_text_and_newlines() {
        let mut buffer = TextBuffer::from_text("héllo\nworld\n");
        buffer.cursor_col = 2;
        buffer.insert_char('X');
        assert_eq!(buffer.lines[0], "héXllo");
        buffer.move_end();
        buffer.insert_newline();
        assert_eq!(buffer.lines[1], "");
        assert_eq!(buffer.text(), "héXllo\n\nworld\n");
        buffer.backspace();
        assert_eq!(buffer.text(), "héXllo\nworld\n");
        buffer.delete();
        assert_eq!(buffer.text(), "héXlloworld\n");
        buffer.cursor_col = 0;
        buffer.move_up();
        buffer.move_home();
        assert_eq!((buffer.cursor_line, buffer.cursor_col), (0, 0));
        buffer.move_right();
        buffer.move_left();
        assert_eq!(buffer.cursor_col, 0);
    }

    #[test]
    fn undo_and_redo_restore_text_and_cursor() {
        let mut session = EditorSession::open_patch("foo", &{
            let (root, path) = temp_paths("undo");
            fs::write(&path, "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n").unwrap();
            let _ = root;
            path
        })
        .unwrap();
        session.insert_char('#', None);
        session.buffer.move_end();
        session.insert_char('!', None);
        assert_eq!(session.buffer.lines[0], "#--- a/x!");
        session.undo();
        assert_eq!(session.buffer.lines[0], "#--- a/x");
        session.undo();
        assert_eq!(session.buffer.lines[0], "--- a/x");
        session.redo();
        assert_eq!(session.buffer.lines[0], "#--- a/x");
        assert!(session.dirty);
    }

    #[test]
    fn form_fields_update_only_their_assignment_and_validate_live() {
        let (root, path) = temp_paths("form");
        fs::write(&path, TEMPLATE).unwrap();
        let workspace = workspace_at(&root);
        let mut session = EditorSession::open_template(&workspace, "foo", &path).unwrap();
        session.mode = EditorMode::Form;
        session.field_index = session
            .fields
            .iter()
            .position(|field| field.key == "version")
            .unwrap();
        session.edit_field_char('2', Some(&workspace));
        assert_eq!(session.fields[session.field_index].value, "1.02");
        session.edit_field_backspace(Some(&workspace));
        assert!(session.buffer.text().contains("version=1.0\n"));
        assert!(!session.dirty);

        let index = session
            .fields
            .iter()
            .position(|field| field.key == "short_desc")
            .unwrap();
        session.field_index = index;
        session.set_field_value("A much better description of foo", Some(&workspace));
        assert!(session
            .buffer
            .text()
            .contains("short_desc=\"A much better description of foo\""));
        assert!(session.dirty);
        assert!(session.buffer.text().contains("pkgname=foo\n"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snippets_insert_at_cursor_with_package_name() {
        let (root, path) = temp_paths("snippets");
        fs::write(&path, TEMPLATE).unwrap();
        let workspace = workspace_at(&root);
        let mut session = EditorSession::open_template(&workspace, "foo", &path).unwrap();
        let index = session
            .snippets()
            .iter()
            .position(|snippet| snippet.name == "Subpackage function")
            .unwrap();
        session.snippet_index = index;
        session.buffer.move_end();
        session.insert_snippet(Some(&workspace));
        let text = session.buffer.text();
        assert!(text.contains("foo-tools_package() {"));
        assert!(text.contains("depends=\"${depends}\""));
        assert_eq!(session.mode, EditorMode::Raw);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn search_finds_forward_and_wraps() {
        let buffer = TextBuffer::from_text("alpha beta\ngamma alpha\n");
        assert_eq!(buffer.find("alpha", (0, 1)), Some((1, 6)));
        assert_eq!(buffer.find("alpha", (1, 7)), None);
        let (root, path) = temp_paths("search");
        fs::write(&path, "--- a/alpha\n+++ b/alpha\n@@ -1 +1 @@\n+alpha\n").unwrap();
        let workspace = workspace_at(&root);
        let mut session = EditorSession::open_patch("foo", &path).unwrap();
        assert!(session.find_next("alpha"));
        assert_eq!(session.buffer.cursor_line, 0);
        assert_eq!(session.buffer.cursor_col, 11);
        assert!(session.find_next("alpha"));
        assert_eq!(session.buffer.cursor_line, 1);
        assert_eq!(session.buffer.cursor_col, 11);
        assert!(session.find_next("alpha"));
        assert_eq!(session.buffer.cursor_line, 3);
        assert!(session.find_next("alpha"));
        assert_eq!(session.buffer.cursor_line, 0);
        let _ = fs::remove_dir_all(&root);
        let _ = workspace;
    }

    #[test]
    fn save_writes_file_with_backup_and_clears_dirty() {
        let (root, path) = temp_paths("save");
        fs::write(&path, TEMPLATE).unwrap();
        let workspace = workspace_at(&root);
        let mut session = EditorSession::open_template(&workspace, "foo", &path).unwrap();
        session.buffer.move_end();
        session.insert_char('\n', Some(&workspace));
        let backup = session.save(&workspace).unwrap().unwrap();
        assert!(backup.is_file());
        assert_eq!(fs::read_to_string(&backup).unwrap(), TEMPLATE);
        assert!(!session.dirty);
        assert_eq!(fs::read_to_string(&path).unwrap(), session.buffer.text());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn patch_validation_runs_live() {
        let (root, _path) = temp_paths("patch");
        let patch_path = root.join("srcpkgs/foo/patches/fix.patch");
        fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
        fs::write(&patch_path, "").unwrap();
        let mut session = EditorSession::open_patch("foo", &patch_path).unwrap();
        assert!(!session.validation.is_empty());
        session.insert_pasted("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n", None);
        assert!(session.validation.is_empty(), "{:?}", session.validation);
        let _ = fs::remove_dir_all(&root);
    }
}
