// OWNER: forge
//! Works out one stage per MR, what blocks the merge, and whose move it is. The board columns,
//! the Inbox stage chip and the timeline colours all come from [`stage_of`].
//!
//! Order of the rules:
//! 1. merged / closed state wins;
//! 2. draft → `Draft` (author's move);
//! 3. an open change request on the current code → `ChangesRequested` (author). A request is
//!    stale once commits were pushed after it, and Warden's own `warden::changes-requested` label
//!    only counts while Warden's review covers the head;
//! 4. not approved → `NeedsReview` (pending reviewers, or nobody assigned);
//! 5. approved but blocked (CI, conflicts, rebase, threads, Warden hasn't reviewed the head, or the
//!    forge's own merge status says no) → `Approved`;
//! 6. otherwise `Ready` (the assignees', else the author's, move).
//!
//! When the forge reports a merge status, it wins: a status Warden doesn't map becomes a
//! [`Blocker::Forge`] with the forge's word, so an MR is never shown as ready while the forge
//! refuses it.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::poster::CHANGES_LABEL;
use crate::types::{MergeRequest, MrEvent, MrEventKind, MrStage, PipelineStatus, ReviewerState};

/// Something standing between an MR and its merge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub enum Blocker {
    Draft,
    NeedsApproval {
        left: u32,
    },
    ChangesRequested {
        by: Vec<String>,
    },
    CiFailed,
    CiRunning,
    Conflicts,
    NeedsRebase,
    UnresolvedThreads {
        count: u32,
    },
    NotReviewedByWarden,
    /// The forge refuses the merge for a reason Warden doesn't map (`status` verbatim).
    Forge {
        status: String,
    },
}

/// Whose move it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub enum WaitRole {
    Author,
    Reviewers,
    Ci,
    Warden,
    Merger,
    #[default]
    Nobody,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct StageInfo {
    pub stage: MrStage,
    pub waiting_role: WaitRole,
    /// Usernames whose move it is (empty for CI / Warden / nobody, or no reviewer assigned yet).
    pub waiting_on: Vec<String>,
    pub blockers: Vec<Blocker>,
}

/// Facts from outside the MR row.
#[derive(Debug, Clone, Default)]
pub struct StageContext {
    /// Latest push (commits added) seen in the MR's events.
    pub last_push_at: Option<String>,
    /// Latest change request seen in the MR's events.
    pub last_changes_requested_at: Option<String>,
    /// Whether Warden is expected to review this MR (false for skipped MRs and local projects).
    pub require_warden_review: bool,
}

impl StageContext {
    /// Reads push / change-request times from stored events.
    pub fn from_events(events: &[MrEvent], require_warden_review: bool) -> Self {
        let latest = |k: MrEventKind| {
            events
                .iter()
                .filter(|e| e.kind == k)
                .map(|e| e.at.clone())
                .max()
        };
        StageContext {
            last_push_at: latest(MrEventKind::Pushed),
            last_changes_requested_at: latest(MrEventKind::ChangesRequested),
            require_warden_review,
        }
    }
}

/// GitLab `detailed_merge_status` / GitHub `mergeable_state` values that mean "can merge" or
/// "not known yet" (neither blocks).
const MERGEABLE: &[&str] = &[
    "",
    "mergeable",
    "can_be_merged",
    "clean",
    "has_hooks",
    "unstable",
    "unknown",
    "checking",
    "unchecked",
    "preparing",
];

pub fn stage_of(mr: &MergeRequest, ctx: &StageContext) -> StageInfo {
    match mr.state.as_str() {
        "merged" => return done(MrStage::Merged),
        "closed" => return done(MrStage::Closed),
        _ => {}
    }
    let blockers = blockers(mr, ctx);
    let has = |f: fn(&Blocker) -> bool| blockers.iter().any(f);

    let author = || vec![mr.author.clone()];
    let (stage, role, who) = if has(|b| matches!(b, Blocker::Draft)) {
        (MrStage::Draft, WaitRole::Author, author())
    } else if has(|b| matches!(b, Blocker::ChangesRequested { .. })) {
        (MrStage::ChangesRequested, WaitRole::Author, author())
    } else if has(|b| matches!(b, Blocker::NeedsApproval { .. })) {
        let pending: Vec<String> = mr
            .reviewers
            .iter()
            .filter(|r| matches!(r.state, ReviewerState::Pending | ReviewerState::Commented))
            .map(|r| r.username.clone())
            .collect();
        (MrStage::NeedsReview, WaitRole::Reviewers, pending)
    } else if let Some(b) = blockers.first() {
        let (role, who) = match b {
            Blocker::CiRunning => (WaitRole::Ci, vec![]),
            Blocker::NotReviewedByWarden => (WaitRole::Warden, vec![]),
            _ => (WaitRole::Author, author()),
        };
        (MrStage::Approved, role, who)
    } else {
        let who = if mr.assignees.is_empty() {
            author()
        } else {
            mr.assignees.clone()
        };
        (MrStage::Ready, WaitRole::Merger, who)
    };
    StageInfo {
        stage,
        waiting_role: role,
        waiting_on: who.into_iter().filter(|w| !w.is_empty()).collect(),
        blockers,
    }
}

fn done(stage: MrStage) -> StageInfo {
    StageInfo {
        stage,
        ..Default::default()
    }
}

/// Every blocker that applies, author-fixable ones first (CI running and Warden come last, so
/// the first blocker says whose move it is).
fn blockers(mr: &MergeRequest, ctx: &StageContext) -> Vec<Blocker> {
    let mut out = Vec::new();
    let status = mr.merge_status.trim().to_ascii_lowercase();
    let warden_covers_head = mr
        .last_reviewed_sha
        .as_deref()
        .is_some_and(|s| !s.is_empty() && s == mr.head_sha);

    if mr.draft || matches!(status.as_str(), "draft_status" | "draft") {
        out.push(Blocker::Draft);
    }

    let pushed_after = |at: &Option<String>| match (&ctx.last_push_at, at) {
        (Some(push), Some(req)) => push > req,
        _ => false,
    };
    let mut by: Vec<String> = Vec::new();
    if !pushed_after(&ctx.last_changes_requested_at) {
        by.extend(
            mr.reviewers
                .iter()
                .filter(|r| r.state == ReviewerState::ChangesRequested)
                .map(|r| r.username.clone()),
        );
    }
    if warden_covers_head && mr.labels.iter().any(|l| l == CHANGES_LABEL) {
        by.push("warden".into());
    }
    if !by.is_empty() {
        out.push(Blocker::ChangesRequested { by });
    }

    let approved = if mr.approvals_required > 0 {
        mr.approvals_left == 0
    } else {
        !mr.approved_by.is_empty()
    };
    if !approved {
        out.push(Blocker::NeedsApproval {
            left: mr.approvals_left.max(1),
        });
    }

    let pipeline = mr.pipeline.as_ref().map(|p| p.status);
    let ci_failed = matches!(
        pipeline,
        Some(PipelineStatus::Failed | PipelineStatus::Canceled)
    ) || status == "ci_must_pass" && !matches!(pipeline, Some(s) if s.is_active());
    if ci_failed {
        out.push(Blocker::CiFailed);
    }
    if mr.has_conflicts == Some(true) || matches!(status.as_str(), "conflict" | "dirty") {
        out.push(Blocker::Conflicts);
    }
    if matches!(status.as_str(), "need_rebase" | "behind") {
        out.push(Blocker::NeedsRebase);
    }
    match mr.unresolved_threads {
        Some(n) if n > 0 => out.push(Blocker::UnresolvedThreads { count: n }),
        _ if status == "discussions_not_resolved" => {
            out.push(Blocker::UnresolvedThreads { count: 0 })
        }
        _ => {}
    }
    let mapped = [
        "draft_status",
        "draft",
        "ci_must_pass",
        "ci_still_running",
        "conflict",
        "dirty",
        "need_rebase",
        "behind",
        "discussions_not_resolved",
        "not_approved",
        "requested_changes",
    ];
    let forge_says_no = !MERGEABLE.contains(&status.as_str()) && !mapped.contains(&status.as_str());
    // GitHub's `blocked` also covers missing approvals; only show it once the MR looks approved.
    if forge_says_no && (approved || status != "blocked") {
        out.push(Blocker::Forge {
            status: mr.merge_status.trim().to_string(),
        });
    }
    if matches!(pipeline, Some(s) if s.is_active()) || status == "ci_still_running" {
        out.push(Blocker::CiRunning);
    }
    if ctx.require_warden_review && !warden_covers_head {
        out.push(Blocker::NotReviewedByWarden);
    }
    out
}

/// Best guess at when the MR entered `stage`, from its events and dates (used the first time
/// Warden sees an MR; later stage changes are stamped when Warden notices them).
pub fn estimate_stage_since(
    mr: &MergeRequest,
    stage: MrStage,
    events: &[MrEvent],
) -> Option<String> {
    let latest = |kinds: &[MrEventKind]| {
        events
            .iter()
            .filter(|e| kinds.contains(&e.kind))
            .map(|e| e.at.clone())
            .max()
    };
    let created = Some(mr.created_at.clone()).filter(|s| !s.is_empty());
    match stage {
        MrStage::Merged => mr
            .merged_at
            .clone()
            .or_else(|| latest(&[MrEventKind::Merged])),
        MrStage::Closed => mr
            .closed_at
            .clone()
            .or_else(|| latest(&[MrEventKind::Closed])),
        MrStage::Draft => latest(&[MrEventKind::MarkedDraft]).or(created),
        MrStage::ChangesRequested => latest(&[MrEventKind::ChangesRequested]),
        MrStage::Approved | MrStage::Ready => latest(&[MrEventKind::Approved]),
        MrStage::NeedsReview => latest(&[
            MrEventKind::Pushed,
            MrEventKind::MarkedReady,
            MrEventKind::Reopened,
            MrEventKind::Opened,
        ])
        .or(created),
    }
    .or_else(|| Some(mr.updated_at.clone()).filter(|s| !s.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ForgePipeline, MrReviewer};

    fn mr() -> MergeRequest {
        MergeRequest {
            iid: 1,
            author: "ravi".into(),
            state: "opened".into(),
            head_sha: "h2".into(),
            last_reviewed_sha: Some("h2".into()),
            ..Default::default()
        }
    }

    fn ctx() -> StageContext {
        StageContext {
            require_warden_review: true,
            ..Default::default()
        }
    }

    fn approved(mut m: MergeRequest) -> MergeRequest {
        m.approved_by = vec!["meera".into()];
        m.reviewers = vec![MrReviewer {
            username: "meera".into(),
            state: ReviewerState::Approved,
        }];
        m
    }

    fn pipeline(s: PipelineStatus) -> Option<ForgePipeline> {
        Some(ForgePipeline {
            status: s,
            sha: "h2".into(),
            web_url: String::new(),
        })
    }

    #[test]
    fn merged_and_closed_win() {
        let mut m = mr();
        m.state = "merged".into();
        m.draft = true;
        assert_eq!(stage_of(&m, &ctx()).stage, MrStage::Merged);
        m.state = "closed".into();
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::Closed);
        assert_eq!(s.waiting_role, WaitRole::Nobody);
    }

    #[test]
    fn draft_waits_on_author() {
        let mut m = approved(mr());
        m.draft = true;
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::Draft);
        assert_eq!(s.waiting_on, vec!["ravi"]);
    }

    #[test]
    fn needs_review_waits_on_pending_reviewers() {
        let mut m = mr();
        m.reviewers = vec![
            MrReviewer {
                username: "tom".into(),
                state: ReviewerState::Pending,
            },
            MrReviewer {
                username: "lena".into(),
                state: ReviewerState::Commented,
            },
        ];
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::NeedsReview);
        assert_eq!(s.waiting_role, WaitRole::Reviewers);
        assert_eq!(s.waiting_on, vec!["tom", "lena"]);
        assert!(s.blockers.contains(&Blocker::NeedsApproval { left: 1 }));
    }

    #[test]
    fn approval_rules_count_when_required() {
        let mut m = approved(mr());
        m.approvals_required = 2;
        m.approvals_left = 1;
        assert_eq!(stage_of(&m, &ctx()).stage, MrStage::NeedsReview);
        m.approvals_left = 0;
        assert_eq!(stage_of(&m, &ctx()).stage, MrStage::Ready);
    }

    #[test]
    fn change_request_goes_stale_after_a_push() {
        let mut m = mr();
        m.reviewers = vec![MrReviewer {
            username: "meera".into(),
            state: ReviewerState::ChangesRequested,
        }];
        let mut c = ctx();
        c.last_changes_requested_at = Some("2026-12-01T10:00:00.000Z".into());
        c.last_push_at = Some("2026-12-01T09:00:00.000Z".into());
        let s = stage_of(&m, &c);
        assert_eq!(s.stage, MrStage::ChangesRequested);
        assert_eq!(s.waiting_on, vec!["ravi"]);
        c.last_push_at = Some("2026-12-02T09:00:00.000Z".into());
        assert_eq!(stage_of(&m, &c).stage, MrStage::NeedsReview);
    }

    #[test]
    fn warden_label_counts_only_for_reviewed_head() {
        let mut m = approved(mr());
        m.labels = vec![CHANGES_LABEL.into()];
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::ChangesRequested);
        assert_eq!(
            s.blockers[0],
            Blocker::ChangesRequested {
                by: vec!["warden".into()]
            }
        );
        m.head_sha = "h3".into();
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::Approved);
        assert_eq!(s.waiting_role, WaitRole::Warden);
    }

    #[test]
    fn approved_but_blocked_says_whose_move() {
        let mut m = approved(mr());
        m.pipeline = pipeline(PipelineStatus::Failed);
        m.unresolved_threads = Some(2);
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::Approved);
        assert_eq!(s.waiting_role, WaitRole::Author);
        assert_eq!(
            s.blockers,
            vec![Blocker::CiFailed, Blocker::UnresolvedThreads { count: 2 }]
        );

        let mut m = approved(mr());
        m.pipeline = pipeline(PipelineStatus::Running);
        let s = stage_of(&m, &ctx());
        assert_eq!((s.stage, s.waiting_role), (MrStage::Approved, WaitRole::Ci));
    }

    #[test]
    fn conflicts_and_rebase_block() {
        let mut m = approved(mr());
        m.has_conflicts = Some(true);
        assert!(stage_of(&m, &ctx()).blockers.contains(&Blocker::Conflicts));
        let mut m = approved(mr());
        m.merge_status = "need_rebase".into();
        assert_eq!(stage_of(&m, &ctx()).blockers, vec![Blocker::NeedsRebase]);
    }

    #[test]
    fn ready_waits_on_assignees_or_author() {
        let mut m = approved(mr());
        m.merge_status = "mergeable".into();
        m.pipeline = pipeline(PipelineStatus::Success);
        m.unresolved_threads = Some(0);
        m.has_conflicts = Some(false);
        let s = stage_of(&m, &ctx());
        assert_eq!(
            (s.stage, s.waiting_role),
            (MrStage::Ready, WaitRole::Merger)
        );
        assert_eq!(s.waiting_on, vec!["ravi"]);
        m.assignees = vec!["meera".into()];
        assert_eq!(stage_of(&m, &ctx()).waiting_on, vec!["meera"]);
    }

    #[test]
    fn unknown_forge_status_wins_over_our_checks() {
        let mut m = approved(mr());
        m.merge_status = "jira_association_missing".into();
        let s = stage_of(&m, &ctx());
        assert_eq!(s.stage, MrStage::Approved);
        assert_eq!(
            s.blockers,
            vec![Blocker::Forge {
                status: "jira_association_missing".into()
            }]
        );
        // GitHub `blocked` while not approved is just "needs approval".
        let mut m = mr();
        m.merge_status = "blocked".into();
        assert_eq!(
            stage_of(&m, &ctx()).blockers,
            vec![Blocker::NeedsApproval { left: 1 }]
        );
    }

    #[test]
    fn warden_review_not_required_for_skipped_mrs() {
        let mut m = approved(mr());
        m.last_reviewed_sha = None;
        assert_eq!(stage_of(&m, &ctx()).stage, MrStage::Approved);
        let c = StageContext {
            require_warden_review: false,
            ..Default::default()
        };
        assert_eq!(stage_of(&m, &c).stage, MrStage::Ready);
    }

    #[test]
    fn stage_since_estimates() {
        let mut m = mr();
        m.created_at = "2026-12-01T08:00:00.000Z".into();
        let ev = |kind, at: &str| MrEvent {
            id: 0,
            mr_id: 1,
            kind,
            actor: String::new(),
            at: at.into(),
            detail: String::new(),
            source: "forge".into(),
        };
        let events = vec![
            ev(MrEventKind::Opened, "2026-12-01T08:00:00.000Z"),
            ev(MrEventKind::Pushed, "2026-12-03T08:00:00.000Z"),
            ev(MrEventKind::Approved, "2026-12-04T08:00:00.000Z"),
        ];
        assert_eq!(
            estimate_stage_since(&m, MrStage::NeedsReview, &events).as_deref(),
            Some("2026-12-03T08:00:00.000Z")
        );
        assert_eq!(
            estimate_stage_since(&m, MrStage::Ready, &events).as_deref(),
            Some("2026-12-04T08:00:00.000Z")
        );
        assert_eq!(
            estimate_stage_since(&m, MrStage::Draft, &[]).as_deref(),
            Some("2026-12-01T08:00:00.000Z")
        );
    }
}
