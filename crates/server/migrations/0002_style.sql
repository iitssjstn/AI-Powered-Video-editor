-- What the user's changes to automatic edits say about their taste.
CREATE TABLE style_lessons (
    -- One per video: the project and the first automatic version of it.
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- Not a reference: a habit remains when the project is thrown away.
    project_id TEXT NOT NULL,
    name TEXT NOT NULL,
    data TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX style_lessons_user ON style_lessons(user_id, created_at);
CREATE TABLE style_rules (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- The habit this is about; NULL for a rule in words.
    habit TEXT,
    text TEXT NOT NULL DEFAULT '',
    -- Chosen by the user instead of learned.
    value TEXT,
    enabled INTEGER NOT NULL DEFAULT 1,
    -- Videos from before this moment no longer count for the habit.
    since INTEGER NOT NULL DEFAULT 0,
    -- Said during an assignment, instead of typed as a rule.
    told INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    UNIQUE (user_id, habit)
);
-- The task that made an automatic version, and the habits it worked with.
ALTER TABLE revisions ADD COLUMN task_id TEXT;
ALTER TABLE revisions ADD COLUMN taste TEXT;
CREATE INDEX revisions_task ON revisions(task_id);
