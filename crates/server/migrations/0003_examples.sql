-- Videos the user corrected, whole: what the AI made, what became of it, and what the recordings
-- are like. Lessons for a model of the user's own, so they outlive the project and the recordings.
CREATE TABLE style_examples (
    -- The same as the lesson about this video.
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    data TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX style_examples_user ON style_examples(user_id, created_at);
