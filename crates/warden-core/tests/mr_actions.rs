// OWNER: forge
//! MR page reads (commits, changes, pipeline jobs, logs) and MR actions on both forges.
//! wiremock only: every write is checked for method, path and body.

use pretty_assertions::assert_eq;
use serde_json::json;
use warden_core::forge::{
    draft_title, tail_log, ForgeProvider, GithubProvider, GitlabProvider, MrAction, MrActionKind,
};
use warden_core::{
    ForgeKind, MergeRequest, MrReviewer, PipelineStatus, PostingMode, Project, ReviewerState,
};
use wiremock::matchers::{body_json, body_partial_json, method, path, query_param};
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

fn mr() -> MergeRequest {
    MergeRequest {
        id: 1,
        project_id: 7,
        iid: 4,
        title: "Retry webhooks".into(),
        author: "ravi".into(),
        source_branch: "feat/retry".into(),
        target_branch: "main".into(),
        head_sha: "h2".into(),
        state: "opened".into(),
        assignees: vec!["ravi".into()],
        reviewers: vec![
            MrReviewer {
                username: "meera".into(),
                state: ReviewerState::Pending,
            },
            MrReviewer {
                username: "tom".into(),
                state: ReviewerState::Approved,
            },
        ],
        ..Default::default()
    }
}

async fn ok(server: &MockServer, m: &str, p: &str, body: serde_json::Value) {
    Mock::given(method(m))
        .and(path(p))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1..)
        .mount(server)
        .await;
}

const GL: &str = "/api/v4/projects/team%2Fapp";

fn gitlab(server: &MockServer) -> (GitlabProvider, Project) {
    (
        GitlabProvider::new(server.uri(), "t"),
        project(ForgeKind::Gitlab, &server.uri(), "team/app"),
    )
}

#[tokio::test]
async fn gitlab_commits_changes_and_pipeline() {
    let server = MockServer::start().await;
    ok(
        &server,
        "GET",
        &format!("{GL}/merge_requests/4/commits"),
        json!([
            {"id": "c2", "title": "Cap backoff", "author_name": "Ravi", "authored_date": "2026-12-06T10:00:00Z"},
            {"id": "c1", "title": "Add retries", "author_name": "Ravi", "created_at": "2026-12-01T10:00:00Z"}
        ]),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GL}/merge_requests/4/diffs"),
        json!([
            {"old_path": "src/a.rs", "new_path": "src/a.rs", "diff": "@@ -1,2 +1,2 @@\n fn a() {\n-    old();\n+    new();\n", "new_file": false, "renamed_file": false, "deleted_file": false},
            {"old_path": "src/b.rs", "new_path": "src/b.rs", "diff": "@@ -0,0 +1 @@\n+fn b() {}\n", "new_file": true, "renamed_file": false, "deleted_file": false}
        ]),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GL}/merge_requests/4/pipelines"),
        json!([{"id": 91, "status": "failed", "sha": "h2", "web_url": "https://gl/p/91"}]),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GL}/pipelines/91/jobs"),
        json!([
            {"id": 302, "name": "test", "stage": "test", "status": "failed", "web_url": "https://gl/j/302", "duration": 61.4},
            {"id": 301, "name": "build", "stage": "build", "status": "success", "web_url": "https://gl/j/301", "duration": 20.0, "allow_failure": false}
        ]),
    )
    .await;
    Mock::given(method("GET"))
        .and(path(format!("{GL}/jobs/302/trace")))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "section_start:1:step\n\u{1b}[32mrunning\u{1b}[0m\nassert failed\n",
        ))
        .mount(&server)
        .await;

    let (gl, p) = gitlab(&server);
    let commits = gl.list_commits(&p, 4).await.unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0].sha, "c2");
    assert_eq!(commits[1].at, "2026-12-01T10:00:00Z");

    let files = gl.list_changes(&p, &mr()).await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].stats(), (1, 1));
    assert!(files[1].new_path.ends_with("b.rs"));

    let pipe = gl.pipeline_detail(&p, &mr()).await.unwrap().unwrap();
    assert_eq!(pipe.id, "91");
    assert_eq!(pipe.status, PipelineStatus::Failed);
    assert_eq!(pipe.jobs[0].name, "build");
    assert_eq!(pipe.jobs[1].duration_secs, Some(61));

    let log = gl.job_log(&p, "302").await.unwrap();
    assert_eq!(tail_log(&log, 10), "running\nassert failed");
}

#[tokio::test]
async fn gitlab_changes_fall_back_to_changes_endpoint() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("{GL}/merge_requests/4/diffs")))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})))
        .mount(&server)
        .await;
    ok(
        &server,
        "GET",
        &format!("{GL}/merge_requests/4/changes"),
        json!({"changes": [{"old_path": "x", "new_path": "y", "diff": "", "renamed_file": true}]}),
    )
    .await;
    let (gl, p) = gitlab(&server);
    let files = gl.list_changes(&p, &mr()).await.unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].is_rename());
}

#[tokio::test]
async fn gitlab_actions_hit_the_right_endpoints() {
    let server = MockServer::start().await;
    let mrp = format!("{GL}/merge_requests/4");
    ok(&server, "POST", &format!("{mrp}/notes"), json!({"id": 1})).await;
    Mock::given(method("POST"))
        .and(path(format!("{mrp}/discussions/d1/notes")))
        .and(body_json(json!({"body": "done"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 2})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("{mrp}/discussions/d1")))
        .and(body_json(json!({"resolved": false})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{mrp}/approve")))
        .and(body_json(json!({"sha": "h2"})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/users"))
        .and(query_param("username", "meera"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": 12}])))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(&mrp))
        .and(body_json(json!({"reviewer_ids": [12]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(&mrp))
        .and(body_json(json!({"labels": "backend,webhooks"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(&mrp))
        .and(body_json(json!({"title": "Draft: Retry webhooks"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(&mrp))
        .and(body_json(json!({"state_event": "close"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    ok(&server, "PUT", &format!("{mrp}/rebase"), json!({"rebase_in_progress": true})).await;
    ok(
        &server,
        "GET",
        &format!("{mrp}/pipelines"),
        json!([{"id": 91, "status": "failed", "sha": "h2", "web_url": ""}]),
    )
    .await;
    ok(&server, "POST", &format!("{GL}/pipelines/91/retry"), json!({"id": 91})).await;
    ok(&server, "POST", &format!("{GL}/jobs/302/retry"), json!({"id": 303})).await;
    Mock::given(method("PUT"))
        .and(path(format!("{mrp}/merge")))
        .and(body_partial_json(json!({
            "squash": true, "should_remove_source_branch": true, "sha": "h2",
            "merge_when_pipeline_succeeds": true
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "opened"})))
        .expect(1)
        .mount(&server)
        .await;

    let (gl, p) = gitlab(&server);
    let m = mr();
    let actions = [
        MrAction::Comment {
            body: "hello".into(),
        },
        MrAction::Reply {
            discussion_id: "d1".into(),
            body: "done".into(),
        },
        MrAction::Resolve {
            discussion_id: "d1".into(),
            resolved: false,
        },
        MrAction::Approve,
        MrAction::SetReviewers {
            usernames: vec!["@meera".into()],
        },
        MrAction::SetLabels {
            labels: vec!["backend".into(), "webhooks".into()],
        },
        MrAction::SetDraft { draft: true },
        MrAction::Close,
        MrAction::Rebase,
        MrAction::RetryPipeline,
        MrAction::RetryJob {
            job_id: "302".into(),
        },
        MrAction::Merge {
            squash: true,
            delete_branch: true,
            when_pipeline_succeeds: true,
        },
    ];
    for a in &actions {
        assert!(gl.supported_actions().contains(&a.kind()), "{a:?}");
        gl.apply_action(&p, &m, a).await.unwrap_or_else(|e| panic!("{a:?}: {e}"));
    }
}

#[tokio::test]
async fn gitlab_unknown_user_and_empty_comment_are_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    let (gl, p) = gitlab(&server);
    let e = gl
        .apply_action(
            &p,
            &mr(),
            &MrAction::SetAssignees {
                usernames: vec!["ghost".into()],
            },
        )
        .await
        .unwrap_err();
    assert!(e.to_string().contains("ghost"), "{e}");
    let e = gl
        .apply_action(&p, &mr(), &MrAction::Comment { body: "  ".into() })
        .await
        .unwrap_err();
    assert!(e.to_string().contains("empty"), "{e}");
}

// ---------------------------------------------------------------------------------------------
// GitHub
// ---------------------------------------------------------------------------------------------

const GH: &str = "/repos/team/app";

fn github(server: &MockServer) -> (GithubProvider, Project) {
    (
        GithubProvider::with_api_base(server.uri(), "t"),
        project(ForgeKind::Github, &server.uri(), "team/app"),
    )
}

#[tokio::test]
async fn github_commits_files_and_checks() {
    let server = MockServer::start().await;
    ok(
        &server,
        "GET",
        &format!("{GH}/pulls/4/commits"),
        json!([
            {"sha": "c1", "commit": {"message": "Add retries\n\nbody", "author": {"name": "Ravi", "date": "2026-12-01T10:00:00Z"}}, "author": {"login": "ravi"}},
            {"sha": "c2", "commit": {"message": "Cap backoff", "author": {"name": "Ravi K", "date": "2026-12-06T10:00:00Z"}}, "author": null}
        ]),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GH}/pulls/4/files"),
        json!([
            {"filename": "src/a.rs", "status": "modified", "patch": "@@ -1 +1 @@\n-a\n+b"},
            {"filename": "src/new.rs", "previous_filename": "src/old.rs", "status": "renamed"}
        ]),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GH}/commits/h2/check-runs"),
        json!({"check_runs": [
            {"id": 55, "name": "test", "status": "completed", "conclusion": "failure", "html_url": "https://gh/c/55",
             "started_at": "2026-12-06T10:00:00Z", "completed_at": "2026-12-06T10:02:00Z", "app": {"name": "GitHub Actions"}},
            {"id": 56, "name": "lint", "status": "in_progress"}
        ]}),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GH}/commits/h2/status"),
        json!({"state": "success", "total_count": 0}),
    )
    .await;
    ok(
        &server,
        "GET",
        &format!("{GH}/check-runs/55"),
        json!({"output": {"title": "1 failure", "summary": "worker test failed", "text": null}}),
    )
    .await;

    let (gh, p) = github(&server);
    let commits = gh.list_commits(&p, 4).await.unwrap();
    assert_eq!(commits[0].sha, "c2");
    assert_eq!(commits[0].author, "Ravi K");
    assert_eq!(commits[1].title, "Add retries");
    assert_eq!(commits[1].author, "ravi");

    let files = gh.list_changes(&p, &mr()).await.unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].stats(), (1, 1));
    assert!(files[1].is_rename());

    let pipe = gh.pipeline_detail(&p, &mr()).await.unwrap().unwrap();
    assert_eq!(pipe.status, PipelineStatus::Failed);
    assert_eq!(pipe.jobs.len(), 2);
    assert_eq!(pipe.jobs[0].duration_secs, Some(120));
    assert_eq!(pipe.jobs[0].stage, "GitHub Actions");
    assert_eq!(pipe.jobs[1].status, PipelineStatus::Running);

    assert_eq!(
        gh.job_log(&p, "55").await.unwrap(),
        "1 failure\n\nworker test failed"
    );
}

#[tokio::test]
async fn github_actions_hit_the_right_endpoints() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("{GH}/pulls/4/reviews")))
        .and(body_partial_json(json!({"event": "APPROVE", "commit_id": "h2"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{GH}/pulls/4/comments/77/replies")))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 2})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{GH}/issues/4/assignees")))
        .and(body_json(json!({"assignees": ["asha"]})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{GH}/issues/4/assignees")))
        .and(body_json(json!({"assignees": ["ravi"]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("{GH}/pulls/4/requested_reviewers")))
        .and(body_json(json!({"reviewers": ["tom"]})))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{GH}/pulls/4/requested_reviewers")))
        .and(body_json(json!({"reviewers": ["meera"]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("{GH}/issues/4/labels")))
        .and(body_json(json!({"labels": ["bug"]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path(format!("{GH}/pulls/4")))
        .and(body_json(json!({"state": "closed"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!("{GH}/pulls/4/merge")))
        .and(body_json(json!({"merge_method": "squash", "sha": "h2"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"merged": true})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!("{GH}/git/refs/heads/feat/retry")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let (gh, p) = github(&server);
    let m = mr();
    for a in [
        MrAction::Approve,
        MrAction::Reply {
            discussion_id: "77".into(),
            body: "thanks".into(),
        },
        MrAction::SetAssignees {
            usernames: vec!["asha".into()],
        },
        // meera's pending request is withdrawn; tom (already approved) is asked again.
        MrAction::SetReviewers {
            usernames: vec!["tom".into()],
        },
        MrAction::SetLabels {
            labels: vec!["bug".into()],
        },
        MrAction::Close,
        MrAction::Merge {
            squash: true,
            delete_branch: true,
            when_pipeline_succeeds: false,
        },
    ] {
        gh.apply_action(&p, &m, &a)
            .await
            .unwrap_or_else(|e| panic!("{a:?}: {e}"));
    }
}

#[tokio::test]
async fn github_unsupported_actions_are_refused_without_calls() {
    let server = MockServer::start().await;
    let (gh, p) = github(&server);
    let supported = gh.supported_actions();
    for kind in [
        MrActionKind::Resolve,
        MrActionKind::Unapprove,
        MrActionKind::SetDraft,
        MrActionKind::RetryPipeline,
        MrActionKind::AutoMerge,
    ] {
        assert!(!supported.contains(&kind), "{kind:?}");
    }
    let e = gh
        .apply_action(
            &p,
            &mr(),
            &MrAction::Merge {
                squash: false,
                delete_branch: false,
                when_pipeline_succeeds: true,
            },
        )
        .await
        .unwrap_err();
    assert!(e.to_string().contains("auto-merge"), "{e}");
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[test]
fn draft_titles() {
    assert_eq!(draft_title("Fix it", true), "Draft: Fix it");
    assert_eq!(draft_title("Draft: Fix it", true), "Draft: Fix it");
    assert_eq!(draft_title("[WIP] Draft: Fix it", false), "Fix it");
    assert_eq!(draft_title("(Draft) Fix", false), "Fix");
}
