// OWNER: forge
//! MR workspace sync, run after each poll of a project:
//! 1. fetch merged/closed MRs updated since the last sync (first run: the last [`HISTORY_DAYS`]);
//! 2. enrich MRs that changed (reviewer states, approvals, threads, checks) and store their activity;
//! 3. work out every MR's stage ([`crate::stage`]) and record stage changes as `warden` events;
//! 4. drop merged/closed MRs older than [`HISTORY_DAYS`] that Warden never reviewed.
//!
//! Enrichment costs a few API calls per MR, so it only runs for MRs whose `updated_at` moved since
//! the last sync, whose pipeline is still running, or whose details are older than
//! [`REFRESH_MINUTES`] (pipelines and approvals don't always bump `updated_at`). At most
//! [`ENRICH_PER_SYNC`] MRs per run; the rest wait for the next poll (open MRs first).
//! A failing forge call is logged and skipped: the poll itself never fails because of this step.

use chrono::{DateTime, Duration, Utc};
use futures::stream::{self, StreamExt};

use crate::db::{format_ts, Db};
use crate::error::Result;
use crate::forge::{skip_reason, ForgeProvider};
use crate::poller::BranchFilter;
use crate::stage::{estimate_stage_since, stage_of, StageContext};
use crate::types::{ForgeEvent, MergeRequest, MrEventKind, Project};

/// How far back merged/closed MRs are kept (timeline and people stats).
pub const HISTORY_DAYS: i64 = 90;
pub const ENRICH_PER_SYNC: usize = 25;
pub const REFRESH_MINUTES: i64 = 15;
const ENRICH_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncReport {
    pub closed_fetched: usize,
    pub enriched: usize,
    pub enrich_failed: usize,
    /// MRs that needed enrichment but were left for the next sync (per-run cap).
    pub deferred: usize,
    pub events_added: u64,
    pub stage_changes: usize,
    pub pruned: u64,
}

fn parse(ts: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(ts.trim())
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Whether `mr` needs a fresh `enrich_mr` call at `now`.
pub fn needs_enrich(mr: &MergeRequest, now: DateTime<Utc>) -> bool {
    let Some(synced) = mr.details_synced_at.as_deref().and_then(parse) else {
        return true;
    };
    if parse(&mr.updated_at).is_some_and(|u| u > synced) {
        return true;
    }
    mr.state == "opened"
        && (mr.pipeline.as_ref().is_some_and(|p| p.status.is_active())
            || now - synced > Duration::minutes(REFRESH_MINUTES))
}

/// [`sync_project`] at the current time.
pub async fn sync_project_now(
    db: &Db,
    provider: &dyn ForgeProvider,
    project: &Project,
) -> Result<SyncReport> {
    sync_project(db, provider, project, Utc::now()).await
}

pub async fn sync_project(
    db: &Db,
    provider: &dyn ForgeProvider,
    project: &Project,
    now: DateTime<Utc>,
) -> Result<SyncReport> {
    let mut report = SyncReport::default();
    let cutoff = now - Duration::days(HISTORY_DAYS);
    let filter = BranchFilter::new(&project.target_branches)?;

    // 1. Merged / closed since the last sync (a minute of overlap; upserts are idempotent).
    //    Dates are compared parsed: self-hosted GitLab may answer with local offsets.
    let stored = db.list_mrs(Some(project.id)).await?;
    let since = stored
        .iter()
        .filter(|m| m.state != "opened")
        .filter_map(|m| parse(&m.updated_at))
        .max()
        .map(|t| (t - Duration::minutes(1)).max(cutoff))
        .unwrap_or(cutoff);
    match provider.list_closed_mrs(project, &format_ts(since)).await {
        Ok(closed) => {
            for mut mr in closed {
                if !filter.matches(&mr.target_branch) {
                    continue;
                }
                mr.project_id = project.id;
                db.upsert_mr(&mr).await?;
                report.closed_fetched += 1;
            }
        }
        Err(e) => tracing::warn!(project = %project.name, error = %e, "closed MR sync failed"),
    }

    // 2. Enrich what changed, open MRs first, newest first.
    let mut todo: Vec<MergeRequest> = db
        .list_mrs(Some(project.id))
        .await?
        .into_iter()
        .filter(|m| {
            (m.state == "opened" || parse(&m.updated_at).is_some_and(|u| u >= cutoff))
                && needs_enrich(m, now)
        })
        .collect();
    todo.sort_by(|a, b| {
        (b.state == "opened")
            .cmp(&(a.state == "opened"))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    report.deferred = todo.len().saturating_sub(ENRICH_PER_SYNC);
    todo.truncate(ENRICH_PER_SYNC);

    let results: Vec<(MergeRequest, Result<Vec<ForgeEvent>>)> = stream::iter(todo)
        .map(|mut mr| async move {
            let r = provider.enrich_mr(project, &mut mr).await;
            (mr, r)
        })
        .buffer_unordered(ENRICH_CONCURRENCY)
        .collect()
        .await;
    let synced_at = format_ts(now);
    for (mr, res) in results {
        match res {
            Ok(events) => {
                db.update_mr_enrichment(&mr, &synced_at).await?;
                report.events_added += db.insert_mr_events(mr.id, "forge", &events).await?;
                report.enriched += 1;
            }
            Err(e) => {
                report.enrich_failed += 1;
                tracing::warn!(project = %project.name, iid = mr.iid, error = %e, "MR enrichment failed");
            }
        }
    }

    // 3. Stages.
    for mr in db.list_mrs(Some(project.id)).await? {
        if update_stage(db, project, &mr, &synced_at).await? {
            report.stage_changes += 1;
        }
    }

    // 4. Retention.
    let old: Vec<i64> = db
        .list_mrs(Some(project.id))
        .await?
        .into_iter()
        .filter(|m| m.state != "opened" && parse(&m.updated_at).is_some_and(|u| u < cutoff))
        .map(|m| m.id)
        .collect();
    report.pruned = db.prune_unreviewed_mrs(&old).await?;
    Ok(report)
}

/// Whether Warden is expected to review `mr` (stage rule "Warden reviewed the head").
pub fn requires_warden_review(project: &Project, mr: &MergeRequest) -> bool {
    project.enabled && !crate::pipeline::is_local_project(project) && skip_reason(mr).is_none()
}

/// Works out `mr`'s stage and stores it; a change is recorded as a `warden` stage event.
/// Returns whether the stage changed (the first computation is not a change).
pub async fn update_stage(
    db: &Db,
    project: &Project,
    mr: &MergeRequest,
    synced_at: &str,
) -> Result<bool> {
    let events = db.list_mr_events(mr.id).await?;
    let ctx = StageContext::from_events(&events, requires_warden_review(project, mr));
    let info = stage_of(mr, &ctx);
    let first_time = mr.stage_since.is_none();
    if !first_time && info.stage == mr.stage {
        return Ok(false);
    }
    let since = if first_time {
        estimate_stage_since(mr, info.stage, &events)
    } else {
        let ev = ForgeEvent {
            key: format!("stage:{synced_at}:{}", info.stage),
            kind: MrEventKind::Stage,
            actor: String::new(),
            at: synced_at.to_string(),
            detail: format!("{}>{}", mr.stage, info.stage),
        };
        db.insert_mr_events(mr.id, "warden", &[ev]).await?;
        Some(synced_at.to_string())
    };
    db.set_stage(mr.id, info.stage, since.as_deref()).await?;
    Ok(!first_time)
}

/// Re-reads one MR from the forge right away (after an action, or when its page opens):
/// list fields, enrichment, events and stage. Returns the stored MR.
pub async fn refresh_mr(
    db: &Db,
    provider: &dyn ForgeProvider,
    project: &Project,
    iid: u64,
    now: DateTime<Utc>,
) -> Result<MergeRequest> {
    let mut fresh = provider.get_mr(project, iid).await?;
    fresh.project_id = project.id;
    let id = db.upsert_mr(&fresh).await?;
    let mut mr = db.get_mr(id).await?;
    let synced_at = format_ts(now);
    match provider.enrich_mr(project, &mut mr).await {
        Ok(events) => {
            db.update_mr_enrichment(&mr, &synced_at).await?;
            db.insert_mr_events(mr.id, "forge", &events).await?;
        }
        Err(e) => tracing::warn!(iid, error = %e, "MR refresh: enrichment failed"),
    }
    let mr = db.get_mr(id).await?;
    update_stage(db, project, &mr, &synced_at).await?;
    db.get_mr(id).await
}
