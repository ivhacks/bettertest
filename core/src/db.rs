use crate::workdir;
use bettertest_shared::*;
use flate2::{
    Compression,
    read::{DeflateDecoder, DeflateEncoder},
};
use rusqlite::{
    Connection, OptionalExtension, Row,
    types::{Type, ValueRef},
};
use std::{
    collections::BTreeMap,
    error::Error,
    io::{self, ErrorKind, Read},
};
use uuid::Uuid;

const SCHEMA: &str = include_str!("../schema.sql");

pub struct Db {
    conn: Connection,
}

/// When retention deleted a task's log and its artifacts: None for what it has not.
#[derive(Debug, Default, PartialEq)]
pub struct Deleted {
    pub log: Option<u64>,
    pub artifacts: Option<u64>,
}

/// A passkey as the db keeps it: its credential's row, whose it is, and webauthn-rs's record of it.
pub struct StoredPasskey {
    pub row: i64,
    pub user: i64,
    pub record: String,
}

pub fn open() -> Result<Db, Box<dyn Error>> {
    let path = workdir::dir("")?.join("bettertest.db");
    // sqlite gives the -wal and -shm files the same permissions as the db file, so making this
    // one 0666 lets every user write all three. One that exists already is left alone.
    if let Err(e) = workdir::new_shared_file(&path)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let conn = Connection::open(&path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    // In WAL mode NORMAL never corrupts the db. A power cut can only lose the newest commits.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(prepare(conn)?)
}

/// Turns on foreign keys, and gives the db the schema: all of it to a new db, and to an older one,
/// kept through an upgrade, the tables and columns it predates.
pub(crate) fn prepare(conn: Connection) -> rusqlite::Result<Db> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    let has = |sql: &str| conn.prepare(sql).is_ok();
    // A db from when a run's tasks were in stages, which could each have a task of the same name:
    // those keep their stage's in theirs ("Build.debian"). Before the schema, which has an index on
    // the new column.
    if has("SELECT stage_run_id FROM task_runs") {
        conn.execute_batch(
            "BEGIN;
             ALTER TABLE task_runs ADD pl_run_id TEXT REFERENCES pl_runs(id) ON DELETE CASCADE;
             UPDATE task_runs SET pl_run_id = was.run, name = was.known_as FROM (
                 SELECT t.id, s.pl_run_id AS run,
                        CASE count(*) OVER (PARTITION BY s.pl_run_id, t.name)
                            WHEN 1 THEN t.name ELSE s.name || '.' || t.name END AS known_as
                 FROM task_runs t JOIN stage_runs s ON s.id = t.stage_run_id
             ) AS was WHERE task_runs.id = was.id;
             DROP INDEX task_runs_by_stage_run;
             ALTER TABLE task_runs DROP COLUMN stage_run_id;
             DROP TABLE stage_runs;
             COMMIT;",
        )?;
    }
    conn.execute_batch(&format!("BEGIN; {SCHEMA} COMMIT;"))?;
    if !has("SELECT disabled FROM task_runs") {
        conn.execute(
            "ALTER TABLE task_runs ADD disabled INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // A db from before workers had keys: its workers have none, and refuse the boss once they
    // are upgraded, until they are given theirs.
    if !has("SELECT key FROM workers") {
        conn.execute("ALTER TABLE workers ADD key TEXT", [])?;
    }
    if !has("SELECT disabled FROM workers") {
        conn.execute(
            "ALTER TABLE workers ADD disabled INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // Before traces, the report was an artifact and its page opened at a test. Those tasks show
    // their report, no longer among their artifacts.
    if has("SELECT 1 FROM playwright_tests") {
        conn.execute_batch(
            "BEGIN;
             INSERT OR IGNORE INTO playwright_traces SELECT task_run_id, '' FROM playwright_tests;
             DELETE FROM task_artifacts WHERE name = 'playwright-report';
             DROP TABLE playwright_tests;
             COMMIT;",
        )?;
    }
    Ok(Db { conn })
}

/// Reads a TEXT column through `parse`, so a malformed value is an error rather than a panic.
fn text<T>(row: &Row, idx: usize, parse: impl Fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let s = row.get_ref(idx)?.as_str()?;
    parse(s).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            idx,
            Type::Text,
            format!("unexpected {s:?}").into(),
        )
    })
}

// sqlite integers are i64. Milliseconds since 1970 fit until the year 292 million.
fn to_sql(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn from_sql(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

fn time(row: &Row, idx: usize) -> rusqlite::Result<Option<u64>> {
    Ok(row.get::<_, Option<i64>>(idx)?.map(from_sql))
}

// Names in the settings table.
const ARTIFACT_DAYS: &str = "artifact_retention_days";
const LOG_DAYS: &str = "log_retention_days";

fn uuid(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s).ok()
}

/// A user's id, name and role, from the first three columns.
fn user(row: &Row) -> rusqlite::Result<(i64, String, Role)> {
    Ok((row.get(0)?, row.get(1)?, text(row, 2, Role::parse)?))
}

/// A log as one row of logs keeps it: its lines as JSON, deflated. Compressed whole: through the
/// encoder a token at a time, it took ten times as long.
fn pack(lines: &[LogLine]) -> io::Result<Vec<u8>> {
    let json = serde_json::to_vec(lines)?;
    let mut packed = vec![];
    DeflateEncoder::new(&*json, Compression::fast()).read_to_end(&mut packed)?;
    Ok(packed)
}

/// The lines `pack` packed.
fn unpack(packed: &[u8]) -> io::Result<Vec<LogLine>> {
    // Read whole, then parsed: serde_json reads a reader a byte at a time.
    let mut json = vec![];
    DeflateDecoder::new(packed).read_to_end(&mut json)?;
    Ok(serde_json::from_slice(&json)?)
}

/// The commit of a run, from its sha and branch columns at `idx` and the one after.
fn commit(row: &Row, idx: usize) -> rusqlite::Result<Option<Commit>> {
    let found = Option::zip(row.get(idx)?, row.get(idx + 1)?);
    Ok(found.map(|(sha, branch)| Commit { sha, branch }))
}

impl Db {
    fn one<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        read: impl FnOnce(&Row) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Option<T>> {
        self.conn
            .prepare_cached(sql)?
            .query_row(params, read)
            .optional()
    }

    /// Runs one statement that returns no rows.
    fn write(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<()> {
        self.changed(sql, params).map(drop)
    }

    /// `write`, saying whether the statement changed any row.
    fn changed(&self, sql: &str, params: impl rusqlite::Params) -> rusqlite::Result<bool> {
        Ok(self.conn.prepare_cached(sql)?.execute(params)? > 0)
    }

    fn all<T>(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
        read: impl FnMut(&Row) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        self.conn
            .prepare_cached(sql)?
            .query_map(params, read)?
            .collect()
    }

    /// Gives `user` the password `hash` in place of any they had.
    fn replace_password(&self, user: i64, hash: &str) -> rusqlite::Result<()> {
        let sql = "DELETE FROM credentials WHERE user_id = ?1 AND kind = 'password'";
        self.write(sql, [user])?;
        let sql = "INSERT INTO credentials (user_id, kind, data) VALUES (?1, 'password', ?2)";
        self.write(sql, (user, hash))
    }

    /// Deletes the rows of `task`'s artifacts, and of the trace its page opens in one of them.
    fn delete_artifacts(&self, task: &str) -> rusqlite::Result<()> {
        self.write("DELETE FROM task_artifacts WHERE task_run_id = ?1", [task])?;
        self.write(
            "DELETE FROM playwright_traces WHERE task_run_id = ?1",
            [task],
        )
    }

    /// The log of task `task`: what was packed of it, then the lines it logged since.
    fn log_of(&self, task: &str) -> rusqlite::Result<Vec<LogLine>> {
        let sql = "SELECT packed FROM logs WHERE task_run_id = ?1";
        let packed: Option<Vec<u8>> = self.one(sql, [task], |row| row.get(0))?;
        let mut lines = (packed.as_deref().map(unpack).transpose())
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Blob, e.into()))?
            .unwrap_or_default();
        let sql = "SELECT stream, line FROM log_lines WHERE task_run_id = ?1 ORDER BY rowid";
        lines.extend(self.all(sql, [task], |row| {
            Ok(LogLine {
                stream: text(row, 0, LogStream::parse)?,
                line: row.get(1)?,
            })
        })?);
        Ok(lines)
    }

    /// Packs the log of task `task`, which ended, into one row of logs: a run of SQLite's tests
    /// logs a million lines, 142 MB as rows and 5 MB packed, most of the db otherwise.
    fn pack_log(&self, task: &str) -> rusqlite::Result<()> {
        let lines = self.log_of(task)?;
        if lines.is_empty() {
            return Ok(());
        }
        let packed = pack(&lines).map_err(|e| rusqlite::Error::ToSqlConversionFailure(e.into()))?;
        let sql = "INSERT OR REPLACE INTO logs (task_run_id, packed) VALUES (?1, ?2)";
        self.write(sql, (task, packed))?;
        self.write("DELETE FROM log_lines WHERE task_run_id = ?1", [task])
    }

    /// Records task `task` of an older run as a restart once did when it carried `earlier` over:
    /// it keeps that result, worker and times, and points at the task that ran.
    #[cfg(test)]
    pub(crate) fn carry(&self, task: Uuid, earlier: &TaskRun) -> rusqlite::Result<()> {
        let from = earlier.ran().to_string();
        self.write(
            "UPDATE task_runs SET state = ?1, started_at = ?2, ended_at = ?3, carried_from = ?4,
             worker = (SELECT worker FROM task_runs WHERE id = ?4) WHERE id = ?5",
            (
                earlier.state.as_str(),
                earlier.started.map(to_sql),
                earlier.ended.map(to_sql),
                from,
                task.to_string(),
            ),
        )?;
        Ok(())
    }

    /// Records a new run of `pipeline` at `commit`, every task pending.
    pub fn insert_run(
        &self,
        name: &str,
        pipeline: &Pipeline,
        commit: Option<Commit>,
    ) -> rusqlite::Result<Run> {
        let tx = self.conn.unchecked_transaction()?;
        // Consecutive ids from a random one: random ids were half the gzipped pipeline page.
        let mut last = Uuid::new_v4().as_u128();
        let mut id = || {
            last = last.wrapping_add(1);
            Uuid::from_u128(last)
        };
        let run = Run {
            id: Uuid::new_v4(),
            pipeline: name.to_string(),
            state: RunState::Running,
            tasks: (pipeline.tasks.iter())
                .map(|task| TaskRun {
                    disabled: task.disabled,
                    ..TaskRun::pending(id(), task.name.clone())
                })
                .collect(),
            commit,
        };

        let (sha, branch) = run.commit.as_ref().map(|c| (&c.sha, &c.branch)).unzip();
        self.write(
            "INSERT INTO pl_runs (id, pipeline, state, commit_sha, branch)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (run.id.to_string(), name, run.state.as_str(), sha, branch),
        )?;
        for task in &run.tasks {
            self.write(
                "INSERT INTO task_runs
                 (id, pl_run_id, name, state, started_at, ended_at, carried_from, worker, disabled)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
                         (SELECT worker FROM task_runs WHERE id = ?7), ?8)",
                (
                    task.id.to_string(),
                    run.id.to_string(),
                    &task.name,
                    task.state.as_str(),
                    task.started.map(to_sql),
                    task.ended.map(to_sql),
                    task.carried_from.map(String::from),
                    task.disabled,
                ),
            )?;
        }
        tx.commit()?;
        Ok(run)
    }

    /// Sets the state a task ended in (passed, failed or skipped) at time `at`, and packs its log.
    pub fn set_task_state(&self, task: Uuid, state: TaskState, at: u64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let sql = "UPDATE task_runs SET state = ?1, ended_at = ?2 WHERE id = ?3";
        let task = task.to_string();
        self.write(sql, (state.as_str(), to_sql(at), &task))?;
        self.pack_log(&task)?;
        tx.commit()
    }

    pub fn start_task(&self, task: Uuid, worker: &str, at: u64) -> rusqlite::Result<()> {
        let sql =
            "UPDATE task_runs SET state = 'running', worker = ?1, started_at = ?2 WHERE id = ?3";
        self.write(sql, (worker, to_sql(at), task.to_string()))
    }

    pub fn set_run_state(&self, run: Uuid, state: RunState) -> rusqlite::Result<()> {
        let sql = "UPDATE pl_runs SET state = ?1 WHERE id = ?2";
        self.write(sql, (state.as_str(), run.to_string()))
    }

    pub fn append_log(&self, task: Uuid, line: &LogLine) -> rusqlite::Result<()> {
        let sql = "INSERT INTO log_lines (task_run_id, stream, line) VALUES (?1, ?2, ?3)";
        self.write(sql, (task.to_string(), line.stream.as_str(), &line.line))
    }

    /// Of a task a restart carried over, the log of the task that ran.
    pub fn log(&self, task: Uuid) -> rusqlite::Result<Vec<LogLine>> {
        let sql = "SELECT COALESCE(carried_from, id) FROM task_runs WHERE id = ?1";
        let ran: Option<String> = self.one(sql, [task.to_string()], |row| row.get(0))?;
        ran.map_or(Ok(vec![]), |ran| self.log_of(&ran))
    }

    /// The newest run of `pipeline` in which `task` passed and published artifact `name`,
    /// itself or as the task a restart carried it over from.
    pub fn latest_run_with_artifact(
        &self,
        pipeline: &str,
        task: &str,
        name: &str,
    ) -> rusqlite::Result<Option<Uuid>> {
        // The + keeps sqlite off the index on names, with which it would read and sort the task's
        // whole history: from the pipeline's newest run back, it stops at the first that will do.
        let sql = "SELECT pl_runs.id FROM pl_runs
             JOIN task_runs ON task_runs.pl_run_id = pl_runs.id
             JOIN task_artifacts
               ON task_artifacts.task_run_id = COALESCE(task_runs.carried_from, task_runs.id)
             WHERE pl_runs.pipeline = ?1 AND +task_runs.name = ?2
               AND task_runs.state = 'pass' AND task_artifacts.name = ?3
             ORDER BY pl_runs.rowid DESC LIMIT 1";
        self.one(sql, (pipeline, task, name), |row| text(row, 0, uuid))
    }

    /// The worker on which `task` of `pipeline` last passed.
    pub fn last_passed_on(&self, pipeline: &str, task: &str) -> rusqlite::Result<Option<String>> {
        // The + as in the query above.
        let sql = "SELECT task_runs.worker FROM pl_runs
             JOIN task_runs ON task_runs.pl_run_id = pl_runs.id
             WHERE pl_runs.pipeline = ?1 AND +task_runs.name = ?2
               AND task_runs.state = 'pass' AND task_runs.worker IS NOT NULL
             ORDER BY pl_runs.rowid DESC LIMIT 1";
        self.one(sql, (pipeline, task), |row| row.get(0))
    }

    /// Runs of `pipeline` whose id, without dashes, starts with `prefix` (lowercase hex digits).
    /// At most 10, newest first.
    pub fn runs_by_prefix(&self, pipeline: &str, prefix: &str) -> rusqlite::Result<Vec<Uuid>> {
        let sql =
            "SELECT id FROM pl_runs WHERE pipeline = ?1 AND replace(id, '-', '') LIKE ?2 || '%'
             ORDER BY rowid DESC LIMIT 10";
        self.all(sql, (pipeline, prefix), |row| text(row, 0, uuid))
    }

    pub fn add_artifact(&self, task: Uuid, artifact: &Artifact) -> rusqlite::Result<()> {
        let sql = "INSERT INTO task_artifacts (task_run_id, name, size) VALUES (?1, ?2, ?3)";
        self.write(
            sql,
            (task.to_string(), &artifact.name, to_sql(artifact.size)),
        )
    }

    /// The artifacts a task published, in the order the boss received them.
    pub fn artifacts(&self, task: Uuid) -> rusqlite::Result<Vec<Artifact>> {
        let sql = "SELECT name, size FROM task_artifacts WHERE task_run_id = ?1 ORDER BY rowid";
        self.all(sql, [task.to_string()], |row| {
            Ok(Artifact {
                name: row.get(0)?,
                size: from_sql(row.get(1)?),
            })
        })
    }

    /// The tasks and names of the newest 3 artifacts of `size` bytes.
    pub fn artifacts_of_size(&self, size: u64) -> rusqlite::Result<Vec<(Uuid, String)>> {
        let sql = "SELECT task_run_id, name FROM task_artifacts WHERE size = ?1
             ORDER BY rowid DESC LIMIT 3";
        self.all(sql, [to_sql(size)], |row| {
            Ok((text(row, 0, uuid)?, row.get(1)?))
        })
    }

    pub fn set_playwright_trace(&self, task: Uuid, trace: &str) -> rusqlite::Result<()> {
        let sql = "INSERT OR REPLACE INTO playwright_traces (task_run_id, trace) VALUES (?1, ?2)";
        self.write(sql, (task.to_string(), trace))
    }

    /// The trace a task's page opens in the Playwright report it kept ('' for the report itself).
    pub fn playwright_trace(&self, task: Uuid) -> rusqlite::Result<Option<String>> {
        let sql = "SELECT trace FROM playwright_traces WHERE task_run_id = ?1";
        self.one(sql, [task.to_string()], |row| row.get(0))
    }

    pub fn run(&self, id: Uuid) -> rusqlite::Result<Option<Run>> {
        let chosen = "SELECT rowid FROM pl_runs WHERE id = ?1";
        Ok(self.runs_where(chosen, [id.to_string()])?.pop())
    }

    /// The newest `limit` runs of `pipeline`, newest first.
    pub fn runs(&self, pipeline: &str, limit: usize) -> rusqlite::Result<Vec<Run>> {
        self.runs_where(
            "SELECT rowid FROM pl_runs WHERE pipeline = ?1 ORDER BY rowid DESC LIMIT ?2",
            (pipeline, to_sql(limit as u64)),
        )
    }

    /// Run `id` of `pipeline`, then the newest run older than it that is over. None of either when
    /// the pipeline has no such run.
    pub fn run_and_before(&self, pipeline: &str, id: Uuid) -> rusqlite::Result<Vec<Run>> {
        self.runs_where(
            "SELECT rowid FROM pl_runs
             WHERE pipeline = ?1 AND (id = ?2 OR state != 'running')
               AND rowid <= (SELECT rowid FROM pl_runs WHERE id = ?2 AND pipeline = ?1)
             ORDER BY rowid DESC LIMIT 2",
            (pipeline, id.to_string()),
        )
    }

    /// The newest `limit` runs of `pipeline` that had a task called `task`, newest first, each with
    /// that task alone. With `before`, a task run, only the ones older than it. By name, so a task
    /// keeps its history whatever becomes of its code. A run's tasks are recorded with it, so tasks
    /// come in the order of their runs, which the index on their names has them in already.
    pub fn task_history(
        &self,
        pipeline: &str,
        task: &str,
        before: Option<Uuid>,
        limit: usize,
    ) -> rusqlite::Result<Vec<Run>> {
        self.runs_from(
            "task_runs t JOIN pl_runs r ON r.id = t.pl_run_id
             WHERE t.name = ?1 AND r.pipeline = ?2
               AND t.rowid < ifnull((SELECT rowid FROM task_runs WHERE id = ?3), ?4)
             ORDER BY t.rowid DESC LIMIT ?5",
            (
                task,
                pipeline,
                before.map(String::from),
                i64::MAX,
                to_sql(limit as u64),
            ),
        )
    }

    /// The runs `chosen` picks out of pl_runs (their rowids), newest first, with their tasks:
    /// one query, one row per task. A run with no tasks still has its row, with the task's NULL.
    /// Joined onto pl_runs itself, the rows come in order without sqlite sorting them.
    fn runs_where(
        &self,
        chosen: &str,
        params: impl rusqlite::Params,
    ) -> rusqlite::Result<Vec<Run>> {
        let rows = format!(
            "pl_runs r LEFT JOIN task_runs t ON t.pl_run_id = r.id
             WHERE r.rowid IN ({chosen})
             ORDER BY r.rowid DESC, t.rowid"
        );
        self.runs_from(&rows, params)
    }

    /// The runs in `rows`, what a query selects from: a row per task, `t`, of a run, `r`, a run's
    /// rows together.
    fn runs_from(&self, rows: &str, params: impl rusqlite::Params) -> rusqlite::Result<Vec<Run>> {
        let sql = format!(
            "SELECT r.id, r.pipeline, r.state, r.commit_sha, r.branch,
                    t.id, t.name, t.state, t.started_at, t.ended_at, t.carried_from, t.disabled, t.worker
             FROM {rows}"
        );
        let mut statement = self.conn.prepare_cached(&sql)?;
        let mut rows = statement.query(params)?;
        let mut runs: Vec<Run> = vec![];
        while let Some(row) = rows.next()? {
            let id = text(row, 0, uuid)?;
            if runs.last().is_none_or(|run| run.id != id) {
                runs.push(Run {
                    id,
                    pipeline: row.get(1)?,
                    state: text(row, 2, RunState::parse)?,
                    tasks: vec![],
                    commit: commit(row, 3)?,
                });
            }
            let Some(run) = runs.last_mut() else { continue };
            if row.get_ref(5)? == ValueRef::Null {
                continue;
            }
            run.tasks.push(TaskRun {
                id: text(row, 5, uuid)?,
                name: row.get(6)?,
                state: text(row, 7, TaskState::parse)?,
                started: time(row, 8)?,
                ended: time(row, 9)?,
                carried_from: row.get::<_, Option<String>>(10)?.as_deref().and_then(uuid),
                disabled: row.get::<_, i64>(11)? != 0,
                worker: row.get(12)?,
            });
        }
        Ok(runs)
    }

    /// The id of the run a task belongs to, and the worker it ran on.
    pub fn task(&self, id: Uuid) -> rusqlite::Result<Option<(Uuid, Option<String>)>> {
        let sql = "SELECT pl_run_id, worker FROM task_runs WHERE id = ?1";
        self.one(sql, [id.to_string()], |row| {
            Ok((text(row, 0, uuid)?, row.get(1)?))
        })
    }

    /// The workers tasks of run `run` ran on, carried over ones' included.
    pub fn run_workers(&self, run: Uuid) -> rusqlite::Result<Vec<String>> {
        let sql = "SELECT DISTINCT worker FROM task_runs
             WHERE pl_run_id = ?1 AND worker IS NOT NULL";
        self.all(sql, [run.to_string()], |row| row.get(0))
    }

    pub fn settings(&self) -> rusqlite::Result<Settings> {
        let days = |name: &str| {
            let sql = "SELECT value FROM settings WHERE name = ?1";
            let value = self.one(sql, [name], |row| row.get::<_, String>(0));
            value.map(|v| v.and_then(|v| v.parse().ok()))
        };
        Ok(Settings {
            artifact_days: days(ARTIFACT_DAYS)?,
            log_days: days(LOG_DAYS)?,
        })
    }

    pub fn set_settings(&self, settings: &Settings) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (name, days) in [
            (ARTIFACT_DAYS, settings.artifact_days),
            (LOG_DAYS, settings.log_days),
        ] {
            match days {
                Some(days) => self.write(
                    "INSERT OR REPLACE INTO settings (name, value) VALUES (?1, ?2)",
                    (name, days.to_string()),
                )?,
                None => self.write("DELETE FROM settings WHERE name = ?1", [name])?,
            };
        }
        tx.commit()
    }

    /// Deletes the logs of up to 100 tasks that ended before `cutoff` and marks them deleted at
    /// `now`. Returns how many tasks it dealt with.
    pub fn expire_logs(&self, cutoff: u64, now: u64) -> rusqlite::Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let sql =
            "SELECT id FROM task_runs WHERE log_deleted_at IS NULL AND ended_at < ?1 LIMIT 100";
        let ids: Vec<String> = self.all(sql, [to_sql(cutoff)], |row| row.get(0))?;
        for id in &ids {
            self.write("DELETE FROM log_lines WHERE task_run_id = ?1", [id])?;
            self.write("DELETE FROM logs WHERE task_run_id = ?1", [id])?;
            let sql = "UPDATE task_runs SET log_deleted_at = ?1 WHERE id = ?2";
            self.write(sql, (to_sql(now), id))?;
        }
        tx.commit()?;
        Ok(ids.len())
    }

    /// Up to 100 tasks that ended before `cutoff` and still have artifacts or a Playwright report.
    pub fn expiring_artifacts(&self, cutoff: u64) -> rusqlite::Result<Vec<Uuid>> {
        let sql = "SELECT task_run_id FROM (SELECT task_run_id FROM task_artifacts
             UNION SELECT task_run_id FROM playwright_traces)
             JOIN task_runs ON task_runs.id = task_run_id WHERE ended_at < ?1 LIMIT 100";
        self.all(sql, [to_sql(cutoff)], |row| text(row, 0, uuid))
    }

    /// The artifacts of `tasks` are gone, deleted by retention at `now`.
    pub fn forget_artifacts(&self, tasks: &[Uuid], now: u64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for task in tasks {
            let task = task.to_string();
            self.delete_artifacts(&task)?;
            let sql = "UPDATE task_runs SET artifacts_deleted_at = ?1 WHERE id = ?2";
            self.write(sql, (to_sql(now), task))?;
        }
        tx.commit()
    }

    /// When retention deleted the log and the artifacts of a task, if it did.
    pub fn deleted(&self, task: Uuid) -> rusqlite::Result<Deleted> {
        let sql = "SELECT log_deleted_at, artifacts_deleted_at FROM task_runs WHERE id = ?1";
        let found = self.one(sql, [task.to_string()], |row| {
            Ok(Deleted {
                log: time(row, 0)?,
                artifacts: time(row, 1)?,
            })
        })?;
        Ok(found.unwrap_or_default())
    }

    /// Every user, the logged-out one first, with their credentials and how many API tokens they
    /// have.
    pub fn users(&self) -> rusqlite::Result<Vec<User>> {
        let sql = "SELECT id, name, role,
                (SELECT count(*) FROM credentials c WHERE c.user_id = u.id AND kind = 'password'),
                (SELECT count(*) FROM api_tokens t WHERE t.user_id = u.id)
             FROM users u ORDER BY id != 0, name";
        // Each user's client certificates and passkeys, oldest first.
        let certificates =
            "SELECT id, json_extract(data, '$.label'), json_extract(data, '$.expires')
             FROM credentials WHERE user_id = ?1 AND kind = 'certificate' ORDER BY id";
        let passkeys = "SELECT id, json_extract(data, '$.label')
             FROM credentials WHERE user_id = ?1 AND kind = 'passkey' ORDER BY id";
        self.all(sql, [], |row| {
            let (id, name, role) = user(row)?;
            Ok(User {
                id,
                name,
                role,
                passwords: row.get(3)?,
                tokens: row.get(4)?,
                certs: self.all(certificates, [id], |row| {
                    let (id, label, expires) = (row.get(0)?, row.get(1)?, row.get(2)?);
                    Ok(Certificate { id, label, expires })
                })?,
                keys: self.all(passkeys, [id], |row| {
                    let (id, label) = (row.get(0)?, row.get(1)?);
                    Ok(Passkey { id, label })
                })?,
            })
        })
    }

    /// Records a way `user` logs in of `kind`: a client certificate by its label, fingerprint and
    /// expiry, as the boss keeps nothing else of it, or a passkey: its label, its id as the browser
    /// names it (`credential`), and webauthn-rs's record of it (public key and signature counter).
    pub fn add_credential(
        &self,
        user: i64,
        kind: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<()> {
        let sql = "INSERT INTO credentials (user_id, kind, data) VALUES (?1, ?2, ?3)";
        self.write(sql, (user, kind, data.to_string()))
    }

    /// Revokes a client certificate or a passkey: from now on it logs nobody in. False when there
    /// is no such certificate or passkey.
    pub fn revoke_credential(&self, credential: i64) -> rusqlite::Result<bool> {
        let sql = "DELETE FROM credentials WHERE id = ?1 AND kind IN ('certificate', 'passkey')";
        self.changed(sql, [credential])
    }

    /// The passkey with this credential id.
    pub fn passkey(&self, credential: &str) -> rusqlite::Result<Option<StoredPasskey>> {
        let sql = "SELECT id, user_id, json_extract(data, '$.passkey') FROM credentials
             WHERE kind = 'passkey' AND json_extract(data, '$.credential') = ?1";
        self.one(sql, [credential], |row| {
            Ok(StoredPasskey {
                row: row.get(0)?,
                user: row.get(1)?,
                record: row.get(2)?,
            })
        })
    }

    /// webauthn-rs's records of a user's passkeys, oldest first.
    pub fn user_passkeys(&self, user: i64) -> rusqlite::Result<Vec<String>> {
        let sql = "SELECT json_extract(data, '$.passkey') FROM credentials
             WHERE user_id = ?1 AND kind = 'passkey' ORDER BY id";
        self.all(sql, [user], |row| row.get(0))
    }

    /// Replaces webauthn-rs's record of a passkey, whose signature counter moved on at a login.
    pub fn set_passkey(&self, credential: i64, passkey: &str) -> rusqlite::Result<()> {
        let sql =
            "UPDATE credentials SET data = json_set(data, '$.passkey', json(?2)) WHERE id = ?1";
        self.write(sql, (credential, passkey))
    }

    /// What a logged-out request may do.
    pub fn logged_out(&self) -> rusqlite::Result<Role> {
        let sql = "SELECT role FROM users WHERE id = 0";
        let mut statement = self.conn.prepare_cached(sql)?;
        statement.query_row([], |row| text(row, 0, Role::parse))
    }

    /// The id, name and role of the user whose client certificate has this fingerprint.
    pub fn certificate_user(
        &self,
        fingerprint: &str,
    ) -> rusqlite::Result<Option<(i64, String, Role)>> {
        let sql = "SELECT users.id, users.name, users.role FROM credentials
             JOIN users ON users.id = credentials.user_id
             WHERE credentials.kind = 'certificate'
               AND json_extract(credentials.data, '$.fingerprint') = ?1";
        self.one(sql, [fingerprint], user)
    }

    /// Adds a user with their password (its Argon2id hash), in one transaction, so a user is never
    /// left without the password they were added with.
    pub fn add_user(&self, name: &str, role: Role, hash: &str) -> rusqlite::Result<i64> {
        let tx = self.conn.unchecked_transaction()?;
        let sql = "INSERT INTO users (name, role) VALUES (?1, ?2)";
        self.write(sql, (name, role.as_str()))?;
        let user = self.conn.last_insert_rowid();
        self.replace_password(user, hash)?;
        tx.commit()?;
        Ok(user)
    }

    /// False when there is no such user.
    pub fn set_role(&self, user: i64, role: Role) -> rusqlite::Result<bool> {
        let sql = "UPDATE users SET role = ?1 WHERE id = ?2";
        self.changed(sql, (role.as_str(), user))
    }

    /// Removes a user, with their credentials and sessions. The logged-out user stays.
    pub fn remove_user(&self, user: i64) -> rusqlite::Result<()> {
        self.write("DELETE FROM users WHERE id = ?1 AND id != 0", [user])
    }

    /// Replaces a user's password (its Argon2id hash).
    pub fn set_password(&self, user: i64, hash: &str) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        self.replace_password(user, hash)?;
        tx.commit()
    }

    /// The id and password hash of the user called `name`, if they have a password.
    pub fn password(&self, name: &str) -> rusqlite::Result<Option<(i64, String)>> {
        let sql = "SELECT users.id, credentials.data FROM users
             JOIN credentials ON credentials.user_id = users.id AND credentials.kind = 'password'
             WHERE users.name = ?1";
        self.one(sql, [name], |row| Ok((row.get(0)?, row.get(1)?)))
    }

    pub fn add_api_token(&self, token_hash: &str, user: i64) -> rusqlite::Result<()> {
        let sql = "INSERT INTO api_tokens (token_hash, user_id) VALUES (?1, ?2)";
        self.write(sql, (token_hash, user))
    }

    /// The id, name and role of the user an API token is for.
    pub fn api_token(&self, token_hash: &str) -> rusqlite::Result<Option<(i64, String, Role)>> {
        let sql = "SELECT users.id, users.name, users.role FROM api_tokens
             JOIN users ON users.id = api_tokens.user_id WHERE api_tokens.token_hash = ?1";
        self.one(sql, [token_hash], user)
    }

    pub fn revoke_api_tokens(&self, user: i64) -> rusqlite::Result<()> {
        self.write("DELETE FROM api_tokens WHERE user_id = ?1", [user])
    }

    pub fn add_session(&self, token_hash: &str, user: i64, expires: u64) -> rusqlite::Result<()> {
        let sql = "INSERT INTO sessions (token_hash, user_id, expires_at) VALUES (?1, ?2, ?3)";
        self.write(sql, (token_hash, user, to_sql(expires)))
    }

    /// The user of an unexpired session, as (id, name, role, expires).
    pub fn session(
        &self,
        token_hash: &str,
        now: u64,
    ) -> rusqlite::Result<Option<(i64, String, Role, u64)>> {
        let sql = "SELECT users.id, users.name, users.role, sessions.expires_at FROM sessions
             JOIN users ON users.id = sessions.user_id
             WHERE sessions.token_hash = ?1 AND sessions.expires_at > ?2";
        self.one(sql, (token_hash, to_sql(now)), |row| {
            let (id, name, role) = user(row)?;
            Ok((id, name, role, from_sql(row.get(3)?)))
        })
    }

    pub fn extend_session(&self, token_hash: &str, expires: u64) -> rusqlite::Result<()> {
        let sql = "UPDATE sessions SET expires_at = ?1 WHERE token_hash = ?2";
        self.write(sql, (to_sql(expires), token_hash))
    }

    pub fn end_session(&self, token_hash: &str) -> rusqlite::Result<()> {
        self.write("DELETE FROM sessions WHERE token_hash = ?1", [token_hash])
    }

    /// Deletes the sessions that have expired by `now`, whether or not anyone logged out.
    pub fn expire_sessions(&self, now: u64) -> rusqlite::Result<()> {
        self.write("DELETE FROM sessions WHERE expires_at <= ?1", [to_sql(now)])
    }

    /// The names of the secrets, sorted. Never their values: those go only to the tasks that
    /// declare them (see secrets_named).
    pub fn secret_names(&self) -> rusqlite::Result<Vec<String>> {
        let sql = "SELECT name FROM secrets ORDER BY name";
        self.all(sql, [], |row| row.get(0))
    }

    /// The value of each of `names` there is a secret for.
    pub fn secrets_named(&self, names: &[String]) -> rusqlite::Result<BTreeMap<String, String>> {
        let mut found = BTreeMap::new();
        for name in names {
            let sql = "SELECT value FROM secrets WHERE name = ?1";
            if let Some(value) = self.one(sql, [name], |row| row.get(0))? {
                found.insert(name.clone(), value);
            }
        }
        Ok(found)
    }

    /// Adds secret `name`, or replaces its value.
    pub fn set_secret(&self, name: &str, value: &str) -> rusqlite::Result<()> {
        let sql = "INSERT OR REPLACE INTO secrets (name, value) VALUES (?1, ?2)";
        self.write(sql, (name, value))
    }

    pub fn remove_secret(&self, name: &str) -> rusqlite::Result<()> {
        self.write("DELETE FROM secrets WHERE name = ?1", [name])
    }

    pub fn workers(&self) -> rusqlite::Result<Vec<String>> {
        self.all("SELECT url FROM workers ORDER BY rowid", [], |row| {
            row.get(0)
        })
    }

    /// Adds a worker the boss keeps a connection to. Adding one twice is fine.
    pub fn add_worker(&self, url: &str) -> rusqlite::Result<()> {
        self.write("INSERT OR IGNORE INTO workers (url) VALUES (?1)", [url])
    }

    /// Gives worker `url` the key the boss shows it. Returns whether that changed it.
    pub fn set_worker_key(&self, url: &str, key: &str) -> rusqlite::Result<bool> {
        let sql = "UPDATE workers SET key = ?2 WHERE url = ?1 AND key IS NOT ?2";
        Ok(self.conn.execute(sql, [url, key])? > 0)
    }

    /// The key the boss shows worker `url`, if it was given one.
    pub fn worker_key(&self, url: &str) -> rusqlite::Result<Option<String>> {
        let sql = "SELECT key FROM workers WHERE url = ?1";
        let key = self
            .conn
            .query_row(sql, [url], |row| row.get(0))
            .optional()?;
        Ok(key.flatten())
    }

    /// Sets whether worker url is disabled.
    pub fn set_worker_disabled(&self, url: &str, disabled: bool) -> rusqlite::Result<()> {
        let sql = "UPDATE workers SET disabled = ?2 WHERE url = ?1";
        self.write(sql, (url, i64::from(disabled)))
    }

    /// Whether worker url is disabled.
    pub fn worker_disabled(&self, url: &str) -> rusqlite::Result<bool> {
        let sql = "SELECT disabled FROM workers WHERE url = ?1";
        let disabled: Option<i64> = self
            .conn
            .query_row(sql, [url], |row| row.get(0))
            .optional()?;
        Ok(disabled.is_some_and(|d| d != 0))
    }

    pub fn forget_worker(&self, url: &str) -> rusqlite::Result<()> {
        self.write("DELETE FROM workers WHERE url = ?1", [url])?;
        self.write("DELETE FROM heartbeats WHERE who = ?1", [url])
    }

    pub fn heartbeat(&self, who: &str, at: u64) -> rusqlite::Result<()> {
        let sql = "INSERT INTO heartbeats (who, at) VALUES (?1, ?2)
             ON CONFLICT (who) DO UPDATE SET at = excluded.at";
        self.write(sql, (who, to_sql(at)))
    }

    pub fn last_heartbeat(&self, who: &str) -> rusqlite::Result<Option<u64>> {
        let sql = "SELECT at FROM heartbeats WHERE who = ?1";
        self.one(sql, [who], |row| Ok(from_sql(row.get(0)?)))
    }

    /// The runs not over, oldest first. When the boss starts, those are the ones the previous boss
    /// process left going.
    pub fn running_runs(&self) -> rusqlite::Result<Vec<Uuid>> {
        let sql = "SELECT id FROM pl_runs WHERE state = 'running' ORDER BY rowid";
        self.all(sql, [], |row| text(row, 0, uuid))
    }

    /// Where run `id` comes in the order runs were started.
    pub fn run_order(&self, id: Uuid) -> rusqlite::Result<i64> {
        let sql = "SELECT rowid FROM pl_runs WHERE id = ?1";
        let mut statement = self.conn.prepare_cached(sql)?;
        statement.query_row([id.to_string()], |row| row.get(0))
    }

    /// Puts a task back to pending, as if it had never run, but for its log: a resumed run runs it
    /// again, or Play does. So its run goes on, and does not leave it out. Its artifacts' files are the
    /// caller's to delete.
    pub fn rewind_task(&self, task: Uuid) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let task = task.to_string();
        self.delete_artifacts(&task)?;
        self.write(
            "UPDATE task_runs SET state = 'pending', worker = NULL, started_at = NULL,
             ended_at = NULL, carried_from = NULL, disabled = 0,
             log_deleted_at = NULL, artifacts_deleted_at = NULL WHERE id = ?1",
            [&task],
        )?;
        self.write(
            "UPDATE pl_runs SET state = 'running'
             WHERE id = (SELECT pl_run_id FROM task_runs WHERE id = ?1)",
            [&task],
        )?;
        tx.commit()
    }
}

#[cfg(test)]
#[path = "../test/db.rs"]
pub(crate) mod tests;
