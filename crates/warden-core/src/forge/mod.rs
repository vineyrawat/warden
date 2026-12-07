// OWNER: forge
//! Forge abstraction. Only `poster.rs` (Warden's own code path) calls the write methods; Claude never
//! sees a forge token or a forge-writing tool (hard rule 1). Tests use wiremock only (hard rule 3).
//!
//! Error convention for callers (poster): every non-2xx forge response becomes
//! [`WardenError::Forge`] with the real HTTP status. A rejected line position is reported as
//! `status: 400` by both providers (GitHub's 422 "pull_request_review_thread.line" error is mapped to
//! 400 by `GithubProvider::post_line_note`), so `matches!(e, WardenError::Forge { status: 400, .. })`
//! or [`is_position_error`] is enough to trigger the file-level fallback note.

pub mod github;
pub mod gitlab;

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::diff::FileDiff;
use crate::error::{Result, WardenError};
use crate::types::{
    DiffPosition, ForgeEvent, ForgeKind, MergeRequest, MrReviewStatus, PipelineStatus, Project,
    RemoteProjectInfo,
};

pub use github::GithubProvider;
pub use gitlab::GitlabProvider;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct ForgeDiscussion {
    pub id: String,
    pub resolved: bool,
    /// Whether the forge lets this thread be resolved (GitLab diff/discussion threads).
    #[serde(default)]
    pub resolvable: bool,
    pub notes: Vec<ForgeNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct ForgeNote {
    pub id: String,
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    /// RFC 3339 (empty when the forge didn't say).
    #[serde(default)]
    pub created_at: String,
}

/// One commit of an MR (newest first in lists).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct ForgeCommit {
    pub sha: String,
    pub title: String,
    pub author: String,
    /// RFC 3339.
    pub at: String,
}

/// One job (GitLab) or check run (GitHub) of the MR's head pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct ForgeJob {
    pub id: String,
    pub name: String,
    pub stage: String,
    pub status: PipelineStatus,
    pub web_url: String,
    pub duration_secs: Option<u32>,
    pub allow_failure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct ForgePipelineDetail {
    /// Pipeline id (GitLab) or empty (GitHub checks have no single pipeline).
    pub id: String,
    pub status: PipelineStatus,
    pub sha: String,
    pub web_url: String,
    pub jobs: Vec<ForgeJob>,
}

/// A write to an MR made from the MR page / board. Every one goes through
/// `ForgeProvider::apply_action` (posting pause, audit and confirm are the caller's job).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub enum MrAction {
    Comment { body: String },
    Reply { discussion_id: String, body: String },
    Resolve { discussion_id: String, resolved: bool },
    Approve,
    Unapprove,
    RequestChanges { body: String },
    SetAssignees { usernames: Vec<String> },
    SetReviewers { usernames: Vec<String> },
    SetLabels { labels: Vec<String> },
    SetDraft { draft: bool },
    Close,
    Reopen,
    Rebase,
    RetryPipeline,
    RetryJob { job_id: String },
    Merge {
        squash: bool,
        delete_branch: bool,
        when_pipeline_succeeds: bool,
    },
}

/// [`MrAction`] without its arguments (what a provider supports, audit names, UI gating).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub enum MrActionKind {
    Comment,
    Reply,
    Resolve,
    Approve,
    Unapprove,
    RequestChanges,
    SetAssignees,
    SetReviewers,
    SetLabels,
    SetDraft,
    Close,
    Reopen,
    Rebase,
    RetryPipeline,
    RetryJob,
    Merge,
    /// Merge with "when the pipeline succeeds".
    AutoMerge,
}

impl MrActionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Comment => "comment",
            Self::Reply => "reply",
            Self::Resolve => "resolve",
            Self::Approve => "approve",
            Self::Unapprove => "unapprove",
            Self::RequestChanges => "request_changes",
            Self::SetAssignees => "set_assignees",
            Self::SetReviewers => "set_reviewers",
            Self::SetLabels => "set_labels",
            Self::SetDraft => "set_draft",
            Self::Close => "close",
            Self::Reopen => "reopen",
            Self::Rebase => "rebase",
            Self::RetryPipeline => "retry_pipeline",
            Self::RetryJob => "retry_job",
            Self::Merge => "merge",
            Self::AutoMerge => "auto_merge",
        }
    }
}

impl MrAction {
    pub fn kind(&self) -> MrActionKind {
        match self {
            Self::Comment { .. } => MrActionKind::Comment,
            Self::Reply { .. } => MrActionKind::Reply,
            Self::Resolve { .. } => MrActionKind::Resolve,
            Self::Approve => MrActionKind::Approve,
            Self::Unapprove => MrActionKind::Unapprove,
            Self::RequestChanges { .. } => MrActionKind::RequestChanges,
            Self::SetAssignees { .. } => MrActionKind::SetAssignees,
            Self::SetReviewers { .. } => MrActionKind::SetReviewers,
            Self::SetLabels { .. } => MrActionKind::SetLabels,
            Self::SetDraft { .. } => MrActionKind::SetDraft,
            Self::Close => MrActionKind::Close,
            Self::Reopen => MrActionKind::Reopen,
            Self::Rebase => MrActionKind::Rebase,
            Self::RetryPipeline => MrActionKind::RetryPipeline,
            Self::RetryJob { .. } => MrActionKind::RetryJob,
            Self::Merge {
                when_pipeline_succeeds: true,
                ..
            } => MrActionKind::AutoMerge,
            Self::Merge { .. } => MrActionKind::Merge,
        }
    }

    /// Rejects empty text where the forge needs some.
    pub fn validate(&self) -> Result<()> {
        let empty = |s: &str| s.trim().is_empty();
        match self {
            Self::Comment { body } | Self::Reply { body, .. } if empty(body) => {
                Err(WardenError::Config("the comment is empty".into()))
            }
            Self::Reply { discussion_id, .. } | Self::Resolve { discussion_id, .. }
                if empty(discussion_id) =>
            {
                Err(WardenError::Config("no thread given".into()))
            }
            Self::RetryJob { job_id } if empty(job_id) => {
                Err(WardenError::Config("no job given".into()))
            }
            _ => Ok(()),
        }
    }
}

fn unsupported(kind: MrActionKind) -> WardenError {
    WardenError::Config(format!(
        "this forge does not support '{}' from Warden",
        kind.as_str()
    ))
}

/// GitLab-style draft title handling (also used by tests): strips any draft prefix, then adds
/// `Draft: ` when `draft`.
pub fn draft_title(title: &str, draft: bool) -> String {
    let mut t = title.trim();
    loop {
        let lower = t.to_ascii_lowercase();
        let cut = ["draft:", "[draft]", "(draft)", "wip:", "[wip]"]
            .iter()
            .find(|p| lower.starts_with(*p))
            .map(|p| p.len());
        match cut {
            Some(n) => t = t[n..].trim_start(),
            None => break,
        }
    }
    if draft {
        format!("Draft: {t}")
    } else {
        t.to_string()
    }
}

/// Builds `git diff`-style text for one file so [`crate::diff::parse_unified`] can read forge
/// diffs (GitLab `/diffs`, GitHub `/files` give only the hunks).
pub(crate) fn file_diff_text(
    old_path: &str,
    new_path: &str,
    new_file: bool,
    deleted: bool,
    renamed: bool,
    hunks: &str,
) -> String {
    let mut s = format!("diff --git a/{old_path} b/{new_path}\n");
    if new_file {
        s.push_str("new file mode 100644\n");
    }
    if deleted {
        s.push_str("deleted file mode 100644\n");
    }
    if renamed && old_path != new_path {
        s.push_str(&format!("rename from {old_path}\nrename to {new_path}\n"));
    }
    if hunks.trim().is_empty() {
        return s;
    }
    let old = if new_file {
        "/dev/null".to_string()
    } else {
        format!("a/{old_path}")
    };
    let new = if deleted {
        "/dev/null".to_string()
    } else {
        format!("b/{new_path}")
    };
    s.push_str(&format!("--- {old}\n+++ {new}\n"));
    s.push_str(hunks);
    if !hunks.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Last `max_lines` lines of a job log, ANSI colour codes and GitLab section markers removed.
pub fn tail_log(log: &str, max_lines: usize) -> String {
    let cleaned = strip_ansi(log);
    let lines: Vec<&str> = cleaned
        .lines()
        .map(|l| l.rsplit('\r').next().unwrap_or(l))
        .filter(|l| !l.starts_with("section_start:") && !l.starts_with("section_end:"))
        .collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

#[async_trait]
pub trait ForgeProvider: Send + Sync {
    /// Username of the token owner.
    async fn whoami(&self) -> Result<String>;
    /// (remote_id, name) pairs matching `search`.
    async fn list_projects(&self, search: &str) -> Result<Vec<(String, String)>>;
    /// Projects the token owner can access, most recently active first, with the details the
    /// add-project screen shows (default branch, clone URL). Default: built from `list_projects`.
    async fn list_project_details(&self, search: &str) -> Result<Vec<RemoteProjectInfo>> {
        Ok(self
            .list_projects(search)
            .await?
            .into_iter()
            .map(|(remote_id, name)| RemoteProjectInfo {
                remote_id,
                name,
                ..Default::default()
            })
            .collect())
    }
    /// Names (or wildcard patterns) of protected branches. Default: none.
    async fn protected_branches(&self, _remote_id: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// Distinct target branches of the project's open MRs, sorted (cheap list call, no details).
    /// Used to pick the branches a new project watches. Default: none.
    async fn open_mr_targets(&self, _remote_id: &str) -> Result<Vec<String>> {
        Ok(Vec::new())
    }
    /// `Authorization` header value git can use over HTTPS for this forge (Warden-managed clones
    /// only; scoped to the forge host). Default: none.
    fn git_auth_header(&self) -> Option<String> {
        None
    }
    /// Open MRs; fills base/start/head shas from diff_refs.
    async fn list_open_mrs(&self, project: &Project) -> Result<Vec<MergeRequest>>;
    async fn get_mr(&self, project: &Project, iid: u64) -> Result<MergeRequest>;
    /// Merged and closed MRs updated at or after `updated_after` (RFC 3339), any target branch,
    /// from the list endpoint only (no per-MR calls). Default: none.
    async fn list_closed_mrs(
        &self,
        _project: &Project,
        _updated_after: &str,
    ) -> Result<Vec<MergeRequest>> {
        Ok(Vec::new())
    }
    /// Fills in what the list calls lack (reviewer states, approvals, unresolved threads, and on
    /// GitHub the checks, merge state and conflicts) and returns the MR's activity, oldest first.
    /// A few calls per MR, so the sync only runs it for MRs that changed. Default: nothing.
    async fn enrich_mr(
        &self,
        _project: &Project,
        _mr: &mut MergeRequest,
    ) -> Result<Vec<ForgeEvent>> {
        Ok(Vec::new())
    }
    async fn list_discussions(&self, project: &Project, iid: u64) -> Result<Vec<ForgeDiscussion>>;
    /// Returns the note/discussion id.
    async fn post_line_note(
        &self,
        project: &Project,
        iid: u64,
        body: &str,
        pos: &DiffPosition,
    ) -> Result<String>;
    async fn post_note(&self, project: &Project, iid: u64, body: &str) -> Result<String>;
    /// File-level fallback for a finding whose line position was rejected. Returns the id and
    /// whether that id is a discussion [`ForgeProvider::resolve_discussion`] can resolve.
    /// Default: a plain note (not resolvable). GitLab overrides it with a position-less discussion.
    async fn post_file_note(
        &self,
        project: &Project,
        iid: u64,
        body: &str,
    ) -> Result<(String, bool)> {
        Ok((self.post_note(project, iid, body).await?, false))
    }
    async fn resolve_discussion(
        &self,
        project: &Project,
        iid: u64,
        discussion_id: &str,
    ) -> Result<()>;
    async fn add_label(&self, project: &Project, iid: u64, label: &str) -> Result<()>;
    /// Removes a label; a label that is not on the MR is not an error. Default: no-op.
    async fn remove_label(&self, _project: &Project, _iid: u64, _label: &str) -> Result<()> {
        Ok(())
    }
    /// Sets the forge's own review state (GitHub review event / GitLab approve-unapprove).
    async fn set_review_status(
        &self,
        _project: &Project,
        _iid: u64,
        _status: MrReviewStatus,
        _body: &str,
    ) -> Result<()> {
        Err(WardenError::Config(
            "this forge does not support setting the review status".into(),
        ))
    }

    // --- MR page (read, fetched when the page opens) -------------------------------------------

    /// The MR's commits, newest first. Default: none.
    async fn list_commits(&self, _project: &Project, _iid: u64) -> Result<Vec<ForgeCommit>> {
        Ok(Vec::new())
    }
    /// The MR's full diff (all commits) as parsed files. Default: none.
    async fn list_changes(&self, _project: &Project, _mr: &MergeRequest) -> Result<Vec<FileDiff>> {
        Ok(Vec::new())
    }
    /// The head pipeline with its jobs / check runs. Default: none.
    async fn pipeline_detail(
        &self,
        _project: &Project,
        _mr: &MergeRequest,
    ) -> Result<Option<ForgePipelineDetail>> {
        Ok(None)
    }
    /// Raw log (or summary) of one job. Default: unsupported.
    async fn job_log(&self, _project: &Project, _job_id: &str) -> Result<String> {
        Err(WardenError::Config(
            "this forge does not provide job logs to Warden".into(),
        ))
    }

    // --- MR actions (write) -----------------------------------------------------------------------

    /// Actions [`ForgeProvider::apply_action`] can perform. Default: none.
    fn supported_actions(&self) -> Vec<MrActionKind> {
        Vec::new()
    }
    /// Performs one write on the MR. Default: unsupported.
    async fn apply_action(
        &self,
        _project: &Project,
        _mr: &MergeRequest,
        action: &MrAction,
    ) -> Result<()> {
        Err(unsupported(action.kind()))
    }
}

/// Builds the provider for a project's forge. The token is held only by the provider (never logged,
/// never handed to Claude).
pub fn provider_for(project: &Project, token: String) -> Arc<dyn ForgeProvider> {
    match project.forge {
        ForgeKind::Gitlab => Arc::new(GitlabProvider::new(project.base_url.clone(), token)),
        ForgeKind::Github => Arc::new(GithubProvider::new(project.base_url.clone(), token)),
    }
}

/// Same as [`provider_for`] but keyed by forge + base URL (used by `set_forge_token` /
/// `search_remote_projects`, which have no `Project` yet).
pub fn provider_for_host(
    forge: ForgeKind,
    base_url: &str,
    token: String,
) -> Arc<dyn ForgeProvider> {
    match forge {
        ForgeKind::Gitlab => Arc::new(GitlabProvider::new(base_url, token)),
        ForgeKind::Github => Arc::new(GithubProvider::new(base_url, token)),
    }
}

/// True when the forge rejected a line-anchored note because of its position (GitLab 400,
/// GitHub 422 — both surface as `Forge { status: 400 }`; 422 is accepted too for safety).
pub fn is_position_error(err: &WardenError) -> bool {
    matches!(
        err,
        WardenError::Forge {
            status: 400 | 422,
            ..
        }
    )
}

/// True for 401/403 (bad, expired or under-scoped token).
pub fn is_auth_error(err: &WardenError) -> bool {
    matches!(
        err,
        WardenError::Forge {
            status: 401 | 403,
            ..
        }
    )
}

/// Label that opts an MR out of AI review.
pub const NO_AI_REVIEW_LABEL: &str = "no-ai-review";

/// Reason the pipeline should skip reviewing this MR (recorded as `RunStatus::Skipped`), if any.
/// Non-empty values, deduplicated and sorted.
pub fn distinct_sorted(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = items
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    v.sort();
    v.dedup();
    v
}

pub fn skip_reason(mr: &MergeRequest) -> Option<&'static str> {
    if mr.draft {
        Some("draft merge request")
    } else if mr
        .labels
        .iter()
        .any(|l| l.eq_ignore_ascii_case(NO_AI_REVIEW_LABEL))
    {
        Some("labelled no-ai-review")
    } else {
        None
    }
}

/// Cuts a forge error body down to something safe to show/log (no multi-KB HTML pages).
pub(crate) fn truncate_msg(s: &str) -> String {
    const MAX: usize = 500;
    let s = s.trim();
    if s.len() <= MAX {
        return s.to_string();
    }
    let mut end = MAX;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PostingMode;

    fn project(forge: ForgeKind) -> Project {
        Project {
            id: 1,
            forge,
            base_url: "https://example.invalid".into(),
            remote_id: "group/repo".into(),
            name: "repo".into(),
            local_path: "/tmp/repo".into(),
            target_branches: vec![],
            mode: PostingMode::Draft,
            poll_interval_secs: 60,
            enabled: true,
        }
    }

    #[test]
    fn provider_for_builds_without_runtime() {
        // Must not panic outside a tokio runtime (octocrab is built lazily per request).
        let _gl = provider_for(&project(ForgeKind::Gitlab), "t".into());
        let _gh = provider_for(&project(ForgeKind::Github), "t".into());
        let _h = provider_for_host(ForgeKind::Github, "https://github.com", "t".into());
    }

    #[test]
    fn position_and_auth_errors() {
        let e400 = WardenError::Forge {
            status: 400,
            msg: "line_code".into(),
        };
        let e422 = WardenError::Forge {
            status: 422,
            msg: "x".into(),
        };
        let e401 = WardenError::Forge {
            status: 401,
            msg: "x".into(),
        };
        assert!(is_position_error(&e400));
        assert!(is_position_error(&e422));
        assert!(!is_position_error(&e401));
        assert!(is_auth_error(&e401));
        assert!(!is_auth_error(&WardenError::Http("boom".into())));
    }

    #[test]
    fn skip_reasons() {
        let mut mr = MergeRequest::default();
        assert_eq!(skip_reason(&mr), None);
        mr.labels = vec!["No-AI-Review".into()];
        assert_eq!(skip_reason(&mr), Some("labelled no-ai-review"));
        mr.draft = true;
        assert_eq!(skip_reason(&mr), Some("draft merge request"));
    }

    #[test]
    fn truncates_long_messages_on_char_boundary() {
        let long = "é".repeat(400);
        let t = truncate_msg(&long);
        assert!(t.len() <= 504);
        assert!(t.ends_with('…'));
        assert_eq!(truncate_msg("  short "), "short");
    }
}
