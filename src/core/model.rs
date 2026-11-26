#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FindPattern {
    /// تطابق دقیق خطوط (برای تغییرات کوچک ۱ تا ۴ خطی)
    Exact(String),
    /// لنگر اول و آخر با @@... (برای جایگزینی بلوک‌های بزرگ بدون تولید مجدد کد قدیمی)
    Range { start: String, end: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditTarget {
    Find(FindPattern),
    /// بازه شماره خط (۱-مبنا و شامل هر دو سر بازه: start..=end)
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