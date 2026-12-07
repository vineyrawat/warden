// OWNER: forge
//! MR workspace data: forge enrichment (GitLab + GitHub, wiremock only), closed-MR lists, and
//! `sync::sync_project` over an in-memory DB with a scripted provider.

use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use pretty_assertions::assert_eq;
use serde_json::json;
use warden_core::db::Db;
use warden_core::forge::{ForgeDiscussion, ForgeProvider, GithubProvider, GitlabProvider};
use warden_core::sync::{needs_enrich, sync_project};
use warden_core::{
    DiffPosition, ForgeEvent, ForgeKind, ForgePipeline, MergeRequest, MrEventKind, MrReviewer,
    MrStage, PipelineStatus, PostingMode, Project, Result, ReviewerState,
};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn project(forge: ForgeKind, base: &str, remote: &str) -> Project {
    Project {
        id: 7,
        forge,
        base_url: base.to_string(),
        remote_id: remote.into(),
        name: "app".into(),
        local_path: "/tmp/none".into(),
        target_branches: vec!["main".into()],
        mode: PostingMode::Draft,
        poll_interval_secs: 60,
        enabled: true,
    }
}

async fn get(server: &MockServer, p: &str, body: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

// ---------------------------------------------------------------------------------------------
// GitLab
// ---------------------------------------------------------------------------------------------

const GL: &str = "/api/v4/projects/team%2Fapp";

fn gl_mr(iid: u64, state: &str) -> serde_json::Value {
    json!({
        "iid": iid, "title": format!("MR {iid}"), "author": {"username": "ravi"},
        "source_branch": "feat", "target_branch": "main", "web_url": "https://gl/x",
        "state": state, "sha": "h2", "updated_at": "2026-12-05T10:00:00.000Z",
        "created_at": "2026-12-01T08:00:00.000Z",
        "merged_at": if state == "merged" { json!("2026-12-04T09:00:00.000Z") } else { json!(null) },
        "merge_user": if state == "merged" { json!({"username": "meera"}) } else { json!(null) },
        "assignees": [{"username": "ravi"}], "reviewers": [{"username": "meera"}, {"username": "tom"}],
        "detailed_merge_status": "ci_must_pass", "has_conflicts": false, "user_notes_count": 3,
        "diff_refs": {"base_sha": "b", "start_sha": "s", "head_sha": "h2"},
        "head_pipeline": {"status": "failed", "sha": "h2", "web_url": "https://gl/p/1"}
    })
}

#[tokio::test]
async fn gitlab_list_and_detail_carry_people_dates_and_status() {
    let server = MockServer::start().await;
    get(
        &server,
        &format!("{GL}/merge_requests/4"),
        gl_mr(4, "opened"),
    )
    .await;
    let p = project(ForgeKind::Gitlab, &server.uri(), "team/app");
    let mr = GitlabProvider::new(server.uri(), "t")
        .get_mr(&p, 4)
        .await
        .unwrap();
    assert_eq!(mr.assignees, vec!["ravi"]);
    assert_eq!(
        mr.reviewers
            .iter()
            .map(|r| (r.username.as_str(), r.state))
            .collect::<Vec<_>>(),
        vec![
            ("meera", ReviewerState::Pending),
            ("tom", ReviewerState::Pending)
        ]
    );
    assert_eq!(mr.created_at, "2026-12-01T08:00:00.000Z");
    assert_eq!(mr.merge_status, "ci_must_pass");
    assert_eq!(mr.has_conflicts, Some(false));
    assert_eq!(mr.notes_count, 3);
    let pl = mr.pipeline.unwrap();
    assert_eq!((pl.status, pl.sha.as_str()), (PipelineStatus::Failed, "h2"));
}

#[tokio::test]
async fn gitlab_closed_list_asks_for_merged_and_closed_since() {
    let server = MockServer::start().await;
    let route = format!("{GL}/merge_requests");
    for (state, iid) in [("merged", 2u64), ("closed", 3)] {
        Mock::given(method("GET"))
            .and(path(route.as_str()))
            .and(query_param("state", state))
            .and(query_param("updated_after", "2026-09-01T00:00:00.000Z"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([gl_mr(iid, state)])))
            .expect(1)
            .mount(&server)
            .await;
    }
    let p = project(ForgeKind::Gitlab, &server.uri(), "team/app");
    let mrs = GitlabProvider::new(server.uri(), "t")
        .list_closed_mrs(&p, "2026-09-01T00:00:00.000Z")
        .await
        .unwrap();
    assert_eq!(
        mrs.iter()
            .map(|m| (m.iid, m.state.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, "merged"), (3, "closed")]
    );
    assert_eq!(mrs[0].merged_by.as_deref(), Some("meera"));
}

#[tokio::test]
async fn gitlab_enrich_reads_approvals_reviewers_threads_and_events() {
    let server = MockServer::start().await;
    let base = format!("{GL}/merge_requests/4");
    get(&server, &format!("{base}/approvals"), json!({
        "approved_by": [{"user": {"username": "lena"}}], "approvals_required": 2, "approvals_left": 1
    })).await;
    get(
        &server,
        &format!("{base}/reviewers"),
        json!([
            {"user": {"username": "meera"}, "state": "requested_changes"},
            {"user": {"username": "tom"}, "state": "unreviewed"}
        ]),
    )
    .await;
    get(&server, &format!("{base}/discussions"), json!([
        {"id": "d1", "individual_note": true, "notes": [
            {"id": 11, "system": true, "body": "added 2 commits\n\n<ul><li>abc</li></ul>", "author": {"username": "ravi"}, "created_at": "2026-12-02T08:00:00.000Z"}]},
        {"id": "d2", "individual_note": true, "notes": [
            {"id": 12, "system": true, "body": "requested review from @meera", "author": {"username": "ravi"}, "created_at": "2026-12-02T09:00:00.000Z"}]},
        {"id": "d3", "individual_note": false, "notes": [
            {"id": 13, "system": false, "body": "Should this cap at 10 minutes?\nmore", "author": {"username": "meera"},
             "created_at": "2026-12-03T08:00:00.000Z", "resolvable": true, "resolved": false}]},
        {"id": "d4", "individual_note": false, "notes": [
            {"id": 14, "system": false, "body": "nit", "author": {"username": "tom"},
             "created_at": "2026-12-03T09:00:00.000Z", "resolvable": true, "resolved": true}]},
        {"id": "d5", "individual_note": true, "notes": [
            {"id": 15, "system": true, "body": "approved this merge request", "author": {"username": "lena"}, "created_at": "2026-12-04T08:00:00.000Z"},
            {"id": 16, "system": true, "body": "changed the description", "author": {"username": "ravi"}, "created_at": "2026-12-04T08:30:00.000Z"}]}
    ])).await;

    let p = project(ForgeKind::Gitlab, &server.uri(), "team/app");
    let mut mr = MergeRequest {
        iid: 4,
        author: "ravi".into(),
        state: "opened".into(),
        created_at: "2026-12-01T08:00:00.000Z".into(),
        reviewers: vec![
            MrReviewer {
                username: "meera".into(),
                state: ReviewerState::Pending,
            },
            MrReviewer {
                username: "tom".into(),
                state: ReviewerState::Pending,
            },
        ],
        ..Default::default()
    };
    let events = GitlabProvider::new(server.uri(), "t")
        .enrich_mr(&p, &mut mr)
        .await
        .unwrap();

    assert_eq!(mr.approved_by, vec!["lena"]);
    assert_eq!((mr.approvals_required, mr.approvals_left), (2, 1));
    assert_eq!(mr.unresolved_threads, Some(1));
    assert_eq!(
        mr.reviewers
            .iter()
            .map(|r| (r.username.as_str(), r.state))
            .collect::<Vec<_>>(),
        vec![
            ("meera", ReviewerState::ChangesRequested),
            ("tom", ReviewerState::Pending),
            ("lena", ReviewerState::Approved),
        ]
    );
    let got: Vec<(MrEventKind, &str, &str)> = events
        .iter()
        .map(|e| (e.kind, e.actor.as_str(), e.detail.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            (MrEventKind::Opened, "ravi", ""),
            (MrEventKind::Pushed, "ravi", "added 2 commits"),
            (MrEventKind::ReviewRequested, "ravi", "@meera"),
            (
                MrEventKind::Commented,
                "meera",
                "Should this cap at 10 minutes?"
            ),
            (MrEventKind::Commented, "tom", "nit"),
            (MrEventKind::Approved, "lena", ""),
        ]
    );
    assert_eq!(events[1].key, "note:11");
}

#[tokio::test]
async fn gitlab_enrich_survives_missing_reviewers_endpoint() {
    let server = MockServer::start().await;
    let base = format!("{GL}/merge_requests/4");
    get(
        &server,
        &format!("{base}/approvals"),
        json!({"approved_by": []}),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{base}/reviewers")))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not Found"})))
        .mount(&server)
        .await;
    get(&server, &format!("{base}/discussions"), json!([])).await;
    let p = project(ForgeKind::Gitlab, &server.uri(), "team/app");
    let mut mr = MergeRequest {
        iid: 4,
        state: "opened".into(),
        ..Default::default()
    };
    let events = GitlabProvider::new(server.uri(), "t")
        .enrich_mr(&p, &mut mr)
        .await
        .unwrap();
    assert!(events.is_empty());
    assert_eq!(mr.unresolved_threads, Some(0));
    assert_eq!((mr.approvals_required, mr.approvals_left), (0, 0));
}

// ---------------------------------------------------------------------------------------------
// GitHub
// ---------------------------------------------------------------------------------------------

const GH: &str = "/api/v3/repos/team/app";

fn gh_pr(n: u64, state: &str, updated: &str) -> serde_json::Value {
    json!({
        "number": n, "state": state, "title": format!("PR {n}"), "user": {"login": "ravi"},
        "head": {"ref": "feat", "sha": "h2"}, "base": {"ref": "main", "sha": "b"},
        "html_url": format!("https://github.com/team/app/pull/{n}"),
        "updated_at": updated, "created_at": "2026-12-01T08:00:00Z",
        "merged_at": if state == "closed" { json!("2026-12-04T09:00:00Z") } else { json!(null) },
        "closed_at": if state == "closed" { json!("2026-12-04T09:00:00Z") } else { json!(null) },
        "assignees": [{"login": "ravi"}], "requested_reviewers": [{"login": "tom"}]
    })
}

#[tokio::test]
async fn github_closed_list_stops_at_older_prs() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{GH}/pulls")))
        .and(query_param("state", "closed"))
        .and(query_param("page", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            gh_pr(9, "closed", "2026-12-05T10:00:00Z"),
            gh_pr(8, "closed", "2026-08-01T10:00:00Z"),
        ])))
        .expect(1)
        .mount(&server)
        .await;
    let p = project(ForgeKind::Github, &server.uri(), "team/app");
    let mrs = GithubProvider::new(server.uri(), "t")
        .list_closed_mrs(&p, "2026-09-01T00:00:00.000Z")
        .await
        .unwrap();
    assert_eq!(mrs.len(), 1);
    assert_eq!((mrs[0].iid, mrs[0].state.as_str()), (9, "merged"));
    assert_eq!(mrs[0].assignees, vec!["ravi"]);
}

#[tokio::test]
async fn github_enrich_reads_reviews_checks_merge_state_and_timeline() {
    let server = MockServer::start().await;
    let mut single = gh_pr(5, "open", "2026-12-05T10:00:00Z");
    single["mergeable"] = json!(false);
    single["mergeable_state"] = json!("dirty");
    single["additions"] = json!(12);
    single["deletions"] = json!(3);
    get(&server, &format!("{GH}/pulls/5"), single).await;
    get(&server, &format!("{GH}/pulls/5/reviews"), json!([
        {"id": 1, "user": {"login": "meera"}, "state": "CHANGES_REQUESTED", "submitted_at": "2026-12-02T08:00:00Z"},
        {"id": 2, "user": {"login": "meera"}, "state": "COMMENTED", "submitted_at": "2026-12-02T09:00:00Z"},
        {"id": 3, "user": {"login": "lena"}, "state": "APPROVED", "submitted_at": "2026-12-03T08:00:00Z"},
        {"id": 4, "user": {"login": "tom"}, "state": "APPROVED", "submitted_at": "2026-12-03T09:00:00Z"}
    ])).await;
    get(
        &server,
        &format!("{GH}/commits/h2/check-runs"),
        json!({"total_count": 2, "check_runs": [
            {"status": "completed", "conclusion": "success"},
            {"status": "in_progress", "conclusion": null}
        ]}),
    )
    .await;
    get(
        &server,
        &format!("{GH}/commits/h2/status"),
        json!({"state": "success", "total_count": 1}),
    )
    .await;
    get(&server, &format!("{GH}/issues/5/timeline"), json!([
        {"event": "committed", "sha": "abc", "author": {"name": "Ravi"}, "committer": {"date": "2026-12-01T09:00:00Z"}, "message": "Add retries"},
        {"id": 70, "event": "review_requested", "actor": {"login": "ravi"}, "requested_reviewer": {"login": "tom"}, "created_at": "2026-12-01T10:00:00Z"},
        {"id": 71, "event": "commented", "actor": {"login": "lena"}, "body": "Looks fine", "created_at": "2026-12-02T10:00:00Z"},
        {"id": 72, "event": "labeled", "actor": {"login": "ravi"}, "created_at": "2026-12-02T11:00:00Z"},
        {"event": "reviewed", "state": "approved", "user": {"login": "lena"}, "submitted_at": "2026-12-03T08:00:00Z"}
    ])).await;

    let p = project(ForgeKind::Github, &server.uri(), "team/app");
    let mut mr = MergeRequest {
        iid: 5,
        author: "ravi".into(),
        state: "opened".into(),
        head_sha: "h2".into(),
        web_url: "https://github.com/team/app/pull/5".into(),
        created_at: "2026-12-01T08:00:00Z".into(),
        reviewers: vec![MrReviewer {
            username: "tom".into(),
            state: ReviewerState::Pending,
        }],
        ..Default::default()
    };
    let events = GithubProvider::new(server.uri(), "t")
        .enrich_mr(&p, &mut mr)
        .await
        .unwrap();

    assert_eq!(mr.merge_status, "dirty");
    assert_eq!(mr.has_conflicts, Some(true));
    assert_eq!((mr.additions, mr.deletions), (12, 3));
    assert_eq!(mr.unresolved_threads, None);
    // tom approved, then was asked again (still in requested_reviewers): pending.
    assert_eq!(
        mr.reviewers
            .iter()
            .map(|r| (r.username.as_str(), r.state))
            .collect::<Vec<_>>(),
        vec![
            ("tom", ReviewerState::Pending),
            ("meera", ReviewerState::ChangesRequested),
            ("lena", ReviewerState::Approved),
        ]
    );
    assert_eq!(mr.approved_by, vec!["lena"]);
    let pl = mr.pipeline.clone().unwrap();
    assert_eq!(pl.status, PipelineStatus::Running);
    assert_eq!(pl.web_url, "https://github.com/team/app/pull/5/checks");

    let got: Vec<(MrEventKind, &str)> = events.iter().map(|e| (e.kind, e.actor.as_str())).collect();
    assert_eq!(
        got,
        vec![
            (MrEventKind::Opened, "ravi"),
            (MrEventKind::Pushed, "Ravi"),
            (MrEventKind::ReviewRequested, "ravi"),
            (MrEventKind::ChangesRequested, "meera"),
            (MrEventKind::Reviewed, "meera"),
            (MrEventKind::Commented, "lena"),
            (MrEventKind::Approved, "lena"),
            (MrEventKind::Approved, "tom"),
        ]
    );
    assert_eq!(events[1].key, "commit:abc");
    assert_eq!(events[1].detail, "Add retries");
}

// ---------------------------------------------------------------------------------------------
// sync_project
// ---------------------------------------------------------------------------------------------

/// Scripted provider: fixed closed list, enrichment from a closure-like table.
struct Fake {
    closed: Vec<MergeRequest>,
    enrich_calls: Mutex<Vec<u64>>,
}

#[async_trait]
impl ForgeProvider for Fake {
    async fn whoami(&self) -> Result<String> {
        Ok("me".into())
    }
    async fn list_projects(&self, _: &str) -> Result<Vec<(String, String)>> {
        Ok(vec![])
    }
    async fn list_open_mrs(&self, _: &Project) -> Result<Vec<MergeRequest>> {
        Ok(vec![])
    }
    async fn get_mr(&self, _: &Project, _: u64) -> Result<MergeRequest> {
        unimplemented!()
    }
    async fn list_closed_mrs(&self, _: &Project, _: &str) -> Result<Vec<MergeRequest>> {
        Ok(self.closed.clone())
    }
    async fn enrich_mr(&self, _: &Project, mr: &mut MergeRequest) -> Result<Vec<ForgeEvent>> {
        self.enrich_calls.lock().unwrap().push(mr.iid);
        if mr.iid == 1 {
            mr.approved_by = vec!["meera".into()];
            mr.reviewers = vec![MrReviewer {
                username: "meera".into(),
                state: ReviewerState::Approved,
            }];
            mr.unresolved_threads = Some(0);
        }
        Ok(vec![
            ForgeEvent {
                key: "opened".into(),
                kind: MrEventKind::Opened,
                actor: mr.author.clone(),
                at: mr.created_at.clone(),
                detail: String::new(),
            },
            ForgeEvent {
                key: "note:1".into(),
                kind: MrEventKind::Approved,
                actor: "meera".into(),
                at: "2026-12-03T08:00:00Z".into(),
                detail: String::new(),
            },
        ])
    }
    async fn list_discussions(&self, _: &Project, _: u64) -> Result<Vec<ForgeDiscussion>> {
        Ok(vec![])
    }
    async fn post_line_note(
        &self,
        _: &Project,
        _: u64,
        _: &str,
        _: &DiffPosition,
    ) -> Result<String> {
        unimplemented!()
    }
    async fn post_note(&self, _: &Project, _: u64, _: &str) -> Result<String> {
        unimplemented!()
    }
    async fn resolve_discussion(&self, _: &Project, _: u64, _: &str) -> Result<()> {
        unimplemented!()
    }
    async fn add_label(&self, _: &Project, _: u64, _: &str) -> Result<()> {
        unimplemented!()
    }
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-07T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn open_mr(project_id: i64) -> MergeRequest {
    MergeRequest {
        project_id,
        iid: 1,
        title: "Retry webhooks".into(),
        author: "ravi".into(),
        target_branch: "main".into(),
        state: "opened".into(),
        head_sha: "h2".into(),
        last_reviewed_sha: Some("h2".into()),
        created_at: "2026-12-01T08:00:00Z".into(),
        updated_at: "2026-12-05T10:00:00Z".into(),
        merge_status: "mergeable".into(),
        has_conflicts: Some(false),
        pipeline: Some(ForgePipeline {
            status: PipelineStatus::Success,
            sha: "h2".into(),
            web_url: String::new(),
        }),
        ..Default::default()
    }
}

fn closed_mr(iid: u64, target: &str, updated: &str) -> MergeRequest {
    MergeRequest {
        iid,
        author: "asha".into(),
        target_branch: target.into(),
        state: "merged".into(),
        created_at: "2026-11-20T08:00:00Z".into(),
        merged_at: Some(updated.into()),
        updated_at: updated.into(),
        ..Default::default()
    }
}

#[tokio::test]
async fn sync_enriches_backfills_and_sets_stages() {
    let db = Db::open_memory().await.unwrap();
    let mut p = project(ForgeKind::Gitlab, "https://gl", "team/app");
    p.id = 0;
    p.id = db.upsert_project(&p).await.unwrap();
    let open_id = db.upsert_mr(&open_mr(p.id)).await.unwrap();

    let fake = Fake {
        closed: vec![
            closed_mr(2, "main", "2026-12-04T09:00:00Z"),
            closed_mr(3, "release/x", "2026-12-04T09:00:00Z"), // not watched
        ],
        enrich_calls: Mutex::new(vec![]),
    };
    let r = sync_project(&db, &fake, &p, now()).await.unwrap();
    assert_eq!(r.closed_fetched, 1);
    assert_eq!(r.enriched, 2);
    assert_eq!(r.events_added, 4);
    assert_eq!(
        r.stage_changes, 0,
        "first sighting estimates, it doesn't record a change"
    );

    let open = db.get_mr(open_id).await.unwrap();
    assert_eq!(open.stage, MrStage::Ready);
    assert_eq!(
        open.stage_since.as_deref(),
        Some("2026-12-03T08:00:00.000Z")
    );
    assert_eq!(open.approved_by, vec!["meera"]);
    assert_eq!(open.reviewers[0].state, ReviewerState::Approved);
    assert!(open.details_synced_at.is_some());

    let all = db.list_mrs(Some(p.id)).await.unwrap();
    let merged = all.iter().find(|m| m.iid == 2).unwrap();
    assert_eq!(merged.stage, MrStage::Merged);
    assert_eq!(
        merged.stage_since.as_deref(),
        Some("2026-12-04T09:00:00.000Z")
    );
    assert!(all.iter().all(|m| m.iid != 3));

    // Nothing changed a minute later: no enrichment, no stage change.
    let r = sync_project(&db, &fake, &p, now() + Duration::minutes(1))
        .await
        .unwrap();
    assert_eq!((r.enriched, r.stage_changes, r.events_added), (0, 0, 0));
    assert_eq!(fake.enrich_calls.lock().unwrap().len(), 2);

    // New head pushed: Warden hasn't reviewed it, the stage moves and is recorded.
    let mut pushed = open_mr(p.id);
    pushed.head_sha = "h3".into();
    pushed.updated_at = "2026-12-07T12:30:00Z".into();
    pushed.pipeline = None;
    db.upsert_mr(&pushed).await.unwrap();
    let later = now() + Duration::hours(1);
    let r = sync_project(&db, &fake, &p, later).await.unwrap();
    assert_eq!(r.enriched, 1);
    assert_eq!(r.stage_changes, 1);
    let open = db.get_mr(open_id).await.unwrap();
    assert_eq!(open.stage, MrStage::Approved);
    assert!(
        open.pipeline.is_none(),
        "pipeline of the old head is hidden"
    );
    let events = db.list_mr_events(open_id).await.unwrap();
    let stage = events
        .iter()
        .find(|e| e.kind == MrEventKind::Stage)
        .unwrap();
    assert_eq!(
        (stage.detail.as_str(), stage.source.as_str()),
        ("ready>approved", "warden")
    );
}

#[tokio::test]
async fn sync_prunes_old_unreviewed_history_only() {
    let db = Db::open_memory().await.unwrap();
    let mut p = project(ForgeKind::Gitlab, "https://gl", "team/app");
    p.id = 0;
    p.id = db.upsert_project(&p).await.unwrap();
    let mut old = closed_mr(4, "main", "2026-08-01T09:00:00+05:30");
    old.project_id = p.id;
    db.upsert_mr(&old).await.unwrap();
    let mut reviewed = closed_mr(5, "main", "2026-08-01T09:00:00Z");
    reviewed.project_id = p.id;
    let rid = db.upsert_mr(&reviewed).await.unwrap();
    db.create_run(rid, "b", "h", None, "opus").await.unwrap();

    let fake = Fake {
        closed: vec![],
        enrich_calls: Mutex::new(vec![]),
    };
    let r = sync_project(&db, &fake, &p, now()).await.unwrap();
    assert_eq!(r.pruned, 1);
    let left: Vec<u64> = db
        .list_mrs(Some(p.id))
        .await
        .unwrap()
        .iter()
        .map(|m| m.iid)
        .collect();
    assert_eq!(left, vec![5]);
    assert!(
        fake.enrich_calls.lock().unwrap().is_empty(),
        "old history is not enriched"
    );
}

#[test]
fn needs_enrich_rules() {
    let n = now();
    let mut m = open_mr(1);
    assert!(needs_enrich(&m, n), "never synced");
    m.details_synced_at = Some("2026-12-07T11:58:00.000Z".into());
    assert!(!needs_enrich(&m, n));
    m.updated_at = "2026-12-07T11:59:00Z".into();
    assert!(needs_enrich(&m, n), "updated since sync");
    m.updated_at = "2026-12-07T11:00:00Z".into();
    m.pipeline.as_mut().unwrap().status = PipelineStatus::Running;
    assert!(needs_enrich(&m, n), "pipeline still running");
    m.pipeline = None;
    m.details_synced_at = Some("2026-12-07T11:40:00.000Z".into());
    assert!(needs_enrich(&m, n), "stale after 15 minutes");
    m.state = "merged".into();
    assert!(!needs_enrich(&m, n), "closed MRs only on change");
}
