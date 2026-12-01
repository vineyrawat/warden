//! App-wide default MR status and "Set MR status" on an already posted run (wiremock GitLab).

use std::sync::Arc;

use wiremock::matchers::{body_string_contains, method, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

use warden_core::config::{AppSettings, MrStatusConfig, MrStatusMode};
use warden_core::db::Db;
use warden_core::forge::provider_for;
use warden_core::mcp::{McpServer, RunRegistry};
use warden_core::pipeline::Pipeline;
use warden_core::{
    EventBus, FindingStatus, ForgeKind, MergeRequest, MrReviewStatus, NewFinding, PostingMode,
    Project, Severity, WardenError,
};

async fn setup(db: &Db, settings: AppSettings) -> (Pipeline, McpServer) {
    db.save_settings(&settings).await.unwrap();
    let events = EventBus::new();
    let registry = Arc::new(RunRegistry::new());
    let mcp = McpServer::start(0, registry.clone()).await.unwrap();
    let tmp = std::env::temp_dir().join("warden-mr-status-logs");
    let ci = Arc::new(Pipeline::ci_runner(db, events.clone(), tmp));
    (Pipeline::new(db.clone(), events, registry, ci, mcp.url()), mcp)
}

async fn project(db: &Db, base_url: &str) -> Project {
    let mut p = Project {
        id: 0,
        forge: ForgeKind::Gitlab,
        base_url: base_url.into(),
        remote_id: "group/app".into(),
        name: "app".into(),
        local_path: String::new(),
        target_branches: vec![],
        mode: PostingMode::Draft,
        poll_interval_secs: 120,
        enabled: true,
    };
    p.id = db.upsert_project(&p).await.unwrap();
    p
}

fn labels_mode() -> MrStatusConfig {
    MrStatusConfig {
        mode: MrStatusMode::Labels,
        ..Default::default()
    }
}

#[tokio::test]
async fn app_default_applies_unless_project_overrides_it() {
    let db = Db::open_memory().await.unwrap();
    let (p, _mcp) = setup(
        &db,
        AppSettings {
            default_mr_status: labels_mode(),
            ..Default::default()
        },
    )
    .await;
    let proj = project(&db, "https://gitlab.example.com").await;
    let (cfg, _) = p.effective_config(&proj, None, true).await.unwrap();
    assert_eq!(cfg.posting.mr_status.mode, MrStatusMode::Labels);

    db.save_project_overrides(
        proj.id,
        &serde_json::json!({"posting": {"mr_status": {"mode": "off"}}}),
    )
    .await
    .unwrap();
    let (cfg, _) = p.effective_config(&proj, None, true).await.unwrap();
    assert_eq!(cfg.posting.mr_status.mode, MrStatusMode::Off, "project override wins");
}

#[tokio::test]
async fn set_mr_status_on_posted_run() {
    let gl = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path_regex(r"/merge_requests/9$"))
        .and(body_string_contains("add_labels=warden%3A%3Achanges-requested"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount(&gl)
        .await;
    Mock::given(method("PUT"))
        .and(path_regex(r"/merge_requests/9$"))
        .and(body_string_contains("remove_labels"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .mount(&gl)
        .await;

    let db = Db::open_memory().await.unwrap();
    let (p, _mcp) = setup(&db, AppSettings::default()).await;
    let proj = project(&db, &gl.uri()).await;
    let mut mr = MergeRequest {
        project_id: proj.id,
        iid: 9,
        title: "t".into(),
        head_sha: "h".into(),
        base_sha: "b".into(),
        start_sha: "b".into(),
        state: "opened".into(),
        ..Default::default()
    };
    mr.id = db.upsert_mr(&mr).await.unwrap();
    let run = db.create_run(mr.id, "b", "h", None, "opus").await.unwrap();
    let nf = NewFinding {
        file: "a.py".into(),
        line: 3,
        side: "new".into(),
        severity: Severity::Major,
        category: "bug".into(),
        rule_id: None,
        title: "bad".into(),
        body: "b".into(),
        suggestion: None,
        evidence: None,
        confidence: 0.9,
        source: "claude".into(),
    };
    db.insert_finding(run.id, &nf, FindingStatus::Posted, None, "fp", None)
        .await
        .unwrap();
    let provider = provider_for(&proj, "tok".into());

    // Off everywhere -> a clear error, nothing sent.
    let err = p
        .apply_mr_status_now(run.id, provider.clone())
        .await
        .unwrap_err();
    assert!(matches!(err, WardenError::Config(ref m) if m.contains("off")), "{err}");

    // On by app default -> changes requested (a posted major finding).
    db.save_settings(&AppSettings {
        default_mr_status: labels_mode(),
        ..Default::default()
    })
    .await
    .unwrap();
    let st = p.apply_mr_status_now(run.id, provider.clone()).await.unwrap();
    assert_eq!(st, MrReviewStatus::ChangesRequested);

    // Paused posting -> refused.
    db.save_settings(&AppSettings {
        default_mr_status: labels_mode(),
        posting_paused: true,
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(p.apply_mr_status_now(run.id, provider).await.is_err());
}
