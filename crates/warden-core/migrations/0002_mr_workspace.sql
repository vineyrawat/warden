-- MR workspace: people, dates, merge readiness, and an activity log for the timeline.
ALTER TABLE merge_requests ADD COLUMN assignees          TEXT    NOT NULL DEFAULT '[]';  -- JSON array of usernames
ALTER TABLE merge_requests ADD COLUMN reviewers          TEXT    NOT NULL DEFAULT '[]';  -- JSON array of usernames (forge list)
ALTER TABLE merge_requests ADD COLUMN reviewer_states    TEXT    NOT NULL DEFAULT '{}';  -- JSON {username: state} (sync)
ALTER TABLE merge_requests ADD COLUMN created_at         TEXT    NOT NULL DEFAULT '';
ALTER TABLE merge_requests ADD COLUMN merged_at          TEXT;
ALTER TABLE merge_requests ADD COLUMN closed_at          TEXT;
ALTER TABLE merge_requests ADD COLUMN merged_by          TEXT;
ALTER TABLE merge_requests ADD COLUMN approved_by        TEXT    NOT NULL DEFAULT '[]';  -- JSON array
ALTER TABLE merge_requests ADD COLUMN approvals_required INTEGER NOT NULL DEFAULT 0;
ALTER TABLE merge_requests ADD COLUMN approvals_left     INTEGER NOT NULL DEFAULT 0;
ALTER TABLE merge_requests ADD COLUMN merge_status       TEXT    NOT NULL DEFAULT '';
ALTER TABLE merge_requests ADD COLUMN has_conflicts      INTEGER;                        -- NULL = unknown
ALTER TABLE merge_requests ADD COLUMN unresolved_threads INTEGER;                        -- NULL = unknown
ALTER TABLE merge_requests ADD COLUMN pipeline           TEXT;                           -- JSON ForgePipeline
ALTER TABLE merge_requests ADD COLUMN notes_count        INTEGER NOT NULL DEFAULT 0;
ALTER TABLE merge_requests ADD COLUMN stage              TEXT    NOT NULL DEFAULT 'needs_review';
ALTER TABLE merge_requests ADD COLUMN stage_since        TEXT;
ALTER TABLE merge_requests ADD COLUMN details_synced_at  TEXT;

CREATE TABLE IF NOT EXISTS mr_events (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    mr_id    INTEGER NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    kind     TEXT    NOT NULL,
    actor    TEXT    NOT NULL DEFAULT '',
    at       TEXT    NOT NULL,
    detail   TEXT    NOT NULL DEFAULT '',
    source   TEXT    NOT NULL DEFAULT 'forge',   -- forge | warden
    key      TEXT    NOT NULL,                   -- stable per MR, dedupes re-syncs
    UNIQUE (mr_id, source, key)
);
CREATE INDEX IF NOT EXISTS idx_mr_events_mr_at ON mr_events (mr_id, at);
CREATE INDEX IF NOT EXISTS idx_mr_state_updated ON merge_requests (project_id, state, updated_at);
