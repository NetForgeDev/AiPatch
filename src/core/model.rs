use crate::core::transforms::{CaseMode, SortMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimMode {
    /// Strip trailing spaces and collapse consecutive blank lines
    Default,
    /// Strip both leading and trailing whitespace
    Both,
    /// Remove all empty and whitespace-only lines
    EmptyOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatMode {
    JsonPretty,
    JsonMinify,
    Lf,
    Crlf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindPattern {
    /// Exact line sequence match (for small 1-4 line edits)
    Exact(String),
    /// Start/end anchor range using @@... wildcard (replaces large blocks without repeating old code)
    Range { start: String, end: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditTarget {
    Find(FindPattern),
    /// Insert new lines immediately after the matched anchor lines (no anchor repetition in @@WITH)
    InsertAfter(String),
    /// Insert new lines immediately before the matched anchor lines (no anchor repetition in @@WITH)
    InsertBefore(String),
    /// Inline single-line substitution (`@@SUB old @@> new` or `@@SUB* old @@> new` for all occurrences)
    Sub {
        old: String,
        replace_all: bool,
    },
    /// Regex replacement (`@@REGEX pat @@> rep` or `@@REGEX* pat @@> rep`; supports $1/$2 capture groups)
    Regex {
        pattern: String,
        replace_all: bool,
    },
    /// Remove duplicate lines preserving first-seen order (`@@DEDUP [i] [start-end]`)
    Dedup {
        case_insensitive: bool,
        line_range: Option<(usize, usize)>,
    },
    /// Sort lines (`@@SORT [asc|desc|num|len|rev] [i] [start-end]`)
    Sort {
        mode: SortMode,
        line_range: Option<(usize, usize)>,
    },
    /// Trim whitespace or remove empty lines (`@@TRIM [both|empty] [start-end]`)
    Trim {
        mode: TrimMode,
        line_range: Option<(usize, usize)>,
    },
    /// Wrap non-empty lines with prefix/suffix (`@@WRAP[:start-end] prefix @@> suffix`)
    Wrap {
        prefix: String,
        suffix: String,
        line_range: Option<(usize, usize)>,
    },
    /// Format whole file (`@@FMT json|json-min|lf|crlf`)
    Format(FormatMode),
    /// Convert text casing (`@@CASE upper|lower|title|snake|camel|pascal [start-end]`)
    Case {
        mode: CaseMode,
        line_range: Option<(usize, usize)>,
    },
    /// Inclusive 1-based line range (start..=end)
    LineRange {
        start: usize,
        end: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditBlock {
    pub target: EditTarget,
    pub replacement: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandShell {
    Default,
    PowerShell,
    Cmd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRequestItem {
    pub path: String,
    pub line_range: Option<(usize, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchOp {
    NewFile {
        path: String,
        content: String,
    },
    EditFile {
        path: String,
        blocks: Vec<EditBlock>,
    },
    Delete {
        path: String,
    },
    Move {
        from: String,
        to: String,
    },
    Copy {
        from: String,
        to: String,
        /// Optional inclusive 1-based line slice (start..=end) for extracting part of a file
        line_range: Option<(usize, usize)>,
    },
    Download {
        url: String,
        to: String,
        /// When true, extracts a downloaded .zip / .tar.gz / .tgz archive into `to`
        extract: bool,
    },
    RunCommand {
        command: String,
        shell: CommandShell,
        /// Optional relative working directory inside the project root
        cwd: Option<String>,
    },
    Archive {
        from: String,
        to: String,
    },
    Extract {
        from: String,
        to: String,
    },
    PackRequest {
        items: Vec<PackRequestItem>,
        include_tree: bool,
        include_line_numbers: bool,
        outline_only: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchDocument {
    pub operations: Vec<PatchOp>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}
