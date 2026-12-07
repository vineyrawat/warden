// OWNER: forge
//! MR workspace views built from stored MRs and their events: the rows the Inbox, Board and
//! "Your turn" screens show, the timeline, the people table, and the "your move" notifications.
//! Everything here reads the database only; forge calls happen in `sync` and the commands.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::Db;
use crate::error::Result;
use crate::forge::MrActionKind;
use crate::pipeline::is_local_project;
use crate::stage::{stage_of, Blocker, StageContext, StageInfo};
use crate::sync::requires_warden_review;
use crate::types::{
    CiStatus, CiSummary, FindingCounts, FindingStatus, ForgeKind, MergeRequest, MrEvent,
    MrEventKind, MrRow, MrStage, PipelineStatus, Project,
};

/// Why an MR is waiting on you.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub enum TurnReason {
    /// You are a reviewer who hasn't approved yet.
    ReviewRequested,
    /// Someone asked for changes on your MR.
    ChangesRequested,
    /// The pipeline failed on your MR.
    CiFailed,
    /// Approved, but conflicts / rebase / threads / the forge block your MR.
    Blocked,
    /// Approved and green: yours to merge.
    ReadyToMerge,
}

impl TurnReason {
    /// Text for notifications and the Your turn list.
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReviewRequested => "Review requested",
            Self::ChangesRequested => "Changes requested on your MR",
            Self::CiFailed => "Pipeline failed on your MR",
            Self::Blocked => "Approved, but blocked",
            Self::ReadyToMerge => "Ready to merge",
        }
    }
}

fn parse(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts.trim())
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.eq_ignore_ascii_case(b)
}

/// Whose move it is for `me`, from the stage rules. Drafts are never "your turn" (the author
/// knows), and closed / merged MRs never are.
pub fn turn_reason(mr: &MergeRequest, info: &StageInfo, me: &str) -> Option<TurnReason> {
    if me.is_empty() || mr.state != "opened" {
        return None;
    }
    let author = same(&mr.author, me);
    let waiting = info.waiting_on.iter().any(|w| same(w, me));
    let has = |f: fn(&Blocker) -> bool| info.blockers.iter().any(f);
    match info.stage {
        MrStage::Draft | MrStage::Merged | MrStage::Closed => None,
        MrStage::NeedsReview if waiting && !author => Some(TurnReason::ReviewRequested),
        MrStage::ChangesRequested if author => Some(TurnReason::ChangesRequested),
        MrStage::Ready if waiting => Some(TurnReason::ReadyToMerge),
        _ if author && has(|b| matches!(b, Blocker::CiFailed)) => Some(TurnReason::CiFailed),
        MrStage::Approved if author && waiting => Some(TurnReason::Blocked),
        _ => None,
    }
}

/// Stage info for a stored MR (reads its events).
pub async fn stage_info(db: &Db, project: &Project, mr: &MergeRequest) -> Result<StageInfo> {
    let events = db.list_mr_events(mr.id).await?;
    let ctx = StageContext::from_events(&events, requires_warden_review(project, mr));
    Ok(stage_of(mr, &ctx))
}

/// Which MRs [`mr_rows`] returns.
#[derive(Debug, Clone, Copy, Default)]
pub struct RowFilter {
    pub project_id: Option<i64>,
    /// Also merged / closed MRs that ended in the last N days (`None` = open only).
    pub closed_days: Option<i64>,
}

/// One row per MR with its review run, counts, stage and your-turn flags. `me` maps a project id
/// to the token owner's username on that project's forge.
pub async fn mr_rows(
    db: &Db,
    filter: RowFilter,
    me: &HashMap<i64, String>,
    now: DateTime<Utc>,
) -> Result<Vec<MrRow>> {
    let projects: HashMap<i64, Project> = db
        .list_projects()
        .await?
        .into_iter()
        .map(|p| (p.id, p))
        .collect();
    let since = filter.closed_days.map(|d| now - Duration::days(d));
    let mut rows = Vec::new();
    for mr in db.list_mrs(filter.project_id).await? {
        let Some(project) = projects.get(&mr.project_id) else {
            continue;
        };
        let local = is_local_project(project);
        if !local && mr.state != "opened" {
            let ended = mr
                .merged_at
                .as_deref()
                .or(mr.closed_at.as_deref())
                .and_then(parse)
                .or_else(|| parse(&mr.updated_at));
            match (since, ended) {
                (Some(s), Some(e)) if e >= s => {}
                _ => continue,
            }
        }
        rows.push(build_row(db, project, mr, me.get(&project.id).map(String::as_str)).await?);
    }
    Ok(rows)
}

/// One [`MrRow`] (also used by the MR page).
pub async fn build_row(
    db: &Db,
    project: &Project,
    mr: MergeRequest,
    me: Option<&str>,
) -> Result<MrRow> {
    let local = is_local_project(project);
    let latest_run = db.latest_run_for_mr(mr.id).await?;
    let mut counts = FindingCounts::default();
    let mut ci = CiSummary::default();
    if let Some(run) = &latest_run {
        for f in db.list_findings(run.id).await? {
            match f.status {
                FindingStatus::Draft | FindingStatus::Approved => counts.draft += 1,
                FindingStatus::Posted | FindingStatus::Resolved => counts.posted += 1,
                FindingStatus::Rejected => counts.rejected += 1,
                FindingStatus::Dismissed => {}
            }
        }
        for j in db.list_ci_jobs(run.id).await? {
            ci.total += 1;
            match j.status {
                CiStatus::Passed => ci.passed += 1,
                CiStatus::Failed | CiStatus::TimedOut => ci.failed += 1,
                CiStatus::Running | CiStatus::Pending => ci.running += 1,
                _ => {}
            }
        }
    }
    let info = if local {
        StageInfo::default()
    } else {
        stage_info(db, project, &mr).await?
    };
    let me = me.unwrap_or("");
    let mine = same(&mr.author, me) || mr.assignees.iter().any(|a| same(a, me));
    let your_turn = if local {
        None
    } else {
        turn_reason(&mr, &info, me)
    };
    let behind_review = !local
        && mr
            .last_reviewed_sha
            .as_deref()
            .is_some_and(|s| !s.is_empty() && s != mr.head_sha);
    let mut mr = mr;
    if local {
        mr.project_id = 0;
    }
    Ok(MrRow {
        mr,
        project_name: project.name.clone(),
        latest_run,
        finding_counts: counts,
        ci_summary: ci,
        stage_info: info,
        behind_review,
        mine,
        your_turn,
    })
}

// ---------------------------------------------------------------------------------------------
// MR page
// ---------------------------------------------------------------------------------------------

/// `get_mr_page`: what the MR page needs before any live forge call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct MrPage {
    pub row: MrRow,
    pub forge: ForgeKind,
    pub events: Vec<MrEvent>,
    /// Actions this forge (and Warden) can perform on the MR.
    pub actions: Vec<MrActionKind>,
    /// Your username on this forge, if known.
    pub me: Option<String>,
    /// Posting is paused: every write is refused until it is resumed.
    pub paused: bool,
}

// ---------------------------------------------------------------------------------------------
// Timeline
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct TimelineSegment {
    pub stage: MrStage,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct TimelineMark {
    pub kind: MrEventKind,
    pub at: String,
    pub actor: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct TimelineRow {
    #[ts(type = "number")]
    pub mr_id: i64,
    #[ts(type = "number")]
    pub project_id: i64,
    pub project_name: String,
    #[ts(type = "number")]
    pub iid: u64,
    pub title: String,
    pub author: String,
    pub assignees: Vec<String>,
    /// `opened` | `merged` | `closed`
    pub state: String,
    pub stage: MrStage,
    pub created_at: String,
    /// Merged / closed time; `None` while open.
    pub ended_at: Option<String>,
    /// Days from creation to `ended_at` (or now).
    pub open_days: f64,
    /// Days since the last activity (push, review, comment, stage change).
    pub idle_days: f64,
    /// Days in the current stage.
    pub stage_days: f64,
    /// Coloured spans, oldest first, clipped to the window.
    pub segments: Vec<TimelineSegment>,
    /// Pushes, reviews, approvals and comments inside the window.
    pub marks: Vec<TimelineMark>,
    /// History before Warden watched the MR is estimated.
    pub partial: bool,
}

const MARK_KINDS: &[MrEventKind] = &[
    MrEventKind::Pushed,
    MrEventKind::Approved,
    MrEventKind::ChangesRequested,
    MrEventKind::Reviewed,
    MrEventKind::Commented,
];

fn days_between(a: DateTime<Utc>, b: DateTime<Utc>) -> f64 {
    ((b - a).num_minutes().max(0) as f64 / 1440.0 * 10.0).round() / 10.0
}

/// Builds one timeline row; `None` when the MR's life doesn't touch the window.
pub fn timeline_row(
    mr: &MergeRequest,
    project_name: &str,
    events: &[MrEvent],
    window_start: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<TimelineRow> {
    let fmt = crate::db::format_ts;
    let start = parse(&mr.created_at)
        .or_else(|| events.iter().filter_map(|e| parse(&e.at)).min())
        .unwrap_or(now);
    let ended = match mr.state.as_str() {
        "merged" => mr.merged_at.as_deref().and_then(parse),
        "closed" => mr.closed_at.as_deref().and_then(parse),
        _ => None,
    }
    .or_else(|| (mr.state != "opened").then(|| parse(&mr.updated_at)).flatten());
    let end = ended.unwrap_or(now).max(start);
    if end < window_start {
        return None;
    }

    // Stage transitions Warden recorded (`from>to`), clamped to the MR's life.
    let mut transitions: Vec<(DateTime<Utc>, MrStage, MrStage)> = events
        .iter()
        .filter(|e| e.kind == MrEventKind::Stage)
        .filter_map(|e| {
            let (from, to) = e.detail.split_once('>')?;
            Some((
                parse(&e.at)?.clamp(start, end),
                from.parse().ok()?,
                to.parse().ok()?,
            ))
        })
        .collect();
    transitions.sort_by_key(|t| t.0);

    let mut spans: Vec<(DateTime<Utc>, MrStage)> = Vec::new();
    let partial;
    if let Some(first) = transitions.first() {
        partial = false;
        spans.push((start, first.1));
        spans.extend(transitions.iter().map(|t| (t.0, t.2)));
    } else {
        let since = mr
            .stage_since
            .as_deref()
            .and_then(parse)
            .unwrap_or(start)
            .clamp(start, end);
        partial = since > start;
        if partial {
            let before = if mr.draft {
                MrStage::Draft
            } else {
                MrStage::NeedsReview
            };
            spans.push((start, before));
        }
        spans.push((since, mr.stage));
    }

    let mut segments = Vec::new();
    for (i, (from, stage)) in spans.iter().enumerate() {
        if matches!(stage, MrStage::Merged | MrStage::Closed) {
            continue;
        }
        let to = spans.get(i + 1).map(|s| s.0).unwrap_or(end);
        let from = (*from).max(window_start);
        if to <= from {
            continue;
        }
        match segments.last_mut() {
            Some(TimelineSegment { stage: s, to: t, .. }) if *s == *stage => *t = fmt(to),
            _ => segments.push(TimelineSegment {
                stage: *stage,
                from: fmt(from),
                to: fmt(to),
            }),
        }
    }

    let marks = events
        .iter()
        .filter(|e| MARK_KINDS.contains(&e.kind))
        .filter(|e| parse(&e.at).is_some_and(|t| t >= window_start && t <= end))
        .map(|e| TimelineMark {
            kind: e.kind,
            at: e.at.clone(),
            actor: e.actor.clone(),
        })
        .collect();
    let last_activity = events
        .iter()
        .filter_map(|e| parse(&e.at))
        .max()
        .unwrap_or(start)
        .max(parse(&mr.updated_at).unwrap_or(start));
    let stage_since = mr.stage_since.as_deref().and_then(parse).unwrap_or(start);

    Some(TimelineRow {
        mr_id: mr.id,
        project_id: mr.project_id,
        project_name: project_name.to_string(),
        iid: mr.iid,
        title: mr.title.clone(),
        author: mr.author.clone(),
        assignees: mr.assignees.clone(),
        state: mr.state.clone(),
        stage: mr.stage,
        created_at: fmt(start),
        ended_at: ended.map(fmt),
        open_days: days_between(start, end),
        idle_days: if ended.is_some() {
            0.0
        } else {
            days_between(last_activity, now)
        },
        stage_days: if ended.is_some() {
            0.0
        } else {
            days_between(stage_since, now)
        },
        segments,
        marks,
        partial,
    })
}

/// Timeline rows for MRs alive in the last `days` days, newest first.
pub async fn timeline(db: &Db, days: i64, now: DateTime<Utc>) -> Result<Vec<TimelineRow>> {
    let window_start = now - Duration::days(days.max(1));
    let projects: HashMap<i64, Project> = db
        .list_projects()
        .await?
        .into_iter()
        .filter(|p| !is_local_project(p))
        .map(|p| (p.id, p))
        .collect();
    let mut out = Vec::new();
    for mr in db.list_mrs(None).await? {
        let Some(p) = projects.get(&mr.project_id) else {
            continue;
        };
        let events = db.list_mr_events(mr.id).await?;
        if let Some(row) = timeline_row(&mr, &p.name, &events, window_start, now) {
            out.push(row);
        }
    }
    out.sort_by(|a, b| {
        (b.ended_at.is_none())
            .cmp(&a.ended_at.is_none())
            .then_with(|| b.created_at.cmp(&a.created_at))
    });
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// People
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct MrRef {
    #[ts(type = "number")]
    pub mr_id: i64,
    #[ts(type = "number")]
    pub iid: u64,
    pub title: String,
    pub project_name: String,
    /// When it started waiting on this person (stage start).
    pub since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../ui/src/bindings/")]
pub struct PersonStats {
    pub username: String,
    /// Open MRs they authored.
    pub authored_open: u32,
    /// Open MRs assigned to them.
    pub assigned_open: u32,
    /// Open MRs where they are a reviewer who hasn't approved.
    pub reviewing_open: u32,
    /// Open MRs whose next move is theirs (stage rules), oldest wait first.
    pub waiting_on_them: Vec<MrRef>,
    pub oldest_wait_since: Option<String>,
    /// Their MRs merged in the window.
    pub merged: u32,
    /// Median hours from opening to merge for those MRs.
    pub median_merge_hours: Option<f64>,
}

/// One row per person seen on open MRs or merges in the window, busiest first. `rows` should
/// hold open MRs plus merged / closed ones of the window (see [`mr_rows`]).
pub fn people_stats(rows: &[MrRow], days: i64, now: DateTime<Utc>) -> Vec<PersonStats> {
    let window_start = now - Duration::days(days.max(1));
    #[derive(Default)]
    struct Acc {
        name: String,
        authored: u32,
        assigned: u32,
        reviewing: u32,
        waiting: Vec<MrRef>,
        merge_hours: Vec<f64>,
    }
    let mut people: HashMap<String, Acc> = HashMap::new();
    fn entry<'a>(people: &'a mut HashMap<String, Acc>, name: &str) -> Option<&'a mut Acc> {
        let n = name.trim();
        if n.is_empty() {
            return None;
        }
        let acc = people.entry(n.to_ascii_lowercase()).or_default();
        if acc.name.is_empty() {
            acc.name = n.to_string();
        }
        Some(acc)
    }
    macro_rules! get {
        ($n:expr) => {
            entry(&mut people, $n)
        };
    }
    for row in rows.iter().filter(|r| r.mr.project_id != 0) {
        let mr = &row.mr;
        if mr.state == "opened" {
            if let Some(a) = get!(&mr.author) {
                a.authored += 1;
            }
            let mut seen = HashSet::new();
            for who in &mr.assignees {
                if seen.insert(who.to_ascii_lowercase()) {
                    if let Some(a) = get!(who) {
                        a.assigned += 1;
                    }
                }
            }
            for r in &mr.reviewers {
                if !matches!(r.state, crate::types::ReviewerState::Approved) {
                    if let Some(a) = get!(&r.username) {
                        a.reviewing += 1;
                    }
                }
            }
            let mut seen = HashSet::new();
            for who in &row.stage_info.waiting_on {
                if row.stage_info.stage == MrStage::Draft || !seen.insert(who.to_ascii_lowercase())
                {
                    continue;
                }
                if let Some(a) = get!(who) {
                    a.waiting.push(MrRef {
                        mr_id: mr.id,
                        iid: mr.iid,
                        title: mr.title.clone(),
                        project_name: row.project_name.clone(),
                        since: mr.stage_since.clone(),
                    });
                }
            }
        } else if mr.state == "merged" {
            let (Some(opened), Some(merged)) = (
                parse(&mr.created_at),
                mr.merged_at.as_deref().and_then(parse),
            ) else {
                continue;
            };
            if merged < window_start {
                continue;
            }
            if let Some(a) = get!(&mr.author) {
                a.merge_hours
                    .push(((merged - opened).num_minutes().max(0) as f64) / 60.0);
            }
        }
    }
    let mut out: Vec<PersonStats> = people
        .into_values()
        .map(|mut a| {
            a.waiting.sort_by(|x, y| x.since.cmp(&y.since));
            a.merge_hours.sort_by(|x, y| x.total_cmp(y));
            let median = match a.merge_hours.len() {
                0 => None,
                n if n % 2 == 1 => Some(a.merge_hours[n / 2]),
                n => Some((a.merge_hours[n / 2 - 1] + a.merge_hours[n / 2]) / 2.0),
            }
            .map(|h| (h * 10.0).round() / 10.0);
            PersonStats {
                username: a.name,
                authored_open: a.authored,
                assigned_open: a.assigned,
                reviewing_open: a.reviewing,
                oldest_wait_since: a.waiting.iter().filter_map(|w| w.since.clone()).min(),
                waiting_on_them: a.waiting,
                merged: a.merge_hours.len() as u32,
                median_merge_hours: median,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.waiting_on_them
            .len()
            .cmp(&a.waiting_on_them.len())
            .then(b.authored_open.cmp(&a.authored_open))
            .then_with(|| a.username.to_ascii_lowercase().cmp(&b.username.to_ascii_lowercase()))
    });
    out
}

// ---------------------------------------------------------------------------------------------
// Your turn: what changed since the last look (notifications)
// ---------------------------------------------------------------------------------------------

/// An MR that became your move (or your move for a new reason).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnNotice {
    pub mr_id: i64,
    pub iid: u64,
    pub title: String,
    pub project_name: String,
    pub reason: TurnReason,
}

/// Compares the previous your-turn map (mr id -> reason) with the current rows. Returns the
/// MRs that newly need you, plus your MRs whose pipeline just failed (even when it was already
/// your move for another reason). `previous = None` (first look after start) returns nothing.
pub fn turn_notices(
    previous: Option<&HashMap<i64, TurnReason>>,
    previous_failed: &HashSet<i64>,
    rows: &[MrRow],
) -> Vec<TurnNotice> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in rows {
        let Some(reason) = row.your_turn else {
            continue;
        };
        let ci_failed_now = row.mine
            && row
                .mr
                .pipeline
                .as_ref()
                .is_some_and(|p| p.status == PipelineStatus::Failed);
        let changed = previous.get(&row.mr.id) != Some(&reason);
        let new_failure = ci_failed_now && !previous_failed.contains(&row.mr.id);
        if changed && reason != TurnReason::Blocked {
            out.push(notice(row, reason));
        } else if new_failure {
            out.push(notice(row, TurnReason::CiFailed));
        }
    }
    out
}

fn notice(row: &MrRow, reason: TurnReason) -> TurnNotice {
    TurnNotice {
        mr_id: row.mr.id,
        iid: row.mr.iid,
        title: row.mr.title.clone(),
        project_name: row.project_name.clone(),
        reason,
    }
}

/// Your-turn map and failed-pipeline set of `rows` (input for the next [`turn_notices`]).
pub fn turn_state(rows: &[MrRow]) -> (HashMap<i64, TurnReason>, HashSet<i64>) {
    let map = rows
        .iter()
        .filter_map(|r| r.your_turn.map(|t| (r.mr.id, t)))
        .collect();
    let failed = rows
        .iter()
        .filter(|r| {
            r.mine
                && r.mr
                    .pipeline
                    .as_ref()
                    .is_some_and(|p| p.status == PipelineStatus::Failed)
        })
        .map(|r| r.mr.id)
        .collect();
    (map, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::WaitRole;
    use crate::types::{ForgePipeline, MrReviewer, ReviewerState};

    fn ts(s: &str) -> DateTime<Utc> {
        parse(s).unwrap()
    }

    fn mr(id: i64) -> MergeRequest {
        MergeRequest {
            id,
            project_id: 1,
            iid: id as u64,
            title: format!("MR {id}"),
            author: "ravi".into(),
            state: "opened".into(),
            head_sha: "h".into(),
            created_at: "2026-12-01T00:00:00Z".into(),
            updated_at: "2026-12-01T00:00:00Z".into(),
            ..Default::default()
        }
    }

    fn info(stage: MrStage, waiting: &[&str], blockers: Vec<Blocker>) -> StageInfo {
        StageInfo {
            stage,
            waiting_role: WaitRole::Author,
            waiting_on: waiting.iter().map(|s| s.to_string()).collect(),
            blockers,
        }
    }

    #[test]
    fn turn_reasons_follow_the_stage() {
        let m = mr(1);
        let nr = info(MrStage::NeedsReview, &["meera"], vec![]);
        assert_eq!(turn_reason(&m, &nr, "Meera"), Some(TurnReason::ReviewRequested));
        assert_eq!(turn_reason(&m, &nr, "ravi"), None);
        let cr = info(MrStage::ChangesRequested, &["ravi"], vec![]);
        assert_eq!(turn_reason(&m, &cr, "ravi"), Some(TurnReason::ChangesRequested));
        let ci = info(MrStage::Approved, &["ravi"], vec![Blocker::CiFailed]);
        assert_eq!(turn_reason(&m, &ci, "ravi"), Some(TurnReason::CiFailed));
        let conflicts = info(MrStage::Approved, &["ravi"], vec![Blocker::Conflicts]);
        assert_eq!(turn_reason(&m, &conflicts, "ravi"), Some(TurnReason::Blocked));
        let ready = info(MrStage::Ready, &["tom"], vec![]);
        assert_eq!(turn_reason(&m, &ready, "tom"), Some(TurnReason::ReadyToMerge));
        assert_eq!(turn_reason(&m, &ready, "ravi"), None);
        let draft = info(MrStage::Draft, &["ravi"], vec![]);
        assert_eq!(turn_reason(&m, &draft, "ravi"), None);
        // CI failed on your MR while it waits for review: still your move.
        let nr_ci = info(MrStage::NeedsReview, &["meera"], vec![Blocker::CiFailed]);
        assert_eq!(turn_reason(&m, &nr_ci, "ravi"), Some(TurnReason::CiFailed));
        let mut merged = mr(2);
        merged.state = "merged".into();
        assert_eq!(turn_reason(&merged, &ready, "tom"), None);
        assert_eq!(turn_reason(&m, &nr, ""), None);
    }

    fn stage_ev(at: &str, from: &str, to: &str) -> MrEvent {
        MrEvent {
            id: 0,
            mr_id: 1,
            kind: MrEventKind::Stage,
            actor: String::new(),
            at: at.into(),
            detail: format!("{from}>{to}"),
            source: "warden".into(),
        }
    }

    #[test]
    fn timeline_segments_follow_stage_events() {
        let now = ts("2026-12-07T00:00:00Z");
        let mut m = mr(1);
        m.stage = MrStage::Approved;
        let events = vec![
            stage_ev("2026-12-02T00:00:00Z", "needs_review", "changes_requested"),
            stage_ev("2026-12-04T00:00:00Z", "changes_requested", "approved"),
            MrEvent {
                kind: MrEventKind::Pushed,
                at: "2026-12-03T00:00:00Z".into(),
                actor: "ravi".into(),
                ..stage_ev("2026-12-03T00:00:00Z", "a", "b")
            },
        ];
        let row = timeline_row(&m, "api", &events, now - Duration::days(14), now).unwrap();
        let stages: Vec<MrStage> = row.segments.iter().map(|s| s.stage).collect();
        assert_eq!(
            stages,
            vec![MrStage::NeedsReview, MrStage::ChangesRequested, MrStage::Approved]
        );
        assert_eq!(row.segments[0].from, "2026-12-01T00:00:00.000Z");
        assert_eq!(row.segments[2].to, "2026-12-07T00:00:00.000Z");
        assert_eq!(row.marks.len(), 1);
        assert_eq!(row.open_days, 6.0);
        assert!(!row.partial);
        assert_eq!(row.ended_at, None);
    }

    #[test]
    fn timeline_clips_to_window_and_drops_old_mrs() {
        let now = ts("2026-12-07T00:00:00Z");
        let mut m = mr(1);
        m.state = "merged".into();
        m.stage = MrStage::Merged;
        m.created_at = "2026-11-01T00:00:00Z".into();
        m.merged_at = Some("2026-11-05T00:00:00Z".into());
        assert!(timeline_row(&m, "api", &[], now - Duration::days(14), now).is_none());

        // Merged inside the window: the "merged" stage is not drawn, earlier part clipped.
        m.merged_at = Some("2026-12-03T00:00:00Z".into());
        m.stage_since = Some("2026-12-03T00:00:00Z".into());
        let row = timeline_row(&m, "api", &[], now - Duration::days(7), now).unwrap();
        assert_eq!(row.segments.len(), 1);
        assert_eq!(row.segments[0].stage, MrStage::NeedsReview);
        assert_eq!(row.segments[0].from, "2026-11-30T00:00:00.000Z");
        assert_eq!(row.segments[0].to, "2026-12-03T00:00:00.000Z");
        assert!(row.partial);
        assert_eq!(row.ended_at.as_deref(), Some("2026-12-03T00:00:00.000Z"));
    }

    fn row(m: MergeRequest, info: StageInfo) -> MrRow {
        MrRow {
            mr: m,
            project_name: "api".into(),
            stage_info: info,
            ..Default::default()
        }
    }

    #[test]
    fn people_count_load_waits_and_merge_time() {
        let now = ts("2026-12-07T00:00:00Z");
        let mut a = mr(1);
        a.assignees = vec!["ravi".into()];
        a.reviewers = vec![
            MrReviewer {
                username: "meera".into(),
                state: ReviewerState::Pending,
            },
            MrReviewer {
                username: "tom".into(),
                state: ReviewerState::Approved,
            },
        ];
        a.stage_since = Some("2026-12-02T00:00:00Z".into());
        let mut b = mr(2);
        b.author = "meera".into();
        b.stage_since = Some("2026-12-05T00:00:00Z".into());
        let mut merged = mr(3);
        merged.state = "merged".into();
        merged.created_at = "2026-12-01T00:00:00Z".into();
        merged.merged_at = Some("2026-12-02T12:00:00Z".into());
        let rows = vec![
            row(a, info(MrStage::NeedsReview, &["meera"], vec![])),
            row(b, info(MrStage::ChangesRequested, &["meera"], vec![])),
            row(merged, StageInfo::default()),
        ];
        let people = people_stats(&rows, 30, now);
        assert_eq!(people[0].username, "meera");
        assert_eq!(people[0].waiting_on_them.len(), 2);
        assert_eq!(
            people[0].oldest_wait_since.as_deref(),
            Some("2026-12-02T00:00:00Z")
        );
        assert_eq!(people[0].reviewing_open, 1);
        assert_eq!(people[0].authored_open, 1);
        let ravi = people.iter().find(|p| p.username == "ravi").unwrap();
        assert_eq!(ravi.authored_open, 1);
        assert_eq!(ravi.assigned_open, 1);
        assert_eq!(ravi.merged, 1);
        assert_eq!(ravi.median_merge_hours, Some(36.0));
        assert!(people.iter().all(|p| p.username != "tom" || p.reviewing_open == 0));
    }

    #[test]
    fn notices_only_for_new_turns_and_new_failures() {
        let mut r1 = row(mr(1), StageInfo::default());
        r1.your_turn = Some(TurnReason::ReviewRequested);
        let mut r2 = row(mr(2), StageInfo::default());
        r2.mine = true;
        r2.your_turn = Some(TurnReason::ChangesRequested);
        r2.mr.pipeline = Some(ForgePipeline {
            status: PipelineStatus::Failed,
            ..Default::default()
        });
        let rows = vec![r1.clone(), r2.clone()];
        assert!(turn_notices(None, &HashSet::new(), &rows).is_empty());

        let mut prev = HashMap::new();
        prev.insert(2, TurnReason::ChangesRequested);
        let n = turn_notices(Some(&prev), &HashSet::new(), &rows);
        assert_eq!(n.len(), 2);
        assert_eq!(n[0].reason, TurnReason::ReviewRequested);
        assert_eq!(n[1].reason, TurnReason::CiFailed);

        let (map, failed) = turn_state(&rows);
        assert!(turn_notices(Some(&map), &failed, &rows).is_empty());
    }
}
