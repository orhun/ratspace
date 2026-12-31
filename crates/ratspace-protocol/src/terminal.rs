//! Optional terminal channel. Only the viewer chooses how to use the reply.
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct HistoryRequest {
    pub token: u64,
    pub editor: bool,
}

#[derive(Serialize, Deserialize)]
pub enum TerminalUpdate {
    /// Inclusive (row, column) spans. Apply with the next grid delta if indicated.
    Links { targets: Vec<Link>, with_grid: bool },
    /// A plain text snapshot of the requested buffer, oldest line first.
    History {
        token: u64,
        text: String,
        cursor: (u16, u16),
        offset: usize,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub start: (u16, u16),
    pub end: (u16, u16),
    pub uri: String,
}
