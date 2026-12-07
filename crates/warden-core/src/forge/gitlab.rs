// OWNER: forge
//! reqwest GitLab v4 client. Header PRIVATE-TOKEN; project id = URL-encoded path.
//! Endpoints: /api/v4/projects/:id/merge_requests?state=opened, /merge_requests/:iid (diff_refs),
//! /merge_requests/:iid/discussions (paginate via x-next-page), POST discussions with
//! position[position_type]=text, PUT discussions/:id?resolved=true, PUT merge_requests/:iid add_labels.

use std::time::Duration;

use async_trait::async_trait;
use futures::stream::{self, StreamExt, TryStreamExt};
use reqwest::{Method, RequestBuilder, Response};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use super::{
    draft_title, file_diff_text, truncate_msg, ForgeCommit, ForgeDiscussion, ForgeJob, ForgeNote,
    ForgePipelineDetail, ForgeProvider, MrAction, MrActionKind,
};
use crate::diff::{parse_unified, FileDiff};
use crate::error::{Result, WardenError};
use crate::types::{
    DiffPosition, ForgeEvent, ForgePipeline, MergeRequest, MrEventKind, MrReviewStatus, MrReviewer,
    PipelineStatus, Project, RemoteProjectInfo, ReviewerState,
};

/// Items per page for list endpoints (GitLab max is 100).
const PER_PAGE: u32 = 100;
/// Hard stop for pagination loops (100 pages * 100 items).
const MAX_PAGES: u32 = 100;
/// Concurrent `GET merge_requests/:iid` calls when the list endpoint lacks diff_refs.
const DETAIL_CONCURRENCY: usize = 4;

pub struct GitlabProvider {
    pub base_url: String,
    pub token: String,
    client: reqwest::Client,
}

impl GitlabProvider {
    pub fn new(base_url: impl Into<String>, token: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("warden/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        GitlabProvider {
            base_url: normalize_base(&base_url.into()),
            token: token.into(),
            client,
        }
    }

    /// `https://gitlab.example.com/api/v4` + `path` (path starts with `/`).
    fn url(&self, path: &str) -> String {
        format!("{}/api/v4{}", self.base_url, path)
    }

    fn project_path(project: &Project) -> String {
        format!("/projects/{}", encode_project_id(&project.remote_id))
    }

    fn mr_path(project: &Project, iid: u64) -> String {
        format!("{}/merge_requests/{}", Self::project_path(project), iid)
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, self.url(path))
            .header("PRIVATE-TOKEN", &self.token)
            .header(reqwest::header::ACCEPT, "application/json")
    }

    async fn send(&self, rb: RequestBuilder) -> Result<Response> {
        let resp = rb.send().await.map_err(|e| {
            // reqwest errors may embed the URL; never the token (it is a header).
            WardenError::Http(format!("gitlab request failed: {e}"))
        })?;
        check_status(resp).await
    }

    async fn json<T: DeserializeOwned>(&self, rb: RequestBuilder) -> Result<T> {
        let resp = self.send(rb).await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| WardenError::Http(format!("gitlab response read failed: {e}")))?;
        serde_json::from_slice(&bytes).map_err(|e| {
            WardenError::Http(format!(
                "gitlab returned unexpected JSON: {e}; body: {}",
                truncate_msg(&String::from_utf8_lossy(&bytes))
            ))
        })
    }

    /// GET with pagination: follows `x-next-page` (falls back to `x-total-pages`).
    async fn get_paginated<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<T>> {
        let mut out = Vec::new();
        let mut page: u32 = 1;
        for _ in 0..MAX_PAGES {
            let mut q: Vec<(&str, String)> = query.to_vec();
            q.push(("per_page", PER_PAGE.to_string()));
            q.push(("page", page.to_string()));
            let resp = self.send(self.request(Method::GET, path).query(&q)).await?;
            let next = next_page(resp.headers(), page);
            let bytes = resp
                .bytes()
                .await
                .map_err(|e| WardenError::Http(format!("gitlab response read failed: {e}")))?;
            let items: Vec<T> = serde_json::from_slice(&bytes).map_err(|e| {
                WardenError::Http(format!(
                    "gitlab returned unexpected JSON: {e}; body: {}",
                    truncate_msg(&String::from_utf8_lossy(&bytes))
                ))
            })?;
            let empty = items.is_empty();
            out.extend(items);
            match next {
                Some(n) if n > page && !empty => page = n,
                _ => return Ok(out),
            }
        }
        tracing::warn!(path, "gitlab pagination stopped after {MAX_PAGES} pages");
        Ok(out)
    }

    /// Newest pipeline of the MR (`GET /merge_requests/:iid/pipelines`, newest first).
    async fn latest_pipeline(&self, project: &Project, iid: u64) -> Result<Option<GlPipelineRef>> {
        let list: Vec<GlPipelineRef> = self
            .json(
                self.request(
                    Method::GET,
                    &format!("{}/pipelines", Self::mr_path(project, iid)),
                )
                .query(&[("per_page", "1")]),
            )
            .await?;
        Ok(list.into_iter().next())
    }

    /// User ids for usernames (`GET /users?username=`); an unknown name is an error.
    async fn user_ids(&self, usernames: &[String]) -> Result<Vec<u64>> {
        let mut ids = Vec::with_capacity(usernames.len());
        for name in usernames {
            let name = name.trim().trim_start_matches('@');
            if name.is_empty() {
                continue;
            }
            let users: Vec<GlUserId> = self
                .json(
                    self.request(Method::GET, "/users")
                        .query(&[("username", name)]),
                )
                .await?;
            let user = users.into_iter().next().ok_or_else(|| {
                WardenError::Config(format!("GitLab has no user named {name}"))
            })?;
            ids.push(user.id);
        }
        Ok(ids)
    }
}

#[async_trait]
impl ForgeProvider for GitlabProvider {
    async fn whoami(&self) -> Result<String> {
        let user: GlUser = self.json(self.request(Method::GET, "/user")).await?;
        Ok(user.username)
    }

    async fn list_projects(&self, search: &str) -> Result<Vec<(String, String)>> {
        let mut q = vec![
            ("membership", "true".to_string()),
            ("simple", "true".to_string()),
            ("order_by", "last_activity_at".to_string()),
        ];
        let search = search.trim();
        if !search.is_empty() {
            q.push(("search", search.to_string()));
            // Lets "group/repo" queries match the full path, not just the name.
            q.push(("search_namespaces", "true".to_string()));
        }
        let projects: Vec<GlProject> = self.get_paginated("/projects", &q).await?;
        Ok(projects
            .into_iter()
            .map(|p| {
                let name = p
                    .name_with_namespace
                    .or(p.name)
                    .unwrap_or_else(|| p.path_with_namespace.clone());
                (p.path_with_namespace, name)
            })
            .collect())
    }

    async fn list_project_details(&self, search: &str) -> Result<Vec<RemoteProjectInfo>> {
        let mut q = vec![
            ("membership", "true".to_string()),
            ("simple", "true".to_string()),
            ("archived", "false".to_string()),
            ("order_by", "last_activity_at".to_string()),
        ];
        let search = search.trim();
        if !search.is_empty() {
            q.push(("search", search.to_string()));
            q.push(("search_namespaces", "true".to_string()));
        }
        let projects: Vec<GlProject> = self.get_paginated("/projects", &q).await?;
        Ok(projects
            .into_iter()
            .map(|p| RemoteProjectInfo {
                name: p.name.clone().unwrap_or_else(|| {
                    p.path_with_namespace
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_string()
                }),
                remote_id: p.path_with_namespace,
                default_branch: p.default_branch,
                last_activity_at: p.last_activity_at,
                web_url: p.web_url,
                clone_url: p.http_url_to_repo,
            })
            .collect())
    }

    async fn protected_branches(&self, remote_id: &str) -> Result<Vec<String>> {
        let path = format!(
            "/projects/{}/protected_branches",
            encode_project_id(remote_id)
        );
        let raw: Vec<GlBranchName> = self.get_paginated(&path, &[]).await?;
        Ok(raw
            .into_iter()
            .map(|b| b.name)
            .filter(|n| !n.is_empty())
            .collect())
    }

    async fn open_mr_targets(&self, remote_id: &str) -> Result<Vec<String>> {
        let path = format!("/projects/{}/merge_requests", encode_project_id(remote_id));
        let raw: Vec<GlTargetBranch> = self
            .get_paginated(&path, &[("state", "opened".to_string())])
            .await?;
        Ok(crate::forge::distinct_sorted(
            raw.into_iter().map(|m| m.target_branch),
        ))
    }

    fn git_auth_header(&self) -> Option<String> {
        Some(crate::discovery::basic_auth_header("oauth2", &self.token))
    }

    async fn list_open_mrs(&self, project: &Project) -> Result<Vec<MergeRequest>> {
        let path = format!("{}/merge_requests", Self::project_path(project));
        let raw: Vec<GlMergeRequest> = self
            .get_paginated(&path, &[("state", "opened".to_string())])
            .await?;

        // The list endpoint has no diff_refs; fetch the detail view for those (bounded concurrency).
        let mut mrs: Vec<MergeRequest> = stream::iter(raw.into_iter().map(|r| async move {
            if r.diff_refs.as_ref().is_some_and(DiffRefs::complete) {
                Ok(r.into_model(project.id))
            } else {
                self.get_mr(project, r.iid).await
            }
        }))
        .buffer_unordered(DETAIL_CONCURRENCY)
        .try_collect()
        .await?;
        mrs.sort_by_key(|m| m.iid);
        Ok(mrs)
    }

    async fn get_mr(&self, project: &Project, iid: u64) -> Result<MergeRequest> {
        let raw: GlMergeRequest = self
            .json(self.request(Method::GET, &Self::mr_path(project, iid)))
            .await?;
        Ok(raw.into_model(project.id))
    }

    async fn list_closed_mrs(
        &self,
        project: &Project,
        updated_after: &str,
    ) -> Result<Vec<MergeRequest>> {
        let path = format!("{}/merge_requests", Self::project_path(project));
        let mut out = Vec::new();
        for state in ["merged", "closed"] {
            let raw: Vec<GlMergeRequest> = self
                .get_paginated(
                    &path,
                    &[
                        ("state", state.to_string()),
                        ("updated_after", updated_after.to_string()),
                        ("order_by", "updated_at".to_string()),
                    ],
                )
                .await?;
            out.extend(raw.into_iter().map(|r| r.into_model(project.id)));
        }
        out.sort_by_key(|m| m.iid);
        Ok(out)
    }

    /// Approvals + reviewer states + discussions (for unresolved threads and the activity log).
    /// The reviewers endpoint is missing on older GitLab; its failure only loses reviewer states.
    async fn enrich_mr(&self, project: &Project, mr: &mut MergeRequest) -> Result<Vec<ForgeEvent>> {
        let base = Self::mr_path(project, mr.iid);
        let approvals: GlApprovals = self
            .json(self.request(Method::GET, &format!("{base}/approvals")))
            .await?;
        let reviewers: Vec<GlReviewer> = match self
            .json(self.request(Method::GET, &format!("{base}/reviewers")))
            .await
        {
            Ok(r) => r,
            Err(e) => {
                tracing::debug!(iid = mr.iid, error = %e, "gitlab reviewers endpoint unavailable");
                Vec::new()
            }
        };
        let discussions: Vec<GlDiscussion> = self
            .get_paginated(&format!("{base}/discussions"), &[])
            .await?;

        mr.approved_by = approvals
            .approved_by
            .iter()
            .map(|a| a.user.username.clone())
            .filter(|u| !u.is_empty())
            .collect();
        mr.approvals_required = approvals.approvals_required.unwrap_or(0);
        mr.approvals_left = approvals.approvals_left.unwrap_or(0);
        apply_reviewer_states(mr, &reviewers);
        mr.unresolved_threads = Some(
            discussions
                .iter()
                .filter(|d| d.notes.iter().any(|n| n.resolvable && !n.resolved))
                .count() as u32,
        );
        Ok(gitlab_events(mr, &discussions))
    }

    async fn list_discussions(&self, project: &Project, iid: u64) -> Result<Vec<ForgeDiscussion>> {
        let path = format!("{}/discussions", Self::mr_path(project, iid));
        let raw: Vec<GlDiscussion> = self.get_paginated(&path, &[]).await?;
        Ok(raw
            .into_iter()
            .filter_map(GlDiscussion::into_model)
            .collect())
    }

    async fn post_line_note(
        &self,
        project: &Project,
        iid: u64,
        body: &str,
        pos: &DiffPosition,
    ) -> Result<String> {
        let path = format!("{}/discussions", Self::mr_path(project, iid));
        let form = line_note_form(body, pos);
        let created: GlDiscussionCreated = self
            .json(self.request(Method::POST, &path).form(&form))
            .await?;
        Ok(created.id)
    }

    async fn post_note(&self, project: &Project, iid: u64, body: &str) -> Result<String> {
        let path = format!("{}/notes", Self::mr_path(project, iid));
        let created: GlNoteCreated = self
            .json(self.request(Method::POST, &path).form(&[("body", body)]))
            .await?;
        Ok(created.id.to_string())
    }

    /// `POST /merge_requests/:iid/discussions` with only a body: a resolvable thread (a plain
    /// `/notes` note has a numeric id that `PUT /discussions/:id` cannot resolve).
    async fn post_file_note(
        &self,
        project: &Project,
        iid: u64,
        body: &str,
    ) -> Result<(String, bool)> {
        let path = format!("{}/discussions", Self::mr_path(project, iid));
        let created: GlDiscussionCreated = self
            .json(self.request(Method::POST, &path).form(&[("body", body)]))
            .await?;
        Ok((created.id, true))
    }

    async fn resolve_discussion(
        &self,
        project: &Project,
        iid: u64,
        discussion_id: &str,
    ) -> Result<()> {
        let path = format!(
            "{}/discussions/{}",
            Self::mr_path(project, iid),
            encode_component(discussion_id)
        );
        self.send(
            self.request(Method::PUT, &path)
                .query(&[("resolved", "true")]),
        )
        .await?;
        Ok(())
    }

    async fn add_label(&self, project: &Project, iid: u64, label: &str) -> Result<()> {
        self.send(
            self.request(Method::PUT, &Self::mr_path(project, iid))
                .form(&[("add_labels", label)]),
        )
        .await?;
        Ok(())
    }

    async fn remove_label(&self, project: &Project, iid: u64, label: &str) -> Result<()> {
        self.send(
            self.request(Method::PUT, &Self::mr_path(project, iid))
                .form(&[("remove_labels", label)]),
        )
        .await?;
        Ok(())
    }

    /// GitLab: approve, or withdraw Warden's approval. "Request changes" has no REST call, so the
    /// poster adds the `warden::changes-requested` label alongside.
    async fn set_review_status(
        &self,
        project: &Project,
        iid: u64,
        status: MrReviewStatus,
        _body: &str,
    ) -> Result<()> {
        let me = self.whoami().await?;
        let approvals: GlApprovals = self
            .json(self.request(
                Method::GET,
                &format!("{}/approvals", Self::mr_path(project, iid)),
            ))
            .await?;
        let approved_by_me = approvals
            .approved_by
            .iter()
            .any(|a| a.user.username.eq_ignore_ascii_case(&me));
        match (status, approved_by_me) {
            (MrReviewStatus::Approved, false) => {
                self.send(self.request(
                    Method::POST,
                    &format!("{}/approve", Self::mr_path(project, iid)),
                ))
                .await?;
            }
            (MrReviewStatus::ChangesRequested, true) => {
                self.send(self.request(
                    Method::POST,
                    &format!("{}/unapprove", Self::mr_path(project, iid)),
                ))
                .await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn list_commits(&self, project: &Project, iid: u64) -> Result<Vec<ForgeCommit>> {
        let path = format!("{}/commits", Self::mr_path(project, iid));
        let raw: Vec<GlCommit> = self.get_paginated(&path, &[]).await?;
        Ok(raw.into_iter().map(GlCommit::into_model).collect())
    }

    /// `GET /merge_requests/:iid/diffs` (GitLab 15.7+), falling back to the older `/changes`.
    async fn list_changes(&self, project: &Project, mr: &MergeRequest) -> Result<Vec<FileDiff>> {
        let base = Self::mr_path(project, mr.iid);
        let files: Vec<GlDiffFile> = match self.get_paginated(&format!("{base}/diffs"), &[]).await {
            Ok(f) => f,
            Err(WardenError::Forge { status: 404, .. }) => {
                let c: GlChanges = self
                    .json(self.request(Method::GET, &format!("{base}/changes")))
                    .await?;
                c.changes
            }
            Err(e) => return Err(e),
        };
        let text: String = files
            .iter()
            .map(|f| {
                file_diff_text(
                    &f.old_path,
                    &f.new_path,
                    f.new_file,
                    f.deleted_file,
                    f.renamed_file,
                    &f.diff,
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
        let Some(p) = self.latest_pipeline(project, mr.iid).await? else {
            return Ok(None);
        };
        let jobs: Vec<GlJob> = self
            .get_paginated(
                &format!("{}/pipelines/{}/jobs", Self::project_path(project), p.id),
                &[],
            )
            .await?;
        let mut jobs: Vec<ForgeJob> = jobs.into_iter().map(GlJob::into_model).collect();
        jobs.sort_by(|a, b| a.id.len().cmp(&b.id.len()).then(a.id.cmp(&b.id)));
        Ok(Some(ForgePipelineDetail {
            id: p.id.to_string(),
            status: PipelineStatus::from_forge(&p.status),
            sha: p.sha,
            web_url: p.web_url,
            jobs,
        }))
    }

    async fn job_log(&self, project: &Project, job_id: &str) -> Result<String> {
        let path = format!(
            "{}/jobs/{}/trace",
            Self::project_path(project),
            encode_component(job_id)
        );
        let resp = self
            .send(
                self.client
                    .get(self.url(&path))
                    .header("PRIVATE-TOKEN", &self.token),
            )
            .await?;
        resp.text()
            .await
            .map_err(|e| WardenError::Http(format!("gitlab log read failed: {e}")))
    }

    fn supported_actions(&self) -> Vec<MrActionKind> {
        use MrActionKind::*;
        vec![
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
            AutoMerge,
        ]
    }

    async fn apply_action(
        &self,
        project: &Project,
        mr: &MergeRequest,
        action: &MrAction,
    ) -> Result<()> {
        action.validate()?;
        let base = Self::mr_path(project, mr.iid);
        let put = |body: serde_json::Value| self.request(Method::PUT, &base).json(&body);
        match action {
            MrAction::Comment { body } => {
                self.post_note(project, mr.iid, body).await?;
            }
            MrAction::Reply {
                discussion_id,
                body,
            } => {
                let path = format!("{base}/discussions/{}/notes", encode_component(discussion_id));
                self.send(
                    self.request(Method::POST, &path)
                        .json(&serde_json::json!({ "body": body })),
                )
                .await?;
            }
            MrAction::Resolve {
                discussion_id,
                resolved,
            } => {
                let path = format!("{base}/discussions/{}", encode_component(discussion_id));
                self.send(
                    self.request(Method::PUT, &path)
                        .json(&serde_json::json!({ "resolved": resolved })),
                )
                .await?;
            }
            MrAction::Approve => {
                self.send(
                    self.request(Method::POST, &format!("{base}/approve"))
                        .json(&serde_json::json!({ "sha": mr.head_sha })),
                )
                .await?;
            }
            MrAction::Unapprove => {
                self.send(self.request(Method::POST, &format!("{base}/unapprove")))
                    .await?;
            }
            // GitLab's REST API has no "request changes": post the comment and withdraw an
            // approval the token owner gave.
            MrAction::RequestChanges { body } => {
                let text = if body.trim().is_empty() {
                    "**Changes requested.**".to_string()
                } else {
                    format!("**Changes requested.**\n\n{body}")
                };
                self.post_note(project, mr.iid, &text).await?;
                let me = self.whoami().await?;
                if mr.approved_by.iter().any(|u| u.eq_ignore_ascii_case(&me)) {
                    self.send(self.request(Method::POST, &format!("{base}/unapprove")))
                        .await?;
                }
            }
            MrAction::SetAssignees { usernames } => {
                let ids = self.user_ids(usernames).await?;
                self.send(put(serde_json::json!({ "assignee_ids": ids })))
                    .await?;
            }
            MrAction::SetReviewers { usernames } => {
                let ids = self.user_ids(usernames).await?;
                self.send(put(serde_json::json!({ "reviewer_ids": ids })))
                    .await?;
            }
            MrAction::SetLabels { labels } => {
                self.send(put(serde_json::json!({ "labels": labels.join(",") })))
                    .await?;
            }
            MrAction::SetDraft { draft } => {
                self.send(put(serde_json::json!({ "title": draft_title(&mr.title, *draft) })))
                    .await?;
            }
            MrAction::Close => {
                self.send(put(serde_json::json!({ "state_event": "close" })))
                    .await?;
            }
            MrAction::Reopen => {
                self.send(put(serde_json::json!({ "state_event": "reopen" })))
                    .await?;
            }
            MrAction::Rebase => {
                self.send(self.request(Method::PUT, &format!("{base}/rebase")))
                    .await?;
            }
            MrAction::RetryPipeline => {
                let p = self.latest_pipeline(project, mr.iid).await?.ok_or_else(|| {
                    WardenError::Config("this merge request has no pipeline to retry".into())
                })?;
                self.send(self.request(
                    Method::POST,
                    &format!("{}/pipelines/{}/retry", Self::project_path(project), p.id),
                ))
                .await?;
            }
            MrAction::RetryJob { job_id } => {
                self.send(self.request(
                    Method::POST,
                    &format!(
                        "{}/jobs/{}/retry",
                        Self::project_path(project),
                        encode_component(job_id)
                    ),
                ))
                .await?;
            }
            MrAction::Merge {
                squash,
                delete_branch,
                when_pipeline_succeeds,
            } => {
                let mut body = serde_json::json!({
                    "squash": squash,
                    "should_remove_source_branch": delete_branch,
                    "sha": mr.head_sha,
                });
                if *when_pipeline_succeeds {
                    body["merge_when_pipeline_succeeds"] = serde_json::Value::Bool(true);
                    body["auto_merge"] = serde_json::Value::Bool(true);
                }
                self.send(
                    self.request(Method::PUT, &format!("{base}/merge"))
                        .json(&body),
                )
                .await?;
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Trims trailing slashes and a trailing `/api/v4` so both `https://gitlab.com` and
/// `https://gitlab.com/api/v4/` work.
fn normalize_base(base: &str) -> String {
    let mut b = base.trim().trim_end_matches('/').to_string();
    if let Some(stripped) = b.strip_suffix("/api/v4") {
        b = stripped.trim_end_matches('/').to_string();
    }
    b
}

/// Numeric ids pass through; paths are percent-encoded (`entries/entries_crm` -> `entries%2Fentries_crm`).
pub fn encode_project_id(remote_id: &str) -> String {
    let id = remote_id.trim().trim_matches('/');
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        id.to_string()
    } else {
        encode_component(id)
    }
}

/// RFC 3986 path-segment encoding: everything except unreserved characters is percent-encoded.
pub(crate) fn encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Next page number from GitLab pagination headers. `x-next-page` is empty on the last page;
/// when it is absent (some proxies strip it, keyset pagination) fall back to `x-total-pages`.
fn next_page(headers: &reqwest::header::HeaderMap, current: u32) -> Option<u32> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
    };
    match header("x-next-page") {
        Some(v) if v.is_empty() => None,
        Some(v) => v.parse().ok(),
        None => {
            let total: u32 = header("x-total-pages")?.parse().ok()?;
            (current < total).then_some(current + 1)
        }
    }
}

/// Maps a non-2xx response to `WardenError::Forge { status, msg }`.
async fn check_status(resp: Response) -> Result<Response> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let code = status.as_u16();
    let body = resp.text().await.unwrap_or_default();
    let detail = error_message(&body);
    let msg = match code {
        401 => format!("unauthorized (check the GitLab token): {detail}"),
        403 => format!("forbidden (token lacks the api scope or project access): {detail}"),
        404 => format!("not found: {detail}"),
        _ => detail,
    };
    Err(WardenError::Forge {
        status: code,
        msg: truncate_msg(&msg),
    })
}

/// GitLab error bodies: `{"message": "..."}`, `{"message": {"field": ["..."]}}`, `{"error": "..."}`.
fn error_message(body: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => {
            let pick = v
                .get("message")
                .or_else(|| v.get("error_description"))
                .or_else(|| v.get("error"));
            match pick {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => v.to_string(),
            }
        }
        Err(_) if body.trim().is_empty() => "empty response body".to_string(),
        Err(_) => body.to_string(),
    }
}

/// Form fields for `POST .../discussions` with a text position.
fn line_note_form(body: &str, pos: &DiffPosition) -> Vec<(&'static str, String)> {
    let mut form = vec![
        ("body", body.to_string()),
        ("position[position_type]", "text".to_string()),
        ("position[base_sha]", pos.base_sha.clone()),
        ("position[start_sha]", pos.start_sha.clone()),
        ("position[head_sha]", pos.head_sha.clone()),
        ("position[old_path]", pos.old_path.clone()),
        ("position[new_path]", pos.new_path.clone()),
    ];
    if let Some(n) = pos.new_line {
        form.push(("position[new_line]", n.to_string()));
    }
    if let Some(o) = pos.old_line {
        form.push(("position[old_line]", o.to_string()));
    }
    form
}

// ---------------------------------------------------------------------------------------------
// Wire types (lenient: GitLab versions differ; everything optional has a default)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct GlUser {
    username: String,
}

#[derive(Debug, Deserialize)]
struct GlProject {
    path_with_namespace: String,
    #[serde(default)]
    name_with_namespace: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    last_activity_at: Option<String>,
    #[serde(default)]
    web_url: Option<String>,
    #[serde(default)]
    http_url_to_repo: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct GlApprovals {
    #[serde(default)]
    approved_by: Vec<GlApprover>,
    /// Premium/Ultimate only.
    #[serde(default)]
    approvals_required: Option<u32>,
    #[serde(default)]
    approvals_left: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
struct GlReviewer {
    #[serde(default)]
    user: GlAuthor,
    /// `unreviewed`, `review_started`, `reviewed`, `requested_changes`, `approved`, `unapproved`.
    #[serde(default)]
    state: String,
}

#[derive(Debug, Default, Deserialize)]
struct GlApprover {
    #[serde(default)]
    user: GlAuthor,
}

#[derive(Debug, Default, Deserialize)]
struct GlTargetBranch {
    #[serde(default)]
    target_branch: String,
}

#[derive(Debug, Default, Deserialize)]
struct GlBranchName {
    #[serde(default)]
    name: String,
}

#[derive(Debug, Default, Deserialize)]
struct GlAuthor {
    #[serde(default)]
    username: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct DiffRefs {
    #[serde(default)]
    base_sha: Option<String>,
    #[serde(default)]
    start_sha: Option<String>,
    #[serde(default)]
    head_sha: Option<String>,
}

impl DiffRefs {
    fn complete(&self) -> bool {
        [&self.base_sha, &self.start_sha, &self.head_sha]
            .iter()
            .all(|s| s.as_deref().is_some_and(|v| !v.is_empty()))
    }
}

#[derive(Debug, Deserialize)]
struct GlMergeRequest {
    iid: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<GlAuthor>,
    #[serde(default)]
    source_branch: String,
    #[serde(default)]
    target_branch: String,
    #[serde(default)]
    web_url: String,
    #[serde(default)]
    draft: Option<bool>,
    #[serde(default)]
    work_in_progress: Option<bool>,
    /// Strings, or objects with `name` when `with_labels_details=true`.
    #[serde(default)]
    labels: Vec<serde_json::Value>,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    diff_refs: Option<DiffRefs>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    updated_at: Option<String>,
    /// Not in stock GitLab responses, but honoured when present (some proxies/versions add them).
    #[serde(default)]
    additions: Option<u32>,
    #[serde(default)]
    deletions: Option<u32>,
    #[serde(default)]
    assignees: Vec<GlAuthor>,
    #[serde(default)]
    reviewers: Vec<GlAuthor>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    #[serde(default)]
    merged_by: Option<GlAuthor>,
    /// Newer name for `merged_by`.
    #[serde(default)]
    merge_user: Option<GlAuthor>,
    /// GitLab 15.6+: `mergeable`, `ci_must_pass`, `conflict`, ...
    #[serde(default)]
    detailed_merge_status: Option<String>,
    /// Older coarse status (`can_be_merged`, `cannot_be_merged`, ...), used when the detailed one is absent.
    #[serde(default)]
    merge_status: Option<String>,
    #[serde(default)]
    has_conflicts: Option<bool>,
    #[serde(default)]
    user_notes_count: Option<u32>,
    /// Detail endpoint only.
    #[serde(default)]
    head_pipeline: Option<GlPipeline>,
}

#[derive(Debug, Default, Deserialize)]
struct GlPipeline {
    #[serde(default)]
    status: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    web_url: String,
}

impl GlMergeRequest {
    fn into_model(self, project_id: i64) -> MergeRequest {
        let refs = self.diff_refs.unwrap_or_default();
        let head_sha = refs
            .head_sha
            .filter(|s| !s.is_empty())
            .or(self.sha)
            .unwrap_or_default();
        let labels = self
            .labels
            .into_iter()
            .filter_map(|l| match l {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Object(o) => {
                    o.get("name").and_then(|n| n.as_str()).map(str::to_string)
                }
                _ => None,
            })
            .collect();
        MergeRequest {
            id: 0,
            project_id,
            iid: self.iid,
            title: self.title,
            description: self.description.unwrap_or_default(),
            author: self.author.map(|a| a.username).unwrap_or_default(),
            source_branch: self.source_branch,
            target_branch: self.target_branch,
            web_url: self.web_url,
            draft: self.draft.unwrap_or(false) || self.work_in_progress.unwrap_or(false),
            labels,
            head_sha,
            base_sha: refs.base_sha.unwrap_or_default(),
            start_sha: refs.start_sha.unwrap_or_default(),
            last_reviewed_sha: None,
            additions: self.additions.unwrap_or(0),
            deletions: self.deletions.unwrap_or(0),
            state: self.state,
            updated_at: self.updated_at.unwrap_or_default(),
            assignees: names(self.assignees),
            reviewers: names(self.reviewers)
                .into_iter()
                .map(|username| MrReviewer {
                    username,
                    state: ReviewerState::Pending,
                })
                .collect(),
            created_at: self.created_at.unwrap_or_default(),
            merged_at: self.merged_at,
            closed_at: self.closed_at,
            merged_by: self
                .merge_user
                .or(self.merged_by)
                .map(|u| u.username)
                .filter(|u| !u.is_empty()),
            merge_status: self
                .detailed_merge_status
                .or(self.merge_status)
                .unwrap_or_default(),
            has_conflicts: self.has_conflicts,
            notes_count: self.user_notes_count.unwrap_or(0),
            pipeline: self.head_pipeline.map(|p| ForgePipeline {
                status: PipelineStatus::from_forge(&p.status),
                sha: p.sha,
                web_url: p.web_url,
            }),
            ..Default::default()
        }
    }
}

/// Merges `/reviewers` states and approvers into `mr.reviewers` (approvers who weren't asked to
/// review still count as reviewers who approved).
fn apply_reviewer_states(mr: &mut MergeRequest, reviewers: &[GlReviewer]) {
    for r in reviewers {
        let name = r.user.username.clone();
        if name.is_empty() {
            continue;
        }
        let state = match r.state.as_str() {
            "approved" => ReviewerState::Approved,
            "requested_changes" => ReviewerState::ChangesRequested,
            "reviewed" => ReviewerState::Commented,
            _ => ReviewerState::Pending,
        };
        match mr.reviewers.iter_mut().find(|x| x.username == name) {
            Some(x) => x.state = state,
            None => mr.reviewers.push(MrReviewer {
                username: name,
                state,
            }),
        }
    }
    for a in mr.approved_by.clone() {
        match mr.reviewers.iter_mut().find(|x| x.username == a) {
            Some(x) => x.state = ReviewerState::Approved,
            None => mr.reviewers.push(MrReviewer {
                username: a,
                state: ReviewerState::Approved,
            }),
        }
    }
}

/// Activity from discussions: system notes become typed events, people's notes `Commented`.
/// Open / merge / close come from the MR's own dates (their system notes vary across versions).
fn gitlab_events(mr: &MergeRequest, discussions: &[GlDiscussion]) -> Vec<ForgeEvent> {
    let mut out = lifecycle_events(mr);
    for d in discussions {
        for n in &d.notes {
            let actor = n
                .author
                .as_ref()
                .map(|a| a.username.clone())
                .unwrap_or_default();
            let (kind, detail) = if n.system {
                match system_note_kind(&n.body) {
                    Some(k) => k,
                    None => continue,
                }
            } else {
                (MrEventKind::Commented, excerpt(&n.body))
            };
            if n.created_at.is_empty() {
                continue;
            }
            out.push(ForgeEvent {
                key: format!("note:{}", n.id),
                kind,
                actor,
                at: n.created_at.clone(),
                detail,
            });
        }
    }
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

/// Opened / merged / closed events from the MR's dates (shared by both forges).
pub(crate) fn lifecycle_events(mr: &MergeRequest) -> Vec<ForgeEvent> {
    let mut out = Vec::new();
    if !mr.created_at.is_empty() {
        out.push(ForgeEvent {
            key: "opened".into(),
            kind: MrEventKind::Opened,
            actor: mr.author.clone(),
            at: mr.created_at.clone(),
            detail: String::new(),
        });
    }
    if let Some(at) = mr.merged_at.clone().filter(|s| !s.is_empty()) {
        out.push(ForgeEvent {
            key: "merged".into(),
            kind: MrEventKind::Merged,
            actor: mr.merged_by.clone().unwrap_or_default(),
            at,
            detail: String::new(),
        });
    } else if mr.state == "closed" {
        if let Some(at) = mr.closed_at.clone().filter(|s| !s.is_empty()) {
            out.push(ForgeEvent {
                key: format!("closed:{at}"),
                kind: MrEventKind::Closed,
                actor: String::new(),
                at,
                detail: String::new(),
            });
        }
    }
    out
}

/// Maps a GitLab system note to an event kind (+ detail). Unknown notes are dropped.
fn system_note_kind(body: &str) -> Option<(MrEventKind, String)> {
    let b = body.trim();
    let l = b.to_ascii_lowercase();
    let first = l.lines().next().unwrap_or("");
    let rest = |prefix: &str| {
        b[prefix.len().min(b.len())..]
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    };
    if l.starts_with("unapproved this merge request") {
        Some((MrEventKind::Unapproved, String::new()))
    } else if l.starts_with("approved this merge request") {
        Some((MrEventKind::Approved, String::new()))
    } else if first.contains("requested changes") {
        Some((MrEventKind::ChangesRequested, String::new()))
    } else if first.starts_with("added ") && first.contains("commit") {
        Some((
            MrEventKind::Pushed,
            b.lines().next().unwrap_or("").trim().to_string(),
        ))
    } else if l.starts_with("requested review from") {
        Some((MrEventKind::ReviewRequested, rest("requested review from")))
    } else if l.starts_with("assigned to") {
        Some((MrEventKind::Assigned, rest("assigned to")))
    } else if l.starts_with("marked this merge request as **draft**")
        || l.starts_with("marked as a **work in progress**")
    {
        Some((MrEventKind::MarkedDraft, String::new()))
    } else if l.starts_with("marked this merge request as **ready**")
        || l.starts_with("unmarked as a **work in progress**")
    {
        Some((MrEventKind::MarkedReady, String::new()))
    } else if l.starts_with("reopened") {
        Some((MrEventKind::Reopened, String::new()))
    } else {
        None
    }
}

/// First line of a comment, at most 140 chars (for timeline tooltips).
pub(crate) fn excerpt(body: &str) -> String {
    let line = body.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 140 {
        line.to_string()
    } else {
        let mut s: String = line.chars().take(139).collect();
        s.push('…');
        s
    }
}

fn names(users: Vec<GlAuthor>) -> Vec<String> {
    users
        .into_iter()
        .map(|u| u.username)
        .filter(|u| !u.is_empty())
        .collect()
}

#[derive(Debug, Deserialize)]
struct GlDiscussion {
    id: String,
    #[serde(default)]
    notes: Vec<GlNote>,
}

impl GlDiscussion {
    /// Drops system notes ("added 2 commits", ...); discussions with nothing left are skipped.
    fn into_model(self) -> Option<ForgeDiscussion> {
        let notes: Vec<GlNote> = self.notes.into_iter().filter(|n| !n.system).collect();
        if notes.is_empty() {
            return None;
        }
        let resolvable: Vec<&GlNote> = notes.iter().filter(|n| n.resolvable).collect();
        let resolved = !resolvable.is_empty() && resolvable.iter().all(|n| n.resolved);
        Some(ForgeDiscussion {
            id: self.id,
            resolved,
            resolvable: !resolvable.is_empty(),
            notes: notes
                .into_iter()
                .map(|n| {
                    let (path, line) = match n.position {
                        Some(p) => {
                            let path = p.new_path.or(p.old_path);
                            let line = p.new_line.or(p.old_line);
                            (path, line)
                        }
                        None => (None, None),
                    };
                    ForgeNote {
                        id: n.id.to_string(),
                        author: n.author.map(|a| a.username).unwrap_or_default(),
                        body: n.body,
                        path,
                        line,
                        created_at: n.created_at,
                    }
                })
                .collect(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct GlNote {
    id: u64,
    #[serde(default)]
    body: String,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    author: Option<GlAuthor>,
    #[serde(default)]
    system: bool,
    #[serde(default)]
    resolvable: bool,
    #[serde(default)]
    resolved: bool,
    #[serde(default)]
    position: Option<GlPosition>,
}

#[derive(Debug, Deserialize)]
struct GlPosition {
    #[serde(default)]
    new_path: Option<String>,
    #[serde(default)]
    old_path: Option<String>,
    #[serde(default)]
    new_line: Option<u32>,
    #[serde(default)]
    old_line: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct GlDiscussionCreated {
    id: String,
}

#[derive(Debug, Deserialize)]
struct GlNoteCreated {
    id: u64,
}

#[derive(Debug, Deserialize)]
struct GlUserId {
    id: u64,
}

#[derive(Debug, Deserialize)]
struct GlPipelineRef {
    id: u64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    sha: String,
    #[serde(default)]
    web_url: String,
}

#[derive(Debug, Deserialize)]
struct GlCommit {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    author_name: String,
    #[serde(default)]
    authored_date: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
}

impl GlCommit {
    fn into_model(self) -> ForgeCommit {
        ForgeCommit {
            sha: self.id,
            title: self.title,
            author: self.author_name,
            at: self.authored_date.or(self.created_at).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct GlDiffFile {
    #[serde(default)]
    old_path: String,
    #[serde(default)]
    new_path: String,
    #[serde(default)]
    diff: String,
    #[serde(default)]
    new_file: bool,
    #[serde(default)]
    renamed_file: bool,
    #[serde(default)]
    deleted_file: bool,
}

#[derive(Debug, Default, Deserialize)]
struct GlChanges {
    #[serde(default)]
    changes: Vec<GlDiffFile>,
}

#[derive(Debug, Deserialize)]
struct GlJob {
    id: u64,
    #[serde(default)]
    name: String,
    #[serde(default)]
    stage: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    web_url: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    allow_failure: bool,
}

impl GlJob {
    fn into_model(self) -> ForgeJob {
        ForgeJob {
            id: self.id.to_string(),
            name: self.name,
            stage: self.stage,
            status: PipelineStatus::from_forge(&self.status),
            web_url: self.web_url,
            duration_secs: self.duration.map(|d| d.max(0.0).round() as u32),
            allow_failure: self.allow_failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderMap, HeaderValue};

    #[test]
    fn encodes_project_ids() {
        assert_eq!(
            encode_project_id("entries/entries_crm"),
            "entries%2Fentries_crm"
        );
        assert_eq!(encode_project_id("42"), "42");
        assert_eq!(encode_project_id("/a/b c/"), "a%2Fb%20c");
        assert_eq!(encode_project_id("grp.sub/my-repo"), "grp.sub%2Fmy-repo");
    }

    #[test]
    fn normalizes_base_urls() {
        assert_eq!(normalize_base("https://gitlab.com/"), "https://gitlab.com");
        assert_eq!(normalize_base("https://gl.x/api/v4/"), "https://gl.x");
        assert_eq!(normalize_base(" https://gl.x/sub "), "https://gl.x/sub");
    }

    #[test]
    fn next_page_headers() {
        let mut h = HeaderMap::new();
        assert_eq!(next_page(&h, 1), None);
        h.insert("x-total-pages", HeaderValue::from_static("3"));
        assert_eq!(next_page(&h, 1), Some(2));
        assert_eq!(next_page(&h, 3), None);
        h.insert("x-next-page", HeaderValue::from_static(""));
        assert_eq!(next_page(&h, 1), None);
        h.insert("x-next-page", HeaderValue::from_static("5"));
        assert_eq!(next_page(&h, 4), Some(5));
    }

    #[test]
    fn error_messages() {
        assert_eq!(
            error_message(r#"{"message":"401 Unauthorized"}"#),
            "401 Unauthorized"
        );
        assert_eq!(
            error_message(r#"{"message":{"line_code":["can't be blank"]}}"#),
            r#"{"line_code":["can't be blank"]}"#
        );
        assert_eq!(
            error_message(r#"{"error":"invalid_token"}"#),
            "invalid_token"
        );
        assert_eq!(error_message(""), "empty response body");
        assert_eq!(
            error_message("<html>bad gateway</html>"),
            "<html>bad gateway</html>"
        );
    }

    #[test]
    fn mr_mapping_uses_diff_refs_and_wip() {
        let raw: GlMergeRequest = serde_json::from_value(serde_json::json!({
            "iid": 7, "title": "t", "description": null, "author": {"username": "dev"},
            "source_branch": "feat", "target_branch": "main", "web_url": "u",
            "work_in_progress": true, "labels": ["a", {"name": "b"}], "sha": "listsha",
            "diff_refs": {"base_sha": "b", "start_sha": "s", "head_sha": "h"},
            "state": "opened", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let mr = raw.into_model(9);
        assert_eq!(mr.project_id, 9);
        assert!(mr.draft);
        assert_eq!(mr.labels, vec!["a", "b"]);
        assert_eq!(
            (
                mr.base_sha.as_str(),
                mr.start_sha.as_str(),
                mr.head_sha.as_str()
            ),
            ("b", "s", "h")
        );
        assert_eq!(mr.description, "");
    }

    #[test]
    fn mr_mapping_falls_back_to_sha_without_diff_refs() {
        let raw: GlMergeRequest = serde_json::from_value(serde_json::json!({
            "iid": 1, "sha": "abc", "draft": false, "state": "opened"
        }))
        .unwrap();
        let mr = raw.into_model(1);
        assert_eq!(mr.head_sha, "abc");
        assert_eq!(mr.base_sha, "");
        assert!(!mr.draft);
    }

    #[test]
    fn line_note_form_includes_only_present_lines() {
        let pos = DiffPosition {
            base_sha: "b".into(),
            start_sha: "s".into(),
            head_sha: "h".into(),
            old_path: "a.py".into(),
            new_path: "a.py".into(),
            old_line: None,
            new_line: Some(12),
        };
        let f = line_note_form("hi", &pos);
        assert!(f.contains(&("position[position_type]", "text".into())));
        assert!(f.contains(&("position[new_line]", "12".into())));
        assert!(!f.iter().any(|(k, _)| *k == "position[old_line]"));
    }
}
