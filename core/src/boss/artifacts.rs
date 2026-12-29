// Artifacts: files tasks published.

use super::*;
use crate::{client::sha256, workdir::RemoveOnDrop};

/// How the task that asks for an artifact named the run it is in: its own run (depends()), or a run
/// of a pipeline by its id (get_artifact).
pub(super) enum RunNamed {
    ThisRun,
    ById,
}

/// Where artifact `name` of `task` in `run` is, or why there is none, in words for the
/// log of the task that asked for it, which named `run` as `named` says.
pub(super) fn find_artifact(
    db: &Db,
    run: &Run,
    named: RunNamed,
    task: &str,
    name: &str,
) -> Result<PathBuf, String> {
    let cant = format!("Can't get artifact {name} of {task}");
    let (run_name, in_run) = match named {
        RunNamed::ThisRun => ("this run".to_string(), String::new()),
        RunNamed::ById => {
            let run_name = format!("run {} of {}", short_id(run.id), run.pipeline);
            (run_name.clone(), format!(" in {run_name}"))
        }
    };
    let Some(found) = run.task(task) else {
        return Err(format!("{cant}: {run_name} has no task {task}."));
    };
    let id = found.ran();
    let unfinished = match found.state {
        TaskState::Pending => Some(format!("hasn't run yet{in_run}.")),
        TaskState::Running => Some(format!("is still running{in_run}.")),
        TaskState::Skipped => Some(format!("was skipped{in_run}, so it published nothing.")),
        TaskState::Pass | TaskState::Fail => None,
    };
    if let Some(why) = unfinished {
        return Err(format!("{cant} because {task} {why}"));
    }
    if db.deleted(id).map_err(text)?.artifacts.is_some() {
        return Err(format!(
            "{cant}: retention deleted the artifacts of {task}{in_run}. The settings page \
             says how long they are kept."
        ));
    }
    let published = db.artifacts(id).map_err(text)?;
    if !published.iter().any(|a| a.name == name) {
        let mut names: Vec<&str> = published.iter().map(|a| a.name.as_str()).collect();
        if names.is_empty() {
            names.push("nothing");
        }
        return Err(format!(
            "{task} published no artifact named '{name}'{in_run}. It published: {}.",
            names.join(", ")
        ));
    }
    Ok(task_artifacts_dir(id).map_err(text)?.join(name))
}

impl Boss {
    /// The run of `pipeline` that `run` names: `latest`, the newest one in which `task` passed
    /// and published artifact `name`, or a run id, whole or its first few hex digits.
    pub(super) fn resolve_run(
        &self,
        pipeline: &str,
        run: &str,
        task: &str,
        name: &str,
    ) -> Result<Run, String> {
        let cant = format!("Can't get artifact {name} of {pipeline} {task}");
        let db = self.db();
        let known =
            self.pipedef(pipeline).is_ok() || !db.runs(pipeline, 1).map_err(text)?.is_empty();
        if !known {
            return Err(format!("{cant}: there is no pipeline named '{pipeline}'."));
        }
        let id = if run == "latest" {
            let latest = db.latest_run_with_artifact(pipeline, task, name);
            let passing = format!("{task} passing with an artifact named '{name}'");
            let none = || format!("{cant}: no run of {pipeline} has {passing}.");
            latest.map_err(text)?.ok_or_else(none)?
        } else {
            let prefix = run.replace('-', "").to_ascii_lowercase();
            let hex = prefix.chars().all(|c| c.is_ascii_hexdigit());
            if prefix.is_empty() || prefix.len() > 32 || !hex {
                return Err(format!(
                    "{cant}: '{run}' is not a run id. Use LATEST, or a run's id like 6dfde7."
                ));
            }
            let found = db.runs_by_prefix(pipeline, &prefix).map_err(text)?;
            match found.as_slice() {
                [] => return Err(format!("{cant}: {pipeline} has no run {run}.")),
                [id] => *id,
                several => {
                    let ids: Vec<String> = several
                        .iter()
                        .map(|id| format!("{:.12}", id.simple().to_string()))
                        .collect();
                    return Err(format!(
                        "{cant}: run id {run} could be any of {}. Use more of it.",
                        ids.join(", ")
                    ));
                }
            }
        };
        let run = db.run(id).map_err(text)?;
        run.ok_or_else(|| format!("{cant}: run {id} vanished."))
    }

    /// Makes `artifact` of `task` one file with another of the same bytes, if it can.
    pub(super) fn share_artifact(&self, task: Uuid, artifact: &Artifact) -> std::io::Result<()> {
        let path = task_artifacts_dir(task)?.join(&artifact.name);
        let as_big = self.db().artifacts_of_size(artifact.size);
        for (task, name) in as_big.unwrap_or_default() {
            let kept = task_artifacts_dir(task)?.join(name);
            // Linked, then read: what was compared stays, whatever becomes of `kept`.
            let link = RemoveOnDrop(workdir::sibling(&path, &Uuid::new_v4().to_string()));
            if kept != path
                && fs::hard_link(kept, &link.0).is_ok()
                && sha256(&link.0)? == sha256(&path)?
            {
                return fs::rename(&link.0, &path);
            }
        }
        Ok(())
    }
}

/// 400 for a name that could reach outside the artifact directories, or the report playwright()
/// keeps beside them, which is no artifact.
fn check_artifact_name(name: &str) -> Result<(), Failure> {
    if name == PLAYWRIGHT_REPORT {
        return Err(bad_request(format!(
            "{name} is the task page's, not an artifact"
        )));
    }
    if !valid_artifact_name(name) {
        let why = "artifact names are letters, digits, '.', '-' and '_', not starting with '.'";
        return Err(bad_request(why));
    }
    Ok(())
}

// Artifacts tasks published with artifact(). Each task has a directory of its own, so names only
// need to be unique within a task.

pub(super) fn task_artifacts_dir(task: Uuid) -> std::io::Result<PathBuf> {
    Ok(workdir::dir("task-artifacts")?.join(task.to_string()))
}

/// Deletes the files of `task`'s artifacts, which it may not have. Ones that will not go are
/// logged and left.
pub(super) fn delete_artifact_files(task: Uuid) {
    if let Err(e) = task_artifacts_dir(task).and_then(fs::remove_dir_all)
        && e.kind() != ErrorKind::NotFound
    {
        eprintln!("could not delete the artifacts of task {task}: {e}");
    }
}

/// Artifact `name` of `task` in run `id`, for a later task of that run. 404 says why
/// there is none, in words for that task's log.
pub(super) async fn get_run_artifact(
    State(boss): State<Shared>,
    AxumPath((id, task, name)): AxumPath<(String, String, String)>,
    asked: HeaderMap,
) -> Result<Response, Failure> {
    check_artifact_name(&name)?;
    let run = find_run(&boss.db(), &id)?;
    let path = find_artifact(&boss.db(), &run, RunNamed::ThisRun, &task, &name)
        .map_err(|reason| (StatusCode::NOT_FOUND, reason))?;
    unless_held(&asked, &path, &name).await
}

/// The artifact at `path`, or 304 when `If-None-Match` is the sha256 of its bytes: the worker that
/// asks has them already, from an earlier run.
async fn unless_held(asked: &HeaderMap, path: &Path, name: &str) -> Result<Response, Failure> {
    if let Some(held) = asked.get(header::IF_NONE_MATCH) {
        let file = path.to_path_buf();
        let sum = tokio::task::spawn_blocking(move || sha256(&file)).await;
        if let Ok(Ok(sum)) = sum
            && held.as_bytes() == format!("\"{sum}\"").as_bytes()
        {
            return Ok(StatusCode::NOT_MODIFIED.into_response());
        }
    }
    file_response(path, name).await
}

/// The one artifact of `task` in run `id`, whose name is in the `bettertest-artifact`
/// header, for a task that depends on it without saying which. 404 says why, when it published
/// none, or several.
pub(super) async fn get_only_artifact(
    State(boss): State<Shared>,
    AxumPath((id, task)): AxumPath<(String, String)>,
    asked: HeaderMap,
) -> Result<Response, Failure> {
    let run = find_run(&boss.db(), &id)?;
    let found = {
        let db = boss.db();
        let ran = run.task(&task);
        let published = match ran.map(TaskRun::ran) {
            Some(id) => db.artifacts(id).map_err(internal)?,
            None => vec![],
        };
        match published.as_slice() {
            [first, _, ..] => {
                let names: Vec<&str> = published.iter().map(|a| a.name.as_str()).collect();
                Err(format!(
                    "{task} published several artifacts: {}. Say which: depends({task}, \"{}\").",
                    names.join(", "),
                    first.name
                ))
            }
            // Of none, this says why.
            _ => {
                let name = published.first().map_or("(any)", |only| only.name.as_str());
                find_artifact(&db, &run, RunNamed::ThisRun, &task, name)
                    .map(|path| (path, name.to_string()))
            }
        }
    };
    let (path, name) = found.map_err(|reason| (StatusCode::NOT_FOUND, reason))?;
    let file = unless_held(&asked, &path, &name).await?;
    Ok(([("bettertest-artifact", name)], file).into_response())
}

/// Artifact `name` of `task` in a run of `pipeline`: `latest` (the newest run in which
/// the task passed and published it) or a run id, whole or its first few hex digits. The run it
/// came from is in the `bettertest-run` header. 404 says why there is none.
pub(super) async fn get_pipeline_artifact(
    State(boss): State<Shared>,
    AxumPath([pipeline, run, task, name]): AxumPath<[String; 4]>,
) -> Result<Response, Failure> {
    check_artifact_name(&name)?;
    let not_there = |reason| (StatusCode::NOT_FOUND, reason);
    let run = boss
        .resolve_run(&pipeline, &run, &task, &name)
        .map_err(not_there)?;
    let path = find_artifact(&boss.db(), &run, RunNamed::ById, &task, &name);
    let path = path.map_err(not_there)?;
    let file = file_response(&path, &name).await?;
    Ok(([("bettertest-run", run.id.to_string())], file).into_response())
}

/// What the artifact port serves: the files tasks published, task `<task>`'s artifact `<name>` at
/// `/<task>/<name>`, and a directory artifact's files under it. Their own origin lets a report a
/// task made run as a page, service worker and all (Playwright's trace viewer has one), without
/// acting as whoever looks at it: it can read nothing of the boss's origin, and the boss takes no
/// change it asks for (see guard).
pub(super) fn artifact_router(boss: Shared) -> Router {
    Router::new()
        .route("/{task}/{*path}", get(get_artifact_file))
        .with_state(boss)
}

/// What the trace viewer runs first on a task's page: it sizes the frame, and keeps it from
/// scrolling the page.
const TRACE_JS: &str = include_str!("../../scripts/trace.js");

/// A file of an artifact. A directory's path, ending in a slash, is its index.html; without the
/// slash it is redirected to it, so the page's relative links find the files beside it.
pub(super) async fn get_artifact_file(
    State(boss): State<Shared>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    headers: HeaderMap,
    uri: Uri,
    AxumPath((task, path)): AxumPath<(String, String)>,
) -> Result<Response, Failure> {
    let (me, _) = who(&boss, &headers, &peer)?;
    if let Some(refused) = refusal(&me, Role::Read) {
        return Err(refused);
    }
    let dir = task_artifacts_dir(parse_id(&task)?).map_err(internal)?;
    let mut file = dir.clone();
    // A directory's path, without its slash.
    let directory = path.strip_suffix('/');
    // No way out of the task's artifacts: unpacking one kept no links either (see share_tree).
    for part in directory.unwrap_or(&path).split('/') {
        if matches!(part, "" | "." | "..") {
            return Err(bad_request(format!(
                "{path:?} is not a path in an artifact"
            )));
        }
        file.push(part);
    }
    if directory.is_some() {
        file.push("index.html");
    } else if file.is_dir() {
        // Still percent-encoded: decoded, a '?' or a line break would break it.
        return Ok(Redirect::temporary(&format!("{}/", uri.path())).into_response());
    }
    let what = format!("{path} in the artifacts of task {task}");
    // The trace viewer of the report playwright() kept, on the task's page.
    if file == dir.join(PLAYWRIGHT_REPORT).join("trace/index.html") {
        let page = tokio::fs::read_to_string(&file)
            .await
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => not_found(what),
                _ => internal(e),
            })?;
        let page = page.replacen("<head>", &format!("<head><script>{TRACE_JS}</script>"), 1);
        return Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response());
    }
    let body = file_body(&file, what).await?;
    let kind = mime_guess::from_path(&file).first_or_octet_stream();
    Ok(([(header::CONTENT_TYPE, kind.as_ref())], body).into_response())
}

/// Streams the file at `path`, artifact `name`. An HTML page shows (a test report, in a view), but
/// sandboxed in an origin of its own: what a task made must not act as whoever looks at it.
pub(super) async fn file_response(path: &Path, name: &str) -> Result<Response, Failure> {
    let body = file_body(path, format!("artifact {name}")).await?;
    let kind = if name.ends_with(".html") {
        "text/html; charset=utf-8"
    } else {
        "application/octet-stream"
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts"),
    ];
    Ok((headers, body).into_response())
}
