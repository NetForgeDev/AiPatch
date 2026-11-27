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
    Sub { old: String, replace_all: bool },
    /// Inclusive 1-based line range (start..=end)
    LineRange { start: usize, end: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditBlock {
    pub target: EditTarget,
    pub replacement: String,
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