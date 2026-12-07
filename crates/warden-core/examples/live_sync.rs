//! Read-only check of the MR workspace sync against the real forges, on a COPY of Warden's DB.
//! Uses the tokens Warden saved in the macOS Keychain. Makes GET requests only.
//!
//!   sqlite3 ~/Library/Application\ Support/Warden/warden.db ".backup /tmp/copy.db"
//!   cargo run -p warden-core --example live_sync -- /tmp/copy.db
use warden_core::db::Db;
use warden_core::forge::{provider_for, skip_reason};
use warden_core::poller::Poller;
use warden_core::secrets;
use warden_core::stage::{stage_of, StageContext};

#[tokio::main]
async fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("path to a copy of warden.db");
    let db = Db::open(std::path::Path::new(&path))
        .await
        .expect("open + migrate");
    for project in db.list_projects().await.expect("projects") {
        if project.base_url.is_empty() || !project.enabled {
            continue;
        }
        let Ok(Some(token)) =
            secrets::get_token(&secrets::service_key(project.forge, &project.base_url))
        else {
            println!("{}: no token, skipped", project.name);
            continue;
        };
        let provider = provider_for(&project, token);
        let t = std::time::Instant::now();
        if let Err(e) = Poller::new()
            .poll_report(&db, provider.as_ref(), &project)
            .await
        {
            println!("{}: poll failed: {e}", project.name);
            continue;
        }
        let report = warden_core::sync::sync_project_now(&db, provider.as_ref(), &project)
            .await
            .expect("sync");
        println!("\n{} ({:?}): {:?}", project.name, t.elapsed(), report);
        for mr in db.list_mrs(Some(project.id)).await.expect("mrs") {
            if mr.state != "opened" {
                continue;
            }
            let events = db.list_mr_events(mr.id).await.expect("events");
            let info = stage_of(
                &mr,
                &StageContext::from_events(&events, skip_reason(&mr).is_none()),
            );
            println!(
                "  !{:<5} {:<18} since {:<25} wait {:?} {:?} | assignees {:?} reviewers {:?} approved {:?} ({}/{}) | pipeline {:?} | merge {:?} conflicts {:?} threads {:?} | {} events",
                mr.iid,
                mr.stage.as_str(),
                mr.stage_since.as_deref().unwrap_or("-"),
                info.waiting_role,
                info.waiting_on,
                mr.assignees,
                mr.reviewers.iter().map(|r| format!("{}:{}", r.username, r.state)).collect::<Vec<_>>(),
                mr.approved_by,
                mr.approvals_left,
                mr.approvals_required,
                mr.pipeline.as_ref().map(|p| p.status),
                mr.merge_status,
                mr.has_conflicts,
                mr.unresolved_threads,
                events.len(),
            );
            println!("         blockers {:?}", info.blockers);
        }
        let closed = db
            .list_mrs(Some(project.id))
            .await
            .expect("mrs")
            .iter()
            .filter(|m| m.state != "opened")
            .count();
        println!("  merged/closed kept: {closed}");
    }
}
