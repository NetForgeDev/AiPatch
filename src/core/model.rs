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