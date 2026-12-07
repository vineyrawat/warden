// OWNER: forge
//! octocrab-based GitHub client (read + review comment post).
//!
//! Uses octocrab's generic `get`/`post` with Warden's own lenient wire structs (octocrab's typed
//! models require dozens of fields, which makes them brittle against GHE versions and mocks).
//!
//! The octocrab client is built per call: `Octocrab::build()` spawns its buffer worker on the
//! *current* tokio runtime, so building it in `new()` would panic outside a runtime (e.g. in a sync
//! `provider_for`) and would break if the provider outlived that runtime. Retries are disabled so a
//! 5xx on a POST can never duplicate a comment.

use async_trait::async_trait;
use octocrab::service::middleware::retry::RetryConfig;
use octocrab::Octocrab;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::gitlab::{encode_component, excerpt, lifecycle_events};
use super::{
    file_diff_text, truncate_msg, ForgeCommit, ForgeDiscussion, ForgeJob, ForgeNote,
    ForgePipelineDetail, ForgeProvider, MrAction, MrActionKind,
};
use crate::diff::{parse_unified, FileDiff};
use crate::error::{Result, WardenError};
use crate::types::{
    DiffPosition, ForgeEvent, ForgePipeline, MergeRequest, MrEventKind, MrReviewStatus, MrReviewer,
    PipelineStatus, Project, RemoteProjectInfo, ReviewerState,
};

const PER_PAGE: u32 = 100;
const MAX_PAGES: u32 = 50;

pub struct GithubProvider {
    /// Web base URL as configured (e.g. `https://github.com`).
    pub base_url: String,
    pub token: String,
    /// REST API root derived from `base_url` (see [`api_base_for`]).
    api_base: String,
}

impl GithubProvider {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        let base_url = base_url.into().trim().trim_end_matches('/').to_string();
        GithubProvider {
            api_base: api_base_for(&base_url),
            base_url,
            token: token.into(),
        }
    }

    /// Uses `api_base` verbatim as the REST root (tests point this at a wiremock server).
    pub fn with_api_base(api_base: impl Into<String>, token: impl Into<String>) -> Self {
        let api_base = api_base.into().trim().trim_end_matches('/').to_string();
        GithubProvider {
            base_url: api_base.clone(),
            api_base,
            token: token.into(),
        }
    }

    pub fn api_base(&self) -> &str {
        &self.api_base
    }

    fn client(&self) -> Result<Octocrab> {
        Octocrab::builder()
            .add_retry_config(RetryConfig::None)
            .base_uri(self.api_base.as_str())
            .map_err(|e| {
                WardenError::Config(format!("invalid GitHub API URL {}: {e}", self.api_base))
            })?
            .personal_token(self.token.clone())
            .build()
            .map_err(map_err)
    }

    async fn get<T: DeserializeOwned>(
        &self,
        route: &str,
        query: Option<&[(&str, String)]>,
    ) -> Result<T> {
        let client = self.client()?;
        let v: serde_json::Value = client.get(route, query).await.map_err(map_err)?;
        decode(v)
    }

    async fn post<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        route: &str,
        body: &B,
    ) -> Result<T> {
        let client = self.client()?;
        let v: serde_json::Value = client.post(route, Some(body)).await.map_err(map_err)?;
        decode(v)
    }

    /// Page-number pagination: stops at the first short page.
    async fn get_all<T: DeserializeOwned>(
        &self,
        route: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let mut q = query.to_vec();
            q.push(("per_page", PER_PAGE.to_string()));
            q.push(("page", page.to_string()));
            let items: Vec<T> = self.get(route, Some(&q)).await?;
            let n = items.len();
            out.extend(items);
            if n < PER_PAGE as usize {
                return Ok(out);
            }
        }
        tracing::warn!(route, "github pagination stopped after {MAX_PAGES} pages");
        Ok(out)
    }

    async fn put_json<B: Serialize + ?Sized>(&self, route: &str, body: &B) -> Result<()> {
        let client = self.client()?;
        let _: serde_json::Value = client.put(route, Some(body)).await.map_err(map_err)?;
        Ok(())
    }

    async fn patch_json<B: Serialize + ?Sized>(&self, route: &str, body: &B) -> Result<()> {
        let client = self.client()?;
        let _: serde_json::Value = client.patch(route, Some(body)).await.map_err(map_err)?;
        Ok(())
    }

    /// DELETE with an optional JSON body; 404 counts as done when `missing_ok`.
    async fn delete_raw<B: Serialize + ?Sized>(
        &self,
        route: &str,
        body: Option<&B>,
        missing_ok: bool,
    ) -> Result<()> {
        let client = self.client()?;
        let resp = match client._delete(route, body).await.map_err(map_err) {
            Ok(r) => r,
            Err(WardenError::Forge { status: 404, .. }) if missing_ok => return Ok(()),
            Err(e) => return Err(e),
        };
        let status = resp.status().as_u16();
        if (200..300).contains(&status) || (missing_ok && status == 404) {
            Ok(())
        } else {
            Err(WardenError::Forge {
                status,
                msg: format!("DELETE {route} failed"),
            })
        }
    }

    fn repo_route(project: &Project) -> Result<String> {
        let (owner, repo) = split_repo(&project.remote_id)?;
        Ok(format!(
            "/repos/{}/{}",
            encode_component(owner),
            encode_component(repo)
        ))
    }
}

#[async_trait]
impl ForgeProvider for GithubProvider {
    async fn whoami(&self) -> Result<String> {
        let user: GhUser = self.get("/user", None).await?;
        Ok(user.login)
    }

    async fn list_projects(&self, search: &str) -> Result<Vec<(String, String)>> {
        let repos: Vec<GhRepo> = self
            .get_all(
                "/user/repos",
                &[
                    ("sort", "pushed".to_string()),
                    (
                        "affiliation",
                        "owner,collaborator,organization_member".to_string(),
                    ),
                ],
            )
            .await?;
        let needle = search.trim().to_ascii_lowercase();
        Ok(repos
            .into_iter()
            .filter(|r| needle.is_empty() || r.full_name.to_ascii_lowercase().contains(&needle))
            .map(|r| {
                let name = r.name.unwrap_or_else(|| r.full_name.clone());
                (r.full_name, name)
            })
            .collect())
    }

    async fn list_project_details(&self, search: &str) -> Result<Vec<RemoteProjectInfo>> {
        let repos: Vec<GhRepo> = self
            .get_all(
                "/user/repos",
                &[
                    ("sort", "pushed".to_string()),
                    (
                        "affiliation",
                        "owner,collaborator,organization_member".to_string(),
                    ),
                ],
            )
            .await?;
        let needle = search.trim().to_ascii_lowercase();
        Ok(repos
            .into_iter()
            .filter(|r| !r.archived)
            .filter(|r| needle.is_empty() || r.full_name.to_ascii_lowercase().contains(&needle))
            .map(|r| RemoteProjectInfo {
                name: r.name.clone().unwrap_or_else(|| r.full_name.clone()),
                remote_id: r.full_name,
                default_branch: r.default_branch,
                last_activity_at: r.pushed_at,
                web_url: r.html_url,
                clone_url: r.clone_url,
            })
            .collect())
    }

    async fn protected_branches(&self, remote_id: &str) -> Result<Vec<String>> {
        let (owner, repo) = split_repo(remote_id)?;
        let route = format!(
            "/repos/{}/{}/branches",
            encode_component(owner),
            encode_component(repo)
        );
        let raw: Vec<GhBranchName> = self
            .get_all(&route, &[("protected", "true".to_string())])
            .await?;
        Ok(raw
            .into_iter()
            .map(|b| b.name)
            .filter(|n| !n.is_empty())
            .collect())
    }

    async fn open_mr_targets(&self, remote_id: &str) -> Result<Vec<String>> {
        let (owner, repo) = split_repo(remote_id)?;
        let route = format!(
            "/repos/{}/{}/pulls",
            encode_component(owner),
            encode_component(repo)
        );
        let prs: Vec<GhPull> = self
            .get_all(&route, &[("state", "open".to_string())])
            .await?;
        Ok(crate::forge::distinct_sorted(
            prs.into_iter().map(|p| p.into_model(0).target_branch),
        ))
    }

    fn git_auth_header(&self) -> Option<String> {
        Some(crate::discovery::basic_auth_header(
            "x-access-token",
            &self.token,
        ))
    }

    async fn list_open_mrs(&self, project: &Project) -> Result<Vec<MergeRequest>> {
        let route = format!("{}/pulls", Self::repo_route(project)?);
        let prs: Vec<GhPull> = self
            .get_all(
                &route,
                &[
                    ("state", "open".to_string()),
                    ("sort", "updated".to_string()),
                    ("direction", "desc".to_string()),
                ],
            )
            .await?;
        let mut mrs: Vec<MergeRequest> =
            prs.into_iter().map(|p| p.into_model(project.id)).collect();
        mrs.sort_by_key(|m| m.iid);
        Ok(mrs)
    }

    async fn get_mr(&self, project: &Project, iid: u64) -> Result<MergeRequest> {
        let route = format!("{}/pulls/{iid}", Self::repo_route(project)?);
        let pr: GhPull = self.get(&route, None).await?;
        Ok(pr.into_model(project.id))
    }

    /// Closed PRs (merged or not), newest update first, until one is older than `updated_after`.
    async fn list_closed_mrs(
        &self,
        project: &Project,
        updated_after: &str,
    ) -> Result<Vec<MergeRequest>> {
        let route = format!("{}/pulls", Self::repo_route(project)?);
        let since = crate::db::normalize_ts(updated_after);
        let mut out = Vec::new();
        for page in 1..=MAX_PAGES {
            let q = [
                ("state", "closed".to_string()),
                ("sort", "updated".to_string()),
                ("direction", "desc".to_string()),
                ("per_page", PER_PAGE.to_string()),
                ("page", page.to_string()),
            ];
            let prs: Vec<GhPull> = self.get(&route, Some(&q)).await?;
            let n = prs.len();
            let mut older = false;
            for pr in prs {
                let updated = crate::db::normalize_ts(pr.updated_at.as_deref().unwrap_or(""));
                if updated < since {
                    older = true;
                    break;
                }
                out.push(pr.into_model(project.id));
            }
            if older || n < PER_PAGE as usize {
                break;
            }
        }
        out.sort_by_key(|m| m.iid);
        Ok(out)
    }

    /// Single PR (merge state, conflicts) + reviews + checks on the head + issue timeline.
    /// GitHub REST can't tell which review threads are resolved, so `unresolved_threads` stays `None`.
    async fn enrich_mr(&self, project: &Project, mr: &mut MergeRequest) -> Result<Vec<ForgeEvent>> {
        let repo = Self::repo_route(project)?;
        let iid = mr.iid;
        let pr: GhPull = self.get(&format!("{repo}/pulls/{iid}"), None).await?;
        mr.merge_status = pr.mergeable_state.clone().unwrap_or_default();
        mr.has_conflicts = match (pr.mergeable, pr.mergeable_state.as_deref()) {
            (_, Some("dirty")) => Some(true),
            (Some(m), _) => Some(!m),
            _ => None,
        };
        if mr.merged_by.is_none() {
            mr.merged_by = pr.merged_by.as_ref().map(|u| u.login.clone());
        }
        if pr.additions.unwrap_or(0) + pr.deletions.unwrap_or(0) > 0 {
            mr.additions = pr.additions.unwrap_or(0);
            mr.deletions = pr.deletions.unwrap_or(0);
        }

        let reviews: Vec<GhReview> = self
            .get_all(&format!("{repo}/pulls/{iid}/reviews"), &[])
            .await?;
        apply_reviews(mr, &reviews);

        if !mr.head_sha.is_empty() {
            let sha = encode_component(&mr.head_sha);
            let runs: GhCheckRuns = self
                .get(
                    &format!("{repo}/commits/{sha}/check-runs"),
                    Some(&[("per_page", "100".to_string())]),
                )
                .await
                .unwrap_or_default();
            let status: GhCombinedStatus = self
                .get(&format!("{repo}/commits/{sha}/status"), None)
                .await
                .unwrap_or_default();
            mr.pipeline = checks_pipeline(&runs, &status).map(|st| ForgePipeline {
                status: st,
                sha: mr.head_sha.clone(),
                web_url: format!("{}/checks", mr.web_url),
            });
        }

        let timeline: Vec<serde_json::Value> = self
            .get_all(&format!("{repo}/issues/{iid}/timeline"), &[])
            .await?;
        Ok(github_events(mr, &timeline, &reviews))
    }

    /// Review comments grouped into threads (root comment id = discussion id), followed by
    /// top-level PR conversation comments as one-note discussions with id `issuecomment-<id>`.
    /// GitHub's REST API does not expose thread resolution, so `resolved` is always false.
    async fn list_discussions(&self, project: &Project, iid: u64) -> Result<Vec<ForgeDiscussion>> {
        let repo = Self::repo_route(project)?;
        let review: Vec<GhReviewComment> = self
            .get_all(&format!("{repo}/pulls/{iid}/comments"), &[])
            .await?;
        let issue: Vec<GhIssueComment> = self
            .get_all(&format!("{repo}/issues/{iid}/comments"), &[])
            .await?;

        let mut threads: Vec<ForgeDiscussion> = Vec::new();
        let mut index: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
        let mut review = review;
        review.sort_by_key(|c| c.id);
        for c in review {
            let note = ForgeNote {
                id: c.id.to_string(),
                author: c.user.map(|u| u.login).unwrap_or_default(),
                body: c.body.clone(),
                path: c.path.clone(),
                line: c.line.or(c.original_line),
                created_at: c.created_at.clone(),
            };
            let root = c.in_reply_to_id.unwrap_or(c.id);
            match index.get(&root) {
                Some(&i) => threads[i].notes.push(note),
                None => {
                    index.insert(root, threads.len());
                    threads.push(ForgeDiscussion {
                        id: root.to_string(),
                        resolved: false,
                        resolvable: false,
                        notes: vec![note],
                    });
                }
            }
        }
        for c in issue {
            threads.push(ForgeDiscussion {
                id: format!("issuecomment-{}", c.id),
                resolved: false,
                resolvable: false,
                notes: vec![ForgeNote {
                    id: c.id.to_string(),
                    author: c.user.map(|u| u.login).unwrap_or_default(),
                    body: c.body,
                    path: None,
                    line: None,
                    created_at: c.created_at,
                }],
            });
        }
        Ok(threads)
    }

    /// `POST /repos/:o/:r/pulls/:n/comments` with `commit_id` + `path` + `line` + `side`.
    /// GitHub answers 422 when the line is not part of the diff; that is reported as
    /// `Forge { status: 400 }` so the poster's position fallback works for both forges.
    async fn post_line_note(
        &self,
        project: &Project,
        iid: u64,
        body: &str,
        pos: &DiffPosition,
    ) -> Result<String> {
        let route = format!("{}/pulls/{iid}/comments", Self::repo_route(project)?);
        let req = review_comment_request(body, pos)?;
        match self.post::<_, GhCreated>(&route, &req).await {
            Ok(c) => Ok(c.id.to_string()),
            Err(WardenError::Forge { status: 422, msg }) => Err(WardenError::Forge {
                status: 400,
                msg: format!("github 422 (position rejected): {msg}"),
            }),
            Err(e) => Err(e),
        }
    }

    async fn post_note(&self, project: &Project, iid: u64, body: &str) -> Result<String> {
        let route = format!("{}/issues/{iid}/comments", Self::repo_route(project)?);
        let c: GhCreated = self
            .post(&route, &serde_json::json!({ "body": body }))
            .await?;
        Ok(c.id.to_string())
    }

    async fn resolve_discussion(
        &self,
        project: &Project,
        iid: u64,
        discussion_id: &str,
    ) -> Result<()> {
        tracing::warn!(
            repo = %project.remote_id,
            pr = iid,
            discussion_id,
            "GitHub resolves review threads only via GraphQL; resolve_discussion is a no-op"
        );
        Ok(())
    }

    async fn add_label(&self, project: &Project, iid: u64, label: &str) -> Result<()> {
        let route = format!("{}/issues/{iid}/labels", Self::repo_route(project)?);
        let _: serde_json::Value = self
            .post(&route, &serde_json::json!({ "labels": [label] }))
            .await?;
        Ok(())
    }

    async fn remove_label(&self, project: &Project, iid: u64, label: &str) -> Result<()> {
        let route = format!(
            "{}/issues/{iid}/labels/{}",
            Self::repo_route(project)?,
            encode_component(label)
        );
        let client = self.client()?;
        let resp = match client
            ._delete(route.as_str(), None::<&()>)
            .await
            .map_err(map_err)
        {
            Ok(r) => r,
            // 404 = label was not on the PR.
            Err(WardenError::Forge { status: 404, .. }) => return Ok(()),
            Err(e) => return Err(e),
        };
        let status = resp.status().as_u16();
        // 404 = label was not on the PR.
        if (200..300).contains(&status) || status == 404 {
            Ok(())
        } else {
            Err(WardenError::Forge {
                status,
                msg: format!("removing label {label} failed"),
            })
        }
    }

    /// GitHub: a pull request review with event APPROVE or REQUEST_CHANGES.
    async fn set_review_status(
        &self,
        project: &Project,
        iid: u64,
        status: MrReviewStatus,
        body: &str,
    ) -> Result<()> {
        let route = format!("{}/pulls/{iid}/reviews", Self::repo_route(project)?);
        let event = match status {
            MrReviewStatus::Approved => "APPROVE",
            MrReviewStatus::ChangesRequested => "REQUEST_CHANGES",
        };
        let _: serde_json::Value = self
            .post(&route, &serde_json::json!({ "event": event, "body": body }))
            .await?;
        Ok(())
    }

    async fn list_commits(&self, project: &Project, iid: u64) -> Result<Vec<ForgeCommit>> {
        let route = format!("{}/pulls/{iid}/commits", Self::repo_route(project)?);
        let raw: Vec<GhCommit> = self.get_all(&route, &[]).await?;
        let mut out: Vec<ForgeCommit> = raw
            .into_iter()
            .map(|c| {
                let git_author = c.commit.author.unwrap_or_default();
                ForgeCommit {
                    title: c.commit.message.lines().next().unwrap_or("").to_string(),
                    author: c
                        .author
                        .map(|u| u.login)
                        .filter(|l| !l.is_empty())
                        .unwrap_or(git_author.name),
                    at: git_author.date,
                    sha: c.sha,
                }
            })
            .collect();
        out.reverse();
        Ok(out)
    }

    async fn list_changes(&self, project: &Project, mr: &MergeRequest) -> Result<Vec<FileDiff>> {
        let route = format!("{}/pulls/{}/files", Self::repo_route(project)?, mr.iid);
        let files: Vec<GhFile> = self.get_all(&route, &[]).await?;
        let text: String = files
            .iter()
            .map(|f| {
                let old = f.previous_filename.as_deref().unwrap_or(&f.filename);
                file_diff_text(
                    old,
                    &f.filename,
                    f.status == "added",
                    f.status == "removed",
                    f.status == "renamed",
                    f.patch.as_deref().unwrap_or(""),
                )
            })
            .collect();
        Ok(parse_unified(&text))
    }

    async fn pipeline_detail(
        &self,
        project: &Project,
        mr: &MergeRequest,
    ) -> Result<Option<ForgePipelineDetail>> {
        if mr.head_sha.is_empty() {
            return Ok(None);
        }
        let repo = Self::repo_route(project)?;
        let sha = encode_component(&mr.head_sha);
        let runs: GhCheckRuns = self
            .get(
                &format!("{repo}/commits/{sha}/check-runs"),
                Some(&[("per_page", "100".to_string())]),
            )
            .await?;
        let status: GhCombinedStatus = self
            .get(&format!("{repo}/commits/{sha}/status"), None)
            .await
            .unwrap_or_default();
        let Some(overall) = checks_pipeline(&runs, &status) else {
            return Ok(None);
        };
        Ok(Some(ForgePipelineDetail {
            id: String::new(),
            status: overall,
            sha: mr.head_sha.clone(),
            web_url: format!("{}/checks", mr.web_url),
            jobs: runs.check_runs.into_iter().map(GhCheckRun::into_job).collect(),
        }))
    }

    /// Check runs have no raw log over REST for every app; the run's output text stands in.
    async fn job_log(&self, project: &Project, job_id: &str) -> Result<String> {
        let route = format!(
            "{}/check-runs/{}",
            Self::repo_route(project)?,
            encode_component(job_id)
        );
        let d: GhCheckRunDetail = self.get(&route, None).await?;
        Ok([d.output.title, d.output.summary, d.output.text]
            .into_iter()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    fn supported_actions(&self) -> Vec<MrActionKind> {
        use MrActionKind::*;
        vec![
            Comment,
            Reply,
            Approve,
            RequestChanges,
            SetAssignees,
            SetReviewers,
            SetLabels,
            Close,
            Reopen,
            Rebase,
            Merge,
        ]
    }

    async fn apply_action(
        &self,
        project: &Project,
        mr: &MergeRequest,
        action: &MrAction,
    ) -> Result<()> {
        action.validate()?;
        let repo = Self::repo_route(project)?;
        let iid = mr.iid;
        let diff = |want: &[String], have: &[String]| -> (Vec<String>, Vec<String>) {
            let norm = |v: &[String]| -> Vec<String> {
                v.iter()
                    .map(|s| s.trim().trim_start_matches('@').to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            };
            let (want, have) = (norm(want), norm(have));
            let add = want
                .iter()
                .filter(|w| !have.iter().any(|h| h.eq_ignore_ascii_case(w)))
                .cloned()
                .collect();
            let remove = have
                .iter()
                .filter(|h| !want.iter().any(|w| w.eq_ignore_ascii_case(h)))
                .cloned()
                .collect();
            (add, remove)
        };
        match action {
            MrAction::Comment { body } => {
                self.post_note(project, iid, body).await?;
            }
            MrAction::Reply {
                discussion_id,
                body,
            } => {
                if discussion_id.starts_with("issuecomment-") {
                    self.post_note(project, iid, body).await?;
                } else {
                    let _: serde_json::Value = self
                        .post(
                            &format!(
                                "{repo}/pulls/{iid}/comments/{}/replies",
                                encode_component(discussion_id)
                            ),
                            &serde_json::json!({ "body": body }),
                        )
                        .await?;
                }
            }
            MrAction::Approve => {
                let _: serde_json::Value = self
                    .post(
                        &format!("{repo}/pulls/{iid}/reviews"),
                        &serde_json::json!({ "event": "APPROVE", "commit_id": mr.head_sha }),
                    )
                    .await?;
            }
            MrAction::RequestChanges { body } => {
                let body = if body.trim().is_empty() {
                    "Changes requested."
                } else {
                    body.as_str()
                };
                let _: serde_json::Value = self
                    .post(
                        &format!("{repo}/pulls/{iid}/reviews"),
                        &serde_json::json!({
                            "event": "REQUEST_CHANGES", "body": body, "commit_id": mr.head_sha,
                        }),
                    )
                    .await?;
            }
            MrAction::SetAssignees { usernames } => {
                let (add, remove) = diff(usernames, &mr.assignees);
                let route = format!("{repo}/issues/{iid}/assignees");
                if !add.is_empty() {
                    let _: serde_json::Value = self
                        .post(&route, &serde_json::json!({ "assignees": add }))
                        .await?;
                }
                if !remove.is_empty() {
                    self.delete_raw(
                        &route,
                        Some(&serde_json::json!({ "assignees": remove })),
                        false,
                    )
                    .await?;
                }
            }
            MrAction::SetReviewers { usernames } => {
                let pending: Vec<String> = mr
                    .reviewers
                    .iter()
                    .filter(|r| r.state == ReviewerState::Pending)
                    .map(|r| r.username.clone())
                    .collect();
                let (add, remove) = diff(usernames, &pending);
                let route = format!("{repo}/pulls/{iid}/requested_reviewers");
                if !add.is_empty() {
                    let _: serde_json::Value = self
                        .post(&route, &serde_json::json!({ "reviewers": add }))
                        .await?;
                }
                if !remove.is_empty() {
                    self.delete_raw(
                        &route,
                        Some(&serde_json::json!({ "reviewers": remove })),
                        false,
                    )
                    .await?;
                }
            }
            MrAction::SetLabels { labels } => {
                self.put_json(
                    &format!("{repo}/issues/{iid}/labels"),
                    &serde_json::json!({ "labels": labels }),
                )
                .await?;
            }
            MrAction::Close | MrAction::Reopen => {
                let state = if matches!(action, MrAction::Close) {
                    "closed"
                } else {
                    "open"
                };
                self.patch_json(
                    &format!("{repo}/pulls/{iid}"),
                    &serde_json::json!({ "state": state }),
                )
                .await?;
            }
            MrAction::Rebase => {
                self.put_json(
                    &format!("{repo}/pulls/{iid}/update-branch"),
                    &serde_json::json!({ "expected_head_sha": mr.head_sha }),
                )
                .await?;
            }
            MrAction::Merge {
                squash,
                delete_branch,
                when_pipeline_succeeds,
            } => {
                if *when_pipeline_succeeds {
                    return Err(WardenError::Config(
                        "GitHub auto-merge can't be turned on from Warden; merge once checks pass"
                            .into(),
                    ));
                }
                self.put_json(
                    &format!("{repo}/pulls/{iid}/merge"),
                    &serde_json::json!({
                        "merge_method": if *squash { "squash" } else { "merge" },
                        "sha": mr.head_sha,
                    }),
                )
                .await?;
                if *delete_branch {
                    let route = format!(
                        "{repo}/git/refs/heads/{}",
                        mr.source_branch
                            .split('/')
                            .map(encode_component)
                            .collect::<Vec<_>>()
                            .join("/")
                    );
                    if let Err(e) = self.delete_raw(&route, None::<&()>, true).await {
                        tracing::warn!(pr = iid, error = %e, "merged, but deleting the branch failed");
                    }
                }
            }
            other => return Err(super::unsupported(other.kind())),
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// REST root for a GitHub web URL: github.com -> `https://api.github.com`; a URL that already
/// points at an API (`api.` host or `/api/v3` path) is used as-is; any other host is GitHub
/// Enterprise Server -> `<base>/api/v3`.
pub fn api_base_for(base_url: &str) -> String {
    let b = base_url.trim().trim_end_matches('/');
    let lower = b.to_ascii_lowercase();
    let host = lower
        .split("://")
        .nth(1)
        .unwrap_or(&lower)
        .split('/')
        .next()
        .unwrap_or("");
    if host.is_empty() || host == "github.com" || host == "www.github.com" {
        "https://api.github.com".to_string()
    } else if host.starts_with("api.") || lower.ends_with("/api/v3") {
        b.to_string()
    } else {
        format!("{b}/api/v3")
    }
}

fn split_repo(remote_id: &str) -> Result<(&str, &str)> {
    let id = remote_id.trim().trim_matches('/');
    match id.split_once('/') {
        Some((o, r)) if !o.is_empty() && !r.is_empty() && !r.contains('/') => Ok((o, r)),
        _ => Err(WardenError::Config(format!(
            "GitHub remote_id must be \"owner/repo\", got {remote_id:?}"
        ))),
    }
}

#[derive(Debug, Serialize, PartialEq)]
struct ReviewCommentRequest {
    body: String,
    commit_id: String,
    path: String,
    line: u32,
    side: &'static str,
}

fn review_comment_request(body: &str, pos: &DiffPosition) -> Result<ReviewCommentRequest> {
    let (path, line, side) = match (pos.new_line, pos.old_line) {
        (Some(n), _) => (&pos.new_path, n, "RIGHT"),
        (None, Some(o)) => (&pos.old_path, o, "LEFT"),
        (None, None) => {
            return Err(WardenError::Forge {
                status: 400,
                msg: "position has neither new_line nor old_line".into(),
            })
        }
    };
    Ok(ReviewCommentRequest {
        body: body.to_string(),
        commit_id: pos.head_sha.clone(),
        path: path.clone(),
        line,
        side,
    })
}

fn decode<T: DeserializeOwned>(v: serde_json::Value) -> Result<T> {
    let preview = truncate_msg(&v.to_string());
    serde_json::from_value(v).map_err(|e| {
        WardenError::Http(format!(
            "github returned unexpected JSON: {e}; body: {preview}"
        ))
    })
}

/// octocrab errors -> WardenError: GitHub API errors keep their HTTP status.
fn map_err(e: octocrab::Error) -> WardenError {
    match e {
        octocrab::Error::GitHub { source, .. } => {
            let status = source.status_code.as_u16();
            let mut msg = source.message.clone();
            if let Some(errs) = &source.errors {
                if !errs.is_empty() {
                    msg = format!("{msg}: {}", serde_json::Value::Array(errs.clone()));
                }
            }
            let msg = match status {
                401 => format!("unauthorized (check the GitHub token): {msg}"),
                403 => format!("forbidden (token scope or rate limit): {msg}"),
                _ => msg,
            };
            WardenError::Forge {
                status,
                msg: truncate_msg(&msg),
            }
        }
        other => WardenError::Http(format!("github request failed: {other}")),
    }
}

// ---------------------------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GhUser {
    login: String,
}

#[derive(Debug, Deserialize)]
struct GhRepo {
    full_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    pushed_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    clone_url: Option<String>,
    #[serde(default)]
    archived: bool,
}

#[derive(Debug, Default, Deserialize)]
struct GhBranchName {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct GhRef {
    #[serde(rename = "ref", default)]
    ref_: String,
    #[serde(default)]
    sha: String,
}

#[derive(Debug, Deserialize)]
struct GhLabel {
    name: String,
}

#[derive(Debug, Deserialize)]
struct GhPull {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    user: Option<GhUser>,
    #[serde(default)]
    head: GhRef,
    #[serde(default)]
    base: GhRef,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    labels: Vec<GhLabel>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    merged: Option<bool>,
    #[serde(default)]
    updated_at: Option<String>,
    /// Only on the single-PR endpoint.
    #[serde(default)]
    additions: Option<u32>,
    #[serde(default)]
    deletions: Option<u32>,
    #[serde(default)]
    assignees: Vec<GhUser>,
    /// Reviewers still asked to review (GitHub drops them once they review).
    #[serde(default)]
    requested_reviewers: Vec<GhUser>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    /// Single-PR endpoint only.
    #[serde(default)]
    merged_by: Option<GhUser>,
    #[serde(default)]
    mergeable: Option<bool>,
    /// `clean`, `blocked`, `behind`, `dirty`, `unstable`, `has_hooks`, `draft`, `unknown`.
    #[serde(default)]
    mergeable_state: Option<String>,
}

impl GhPull {
    fn into_model(self, project_id: i64) -> MergeRequest {
        let state = match self.state.as_str() {
            "open" => "opened".to_string(),
            "closed" if self.merged_at.is_some() || self.merged == Some(true) => {
                "merged".to_string()
            }
            "closed" => "closed".to_string(),
            other => other.to_string(),
        };
        MergeRequest {
            id: 0,
            project_id,
            iid: self.number,
            title: self.title,
            description: self.body.unwrap_or_default(),
            author: self.user.map(|u| u.login).unwrap_or_default(),
            source_branch: self.head.ref_,
            target_branch: self.base.ref_,
            web_url: self.html_url,
            draft: self.draft.unwrap_or(false),
            labels: self.labels.into_iter().map(|l| l.name).collect(),
            head_sha: self.head.sha,
            // GitHub has no separate start sha; base.sha is the target tip the PR was compared to.
            start_sha: self.base.sha.clone(),
            base_sha: self.base.sha,
            last_reviewed_sha: None,
            additions: self.additions.unwrap_or(0),
            deletions: self.deletions.unwrap_or(0),
            state,
            updated_at: self.updated_at.unwrap_or_default(),
            assignees: self.assignees.into_iter().map(|u| u.login).collect(),
            reviewers: self
                .requested_reviewers
                .into_iter()
                .map(|u| MrReviewer {
                    username: u.login,
                    state: ReviewerState::Pending,
                })
                .collect(),
            created_at: self.created_at.unwrap_or_default(),
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            merged_by: self.merged_by.map(|u| u.login),
            ..Default::default()
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhReview {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    user: Option<GhUser>,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`, `PENDING`.
    #[serde(default)]
    state: String,
    #[serde(default)]
    submitted_at: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GhCheckRuns {
    #[serde(default)]
    check_runs: Vec<GhCheckRun>,
}

#[derive(Debug, Default, Deserialize)]
struct GhCheckRun {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    name: String,
    /// `queued`, `in_progress`, `completed`, ...
    #[serde(default)]
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
    #[serde(default)]
    app: Option<GhApp>,
}

#[derive(Debug, Default, Deserialize)]
struct GhApp {
    #[serde(default)]
    name: String,
}

impl GhCheckRun {
    fn job_status(&self) -> PipelineStatus {
        if self.status != "completed" {
            return if self.status == "in_progress" {
                PipelineStatus::Running
            } else {
                PipelineStatus::Pending
            };
        }
        match self.conclusion.as_deref().unwrap_or("") {
            "success" | "neutral" => PipelineStatus::Success,
            "skipped" => PipelineStatus::Skipped,
            "cancelled" => PipelineStatus::Canceled,
            "action_required" => PipelineStatus::Manual,
            "" => PipelineStatus::Unknown,
            _ => PipelineStatus::Failed,
        }
    }

    fn into_job(self) -> ForgeJob {
        let status = self.job_status();
        let duration_secs = match (self.started_at.as_deref(), self.completed_at.as_deref()) {
            (Some(a), Some(b)) => match (
                chrono::DateTime::parse_from_rfc3339(a),
                chrono::DateTime::parse_from_rfc3339(b),
            ) {
                (Ok(a), Ok(b)) => u32::try_from((b - a).num_seconds().max(0)).ok(),
                _ => None,
            },
            _ => None,
        };
        ForgeJob {
            id: self.id.to_string(),
            name: self.name,
            stage: self.app.map(|a| a.name).unwrap_or_default(),
            status,
            web_url: self.html_url.unwrap_or_default(),
            duration_secs,
            allow_failure: false,
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhCommit {
    sha: String,
    #[serde(default)]
    commit: GhCommitInner,
    #[serde(default)]
    author: Option<GhUser>,
}

#[derive(Debug, Default, Deserialize)]
struct GhCommitInner {
    #[serde(default)]
    message: String,
    #[serde(default)]
    author: Option<GhGitAuthor>,
}

#[derive(Debug, Default, Deserialize)]
struct GhGitAuthor {
    #[serde(default)]
    name: String,
    #[serde(default)]
    date: String,
}

#[derive(Debug, Deserialize)]
struct GhFile {
    #[serde(default)]
    filename: String,
    #[serde(default)]
    previous_filename: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    patch: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GhCheckRunDetail {
    #[serde(default)]
    output: GhCheckOutput,
}

#[derive(Debug, Default, Deserialize)]
struct GhCheckOutput {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GhCombinedStatus {
    /// `failure`, `pending`, `success`.
    #[serde(default)]
    state: String,
    #[serde(default)]
    total_count: u32,
}

/// Latest decisive review per person wins; people asked again (back in `requested_reviewers`) are pending.
fn apply_reviews(mr: &mut MergeRequest, reviews: &[GhReview]) {
    let requested: Vec<String> = mr.reviewers.iter().map(|r| r.username.clone()).collect();
    let mut states: Vec<(String, ReviewerState)> = Vec::new();
    for r in reviews {
        let Some(login) = r.user.as_ref().map(|u| u.login.clone()) else {
            continue;
        };
        let next = match r.state.as_str() {
            "APPROVED" => Some(ReviewerState::Approved),
            "CHANGES_REQUESTED" => Some(ReviewerState::ChangesRequested),
            "DISMISSED" => Some(ReviewerState::Commented),
            "COMMENTED" => None,
            _ => continue,
        };
        match states.iter_mut().find(|(u, _)| *u == login) {
            Some((_, s)) => {
                if let Some(n) = next {
                    *s = n;
                }
            }
            None => states.push((login, next.unwrap_or(ReviewerState::Commented))),
        }
    }
    for (login, state) in states {
        let state = if requested.contains(&login) {
            ReviewerState::Pending
        } else {
            state
        };
        match mr.reviewers.iter_mut().find(|x| x.username == login) {
            Some(x) => x.state = state,
            None => mr.reviewers.push(MrReviewer {
                username: login,
                state,
            }),
        }
    }
    mr.approved_by = mr
        .reviewers
        .iter()
        .filter(|r| r.state == ReviewerState::Approved)
        .map(|r| r.username.clone())
        .collect();
    mr.approvals_required = 0;
    mr.approvals_left = 0;
}

/// Check runs + commit statuses folded into one status; `None` when the head has neither.
fn checks_pipeline(runs: &GhCheckRuns, status: &GhCombinedStatus) -> Option<PipelineStatus> {
    let mut failed = false;
    let mut active = false;
    let mut canceled = false;
    let mut any = false;
    for r in &runs.check_runs {
        any = true;
        if r.status != "completed" {
            active = true;
            continue;
        }
        match r.conclusion.as_deref().unwrap_or("") {
            "failure" | "timed_out" | "action_required" | "startup_failure" => failed = true,
            "cancelled" => canceled = true,
            _ => {}
        }
    }
    if status.total_count > 0 {
        any = true;
        match status.state.as_str() {
            "failure" | "error" => failed = true,
            "pending" => active = true,
            _ => {}
        }
    }
    if !any {
        return None;
    }
    Some(if failed {
        PipelineStatus::Failed
    } else if active {
        PipelineStatus::Running
    } else if canceled {
        PipelineStatus::Canceled
    } else {
        PipelineStatus::Success
    })
}

fn login_at(v: &serde_json::Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| {
            v.get(*k)
                .and_then(|u| u.get("login"))
                .and_then(|l| l.as_str())
        })
        .unwrap_or("")
        .to_string()
}

fn str_at<'a>(v: &'a serde_json::Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for p in path {
        cur = cur.get(*p)?;
    }
    cur.as_str()
}

/// Timeline items as events. Reviews come from `/reviews` (stable ids, submitted_at); merge and
/// close from the PR's own dates.
fn github_events(
    mr: &MergeRequest,
    timeline: &[serde_json::Value],
    reviews: &[GhReview],
) -> Vec<ForgeEvent> {
    let mut out = lifecycle_events(mr);
    for r in reviews {
        let kind = match r.state.as_str() {
            "APPROVED" => MrEventKind::Approved,
            "CHANGES_REQUESTED" => MrEventKind::ChangesRequested,
            "COMMENTED" => MrEventKind::Reviewed,
            _ => continue,
        };
        let Some(at) = r.submitted_at.clone() else {
            continue;
        };
        out.push(ForgeEvent {
            key: format!("review:{}", r.id),
            kind,
            actor: r.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
            at,
            detail: String::new(),
        });
    }
    for (i, v) in timeline.iter().enumerate() {
        let event = str_at(v, &["event"]).unwrap_or("");
        let id = v
            .get("id")
            .and_then(|x| x.as_u64())
            .map(|x| x.to_string())
            .unwrap_or_else(|| i.to_string());
        let at = str_at(v, &["created_at"]).unwrap_or("").to_string();
        let actor = login_at(v, &["actor", "user"]);
        let (kind, key, at, actor, detail) = match event {
            "committed" => {
                let sha = str_at(v, &["sha"]).unwrap_or("");
                let at = str_at(v, &["committer", "date"]).unwrap_or("").to_string();
                let who = str_at(v, &["author", "name"]).unwrap_or("").to_string();
                let msg = str_at(v, &["message"]).map(excerpt).unwrap_or_default();
                (MrEventKind::Pushed, format!("commit:{sha}"), at, who, msg)
            }
            "head_ref_force_pushed" => (
                MrEventKind::Pushed,
                format!("tl:{id}"),
                at,
                actor,
                "force-pushed".into(),
            ),
            "review_requested" => {
                let who = login_at(v, &["requested_reviewer"]);
                let who = if who.is_empty() {
                    str_at(v, &["requested_team", "name"])
                        .unwrap_or("")
                        .to_string()
                } else {
                    who
                };
                (
                    MrEventKind::ReviewRequested,
                    format!("tl:{id}"),
                    at,
                    actor,
                    who,
                )
            }
            "assigned" => (
                MrEventKind::Assigned,
                format!("tl:{id}"),
                at,
                actor,
                login_at(v, &["assignee"]),
            ),
            "ready_for_review" => (
                MrEventKind::MarkedReady,
                format!("tl:{id}"),
                at,
                actor,
                String::new(),
            ),
            "convert_to_draft" => (
                MrEventKind::MarkedDraft,
                format!("tl:{id}"),
                at,
                actor,
                String::new(),
            ),
            "reopened" => (
                MrEventKind::Reopened,
                format!("tl:{id}"),
                at,
                actor,
                String::new(),
            ),
            "commented" => {
                let body = str_at(v, &["body"]).map(excerpt).unwrap_or_default();
                (MrEventKind::Commented, format!("tl:{id}"), at, actor, body)
            }
            _ => continue,
        };
        if at.is_empty() {
            continue;
        }
        out.push(ForgeEvent {
            key,
            kind,
            actor,
            at,
            detail,
        });
    }
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

#[derive(Debug, Deserialize)]
struct GhReviewComment {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    user: Option<GhUser>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    original_line: Option<u32>,
    #[serde(default)]
    in_reply_to_id: Option<u64>,
    #[serde(default)]
    created_at: String,
}

#[derive(Debug, Deserialize)]
struct GhIssueComment {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    user: Option<GhUser>,
    #[serde(default)]
    created_at: String,
}

#[derive(Debug, Deserialize)]
struct GhCreated {
    id: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_base_mapping() {
        assert_eq!(api_base_for("https://github.com"), "https://api.github.com");
        assert_eq!(
            api_base_for("https://github.com/"),
            "https://api.github.com"
        );
        assert_eq!(
            api_base_for("https://api.github.com"),
            "https://api.github.com"
        );
        assert_eq!(
            api_base_for("https://ghe.corp.io"),
            "https://ghe.corp.io/api/v3"
        );
        assert_eq!(
            api_base_for("https://ghe.corp.io/api/v3/"),
            "https://ghe.corp.io/api/v3"
        );
        assert_eq!(
            api_base_for("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/api/v3"
        );
    }

    #[test]
    fn repo_split() {
        assert_eq!(split_repo("o/r").unwrap(), ("o", "r"));
        assert_eq!(split_repo("/o/r/").unwrap(), ("o", "r"));
        assert!(split_repo("o").is_err());
        assert!(split_repo("o/r/x").is_err());
        assert!(split_repo("/r").is_err());
    }

    #[test]
    fn review_comment_sides() {
        let mut pos = DiffPosition {
            base_sha: "b".into(),
            start_sha: "s".into(),
            head_sha: "h".into(),
            old_path: "old.py".into(),
            new_path: "new.py".into(),
            old_line: Some(3),
            new_line: Some(5),
        };
        let r = review_comment_request("x", &pos).unwrap();
        assert_eq!(
            (r.path.as_str(), r.line, r.side, r.commit_id.as_str()),
            ("new.py", 5, "RIGHT", "h")
        );
        pos.new_line = None;
        let r = review_comment_request("x", &pos).unwrap();
        assert_eq!((r.path.as_str(), r.line, r.side), ("old.py", 3, "LEFT"));
        pos.old_line = None;
        assert!(matches!(
            review_comment_request("x", &pos),
            Err(WardenError::Forge { status: 400, .. })
        ));
    }

    #[test]
    fn pull_state_mapping() {
        let pr: GhPull = serde_json::from_value(serde_json::json!({
            "number": 3, "state": "closed", "merged_at": "2026-01-01T00:00:00Z",
            "head": {"ref": "f", "sha": "h"}, "base": {"ref": "main", "sha": "b"}
        }))
        .unwrap();
        let mr = pr.into_model(2);
        assert_eq!(mr.state, "merged");
        assert_eq!(mr.start_sha, "b");
        assert_eq!(mr.base_sha, "b");
        assert_eq!(mr.head_sha, "h");
    }
}
