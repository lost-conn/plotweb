//! Reports: a problem or an idea a user sends to whoever runs PlotWeb, with a status and a
//! reply. Not to be confused with *feedback*, which everywhere else is a beta reader's or an
//! agent's comment on a manuscript.

use serde::{Deserialize, Serialize};

/// Longest report, and longest reply, in characters.
pub const MAX_REPORT_CHARS: usize = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Bug,
    Idea,
}

impl ReportKind {
    pub const ALL: [Self; 2] = [Self::Bug, Self::Idea];

    /// As stored and sent.
    pub fn key(self) -> &'static str {
        match self {
            Self::Bug => "bug",
            Self::Idea => "idea",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportStatus {
    New,
    Planned,
    Done,
    Declined,
}

impl ReportStatus {
    pub const ALL: [Self; 4] = [Self::New, Self::Planned, Self::Done, Self::Declined];

    /// As stored and sent.
    pub fn key(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Planned => "planned",
            Self::Done => "done",
            Self::Declined => "declined",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// `POST /api/reports`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateReportRequest {
    pub kind: ReportKind,
    pub text: String,
}

/// A report as its sender sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MyReport {
    pub id: String,
    pub kind: ReportKind,
    pub text: String,
    pub status: ReportStatus,
    pub reply: Option<String>,
    pub created_at: String,
    /// How many times its status or reply changed; sent back in [`SeenReport`].
    pub changes: i64,
    /// Whether some of those changes have not been shown to the sender yet.
    pub changed: bool,
}

/// One report the sender has been shown, as of `changes`: a later change stays unseen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeenReport {
    pub id: String,
    pub changes: i64,
}

/// `GET /api/reports/summary`: what the entry to the page marks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReportsSummary {
    /// The caller's own reports with a change they have not been shown.
    pub changed: i64,
    /// Reports still `new` in the inbox. Only for an inbox account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_new: Option<i64>,
}

/// A report as an inbox account sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InboxReport {
    pub id: String,
    pub kind: ReportKind,
    pub text: String,
    pub status: ReportStatus,
    pub reply: Option<String>,
    pub replied_at: Option<String>,
    /// The sender's username.
    pub sender: Option<String>,
    /// What the sender's PlotWeb said it was; a bug only.
    pub client_version: Option<String>,
    pub platform: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// `GET /api/reports/inbox`: one page, newest first.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxPage {
    pub reports: Vec<InboxReport>,
    /// How many match the filter in all.
    pub total: i64,
}

/// `PUT /api/reports/inbox/{id}`: what is left out stays as it is.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateReportRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ReportStatus>,
    /// The reply, replacing any before it; empty takes it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}
