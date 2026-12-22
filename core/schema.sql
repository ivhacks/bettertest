-- The boss's db. Every db gets this schema when the boss opens it (db.rs's prepare), so an older one
-- gets the tables it predates. A change to a table here is a breaking one: delete the old db (see
-- AGENTS.md).
--
-- Rows come back in insertion order (rowid): runs oldest first, stages and tasks in the order they
-- run. Times are milliseconds since 1970 by the boss's clock. UUIDs are TEXT.

CREATE TABLE IF NOT EXISTS pl_runs (
    id               TEXT PRIMARY KEY,
    pipeline         TEXT NOT NULL,
    state            TEXT NOT NULL CHECK (state IN ('running', 'pass', 'fail')),
    -- The commit a run tests, for pipelines that live in a git repo. NULL for pipedef files.
    commit_sha       TEXT,
    branch           TEXT
);
CREATE INDEX IF NOT EXISTS pl_runs_by_pipeline ON pl_runs(pipeline);

CREATE TABLE IF NOT EXISTS stage_runs (
    id               TEXT PRIMARY KEY,
    pl_run_id        TEXT NOT NULL REFERENCES pl_runs(id) ON DELETE CASCADE,
    name             TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS stage_runs_by_pl_run ON stage_runs(pl_run_id);

CREATE TABLE IF NOT EXISTS task_runs (
    id               TEXT PRIMARY KEY,
    stage_run_id     TEXT NOT NULL REFERENCES stage_runs(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    state            TEXT NOT NULL CHECK (state IN ('pending', 'running', 'pass', 'fail', 'skipped')),
    -- The worker it ran on, and when it started and ended. NULL until it does.
    worker           TEXT,
    started_at       INTEGER,
    ended_at         INTEGER,
    -- A restart carries over the tasks it does not run again: the copy keeps the state, worker and
    -- times, and points at the task run that really ran, whose log and artifacts it shows.
    carried_from     TEXT,
    -- How many tests it ran and how many failed, if it said with tests().
    tests            INTEGER,
    tests_failed     INTEGER,
    -- The tests it failed, a name a line, if it named them with tests().
    failures         TEXT,
    -- Out of a normal run, as the pipedef that started this run had it.
    disabled         INTEGER NOT NULL DEFAULT 0,
    -- When retention deleted its log and its artifacts, so its page can say why they are gone.
    -- log_deleted_at is set on every task retention has dealt with, log or not.
    log_deleted_at   INTEGER,
    artifacts_deleted_at INTEGER
);
CREATE INDEX IF NOT EXISTS task_runs_by_stage_run ON task_runs(stage_run_id);
-- Only the tasks whose logs retention has yet to look at, so each sweep reads just those.
CREATE INDEX IF NOT EXISTS task_runs_keeping_logs ON task_runs(ended_at) WHERE log_deleted_at IS NULL;

-- One row per line, so appending is one insert no matter how long the log already is. Once the task
-- ends, its lines move into logs.
CREATE TABLE IF NOT EXISTS log_lines (
    task_run_id      TEXT NOT NULL REFERENCES task_runs(id) ON DELETE CASCADE,
    stream           TEXT NOT NULL CHECK (stream IN ('stdout', 'stderr', 'bettertest')),
    line             TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS log_lines_by_task_run ON log_lines(task_run_id);

-- The log of a task that ended, packed: its lines as JSON, deflated. Lines it logs after that (its
-- sandbox stopping, say) go to log_lines, after these.
CREATE TABLE IF NOT EXISTS logs (
    task_run_id      TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    packed           BLOB NOT NULL
);

-- Files tasks published with artifact(), each at /var/tmp/bettertest/task-artifacts/<task>/<name>.
CREATE TABLE IF NOT EXISTS task_artifacts (
    task_run_id      TEXT NOT NULL REFERENCES task_runs(id) ON DELETE CASCADE,
    name             TEXT NOT NULL,
    size             INTEGER NOT NULL,
    PRIMARY KEY (task_run_id, name)
);

-- The trace a task's page opens, of the test playwright() chose, by its path in the report the task
-- kept (`data/<sha>.zip`), or '' for a test with none: the page shows the report then. It goes
-- with the artifacts.
CREATE TABLE IF NOT EXISTS playwright_traces (
    task_run_id      TEXT PRIMARY KEY REFERENCES task_runs(id) ON DELETE CASCADE,
    trace            TEXT NOT NULL
);

-- The workers the boss keeps a connection to: ones pipedefs named, and ones added on the workers
-- page.
CREATE TABLE IF NOT EXISTS workers (
    url              TEXT PRIMARY KEY,
    key              TEXT                -- what the boss shows it: its worker-key; NULL until given
);

-- When each worker was last known to be alive. The boss writes it whenever the worker's /events
-- stream says anything (its keep-alives come every 15 seconds). Once one is gone, this says when it
-- went.
CREATE TABLE IF NOT EXISTS heartbeats (
    who              TEXT PRIMARY KEY,   -- a worker's url
    at               INTEGER NOT NULL
);

-- The settings page's: retention, and so on.
CREATE TABLE IF NOT EXISTS settings (
    name             TEXT PRIMARY KEY,
    value            TEXT NOT NULL
);

-- Users, what they may do, and how they prove who they are. Row 0 is "logged out": the role of
-- anyone who has not logged in, admin to start with, until someone locks the boss down by
-- lowering it.
CREATE TABLE IF NOT EXISTS users (
    id               INTEGER PRIMARY KEY,
    name             TEXT NOT NULL UNIQUE,
    role             TEXT NOT NULL CHECK (role IN ('none', 'read', 'write', 'admin'))
);
INSERT OR IGNORE INTO users (id, name, role) VALUES (0, 'logged out', 'admin');

-- One row per way a user can log in; a user may have several of a kind. `data` is the kind's own:
-- for a password, its Argon2id hash (PHC string).
CREATE TABLE IF NOT EXISTS credentials (
    id               INTEGER PRIMARY KEY,
    user_id          INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind             TEXT NOT NULL CHECK (kind IN ('password', 'certificate', 'passkey')),
    data             TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS credentials_by_user ON credentials(user_id);

-- A browser that logged in. The cookie holds the token; only its hash is kept.
CREATE TABLE IF NOT EXISTS sessions (
    token_hash       TEXT PRIMARY KEY,
    user_id          INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at       INTEGER NOT NULL
);

-- How a script or curl acts as a user, with Authorization: Bearer <token>. Like sessions, only the
-- token's hash is kept; the token is shown once, when it is made.
CREATE TABLE IF NOT EXISTS api_tokens (
    token_hash       TEXT PRIMARY KEY,
    user_id          INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS api_tokens_by_user ON api_tokens(user_id);

-- Values tasks get when they declare them by name (@task(secrets=[...])), written for each task
-- into a read-only file of its sandbox. Only a logged-in admin may list or change them, and no
-- page or API reads a value back.
CREATE TABLE IF NOT EXISTS secrets (
    name             TEXT PRIMARY KEY,
    value            TEXT NOT NULL
);
