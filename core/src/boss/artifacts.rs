// Artifacts: files tasks published.

use super::*;

/// How the task that asks for an artifact named the run it is in: its own run
/// (get_artifact_this_run), where moving the task that publishes it earlier would help, or a run of
/// a pipeline by its id (get_artifact).
pub(super) enum RunNamed {
    ThisRun,
    ById,
}

impl Boss {
    /// Where artifact `name` of task `stage.task` in `run` is, or why there is none, in words
    /// for the log of the task that asked for it, which named `run` as `named` says.
    pub(super) fn find_artifact(
        &self,
        run: &Run,
        named: RunNamed,
        stage: &str,
        task: &str,
        name: &str,
    ) -> Result<PathBuf, String> {
        let producer = format!("{stage}.{task}");
        let cant = format!("Can't get artifact {name} of {producer}");
        let (run_name, in_run, earlier) = match named {
            RunNamed::ThisRun => {
                let earlier = format!(
                    " Move {producer} to a stage that runs before this one for the artifact to be \
                     available."
                );
                ("this run".to_string(), String::new(), earlier)
            }
            RunNamed::ById => {
                let run_name = format!("run {} of {}", short_id(run.id), run.pipeline);
                (run_name.clone(), format!(" in {run_name}"), String::new())
            }
        };
        // A task a restart carried over published nothing itself: the run it came from did.
        let Some(found) = run.task(stage, task) else {
            return Err(format!("{cant}: {run_name} has no task {producer}."));
        };
        let id = found.carried_from.unwrap_or(found.id);
        let unfinished = match found.state {
            TaskState::Pending => Some(format!("hasn't run yet{in_run}.{earlier}")),
            TaskState::Running => Some(format!("is still running{in_run}.{earlier}")),
            TaskState::Skipped => Some(format!("was skipped{in_run}, so it published nothing.")),
            TaskState::Pass | TaskState::Fail => None,
        };
        if let Some(why) = unfinished {
            return Err(format!("{cant} because {producer} {why}"));
        }
        let db = self.db();
        let published = db.artifacts(id).map_err(text)?;
        if db.deleted(id).map_err(text)?.artifacts.is_some() {
            return Err(format!(
                "{cant}: retention deleted the artifacts of {producer}{in_run}. The settings page \
                 says how long they are kept."
            ));
        }
        if !published.iter().any(|a| a.name == name) {
            let mut names: Vec<&str> = published.iter().map(|a| a.name.as_str()).collect();
            if names.is_empty() {
                names.push("nothing");
            }
            return Err(format!(
                "{producer} published no artifact named '{name}'{in_run}. It published: {}.",
                names.join(", ")
            ));
        }
        Ok(task_artifacts_dir(id).map_err(text)?.join(name))
    }

    /// The run of `pipeline` that `run` names: `latest`, the newest one in which `stage.task`
    /// passed and published artifact `name`, or a run id, whole or its first few hex digits.
    pub(super) fn resolve_run(
        &self,
        pipeline: &str,
        run: &str,
        stage: &str,
        task: &str,
        name: &str,
    ) -> Result<Run, String> {
        let cant = format!("Can't get artifact {name} of {pipeline} {stage}.{task}");
        let db = self.db();
        let known =
            self.pipedef(pipeline).is_ok() || !db.runs(pipeline, 1).map_err(text)?.is_empty();
        if !known {
            return Err(format!("{cant}: there is no pipeline named '{pipeline}'."));
        }
        let id = if run == "latest" {
            let latest = db.latest_run_with_artifact(pipeline, stage, task, name);
            let passing = format!("{stage}.{task} passing with an artifact named '{name}'");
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
}

/// 400 for a name that could reach outside the artifact directories, or the report playwright()
/// keeps beside them, which is no artifact.
fn check_artifact_name(name: &str) -> Result<(), Failure> {
    if name == PLAYWRIGHT_REPORT {
        return Err(bad_request(format!("{name} is the task page's, not an artifact")));
    }
    let why = "artifact names are letters, digits, '.', '-' and '_', not starting with '.'";
    (valid_artifact_name(name).then_some(())).ok_or_else(|| bad_request(why))
}

// Artifacts tasks published with artifact(). Each task has a directory of its own, so names only
// need to be unique within a task.

pub(super) fn task_artifacts_dir(task: Uuid) -> std::io::Result<PathBuf> {
    Ok(workdir::dir("task-artifacts")?.join(task.to_string()))
}

/// A file task `id` published, as a download: browsers save it rather than show it.
pub(super) async fn get_task_artifact(
    AxumPath((id, name)): AxumPath<(String, String)>,
) -> Result<Response, Failure> {
    let id = parse_id(&id)?;
    check_artifact_name(&name)?;
    let path = task_artifacts_dir(id).map_err(internal)?.join(&name);
    let file = file_response(&path, &name).await?;
    // Names are plain ascii without quotes (check_artifact_name), so they fit in the header as
    // they are.
    let disposition = format!("attachment; filename=\"{name}\"");
    Ok(([(header::CONTENT_DISPOSITION, disposition)], file).into_response())
}

/// Artifact `name` of task `stage.task` in run `id`, for a later task of that run. 404 says why
/// there is none, in words for that task's log.
pub(super) async fn get_run_artifact(
    State(boss): State<Shared>,
    AxumPath((id, stage, task, name)): AxumPath<(String, String, String, String)>,
) -> Result<Response, Failure> {
    let run = find_run(&boss, &id)?;
    check_artifact_name(&name)?;
    let path = boss
        .find_artifact(&run, RunNamed::ThisRun, &stage, &task, &name)
        .map_err(|reason| (StatusCode::NOT_FOUND, reason))?;
    file_response(&path, &name).await
}

/// Artifact `name` of task `stage.task` in a run of `pipeline`: `latest` (the newest run in which
/// the task passed and published it) or a run id, whole or its first few hex digits. The run it
/// came from is in the `bettertest-run` header. 404 says why there is none.
pub(super) async fn get_pipeline_artifact(
    State(boss): State<Shared>,
    AxumPath([pipeline, run, stage, task, name]): AxumPath<[String; 5]>,
) -> Result<Response, Failure> {
    check_artifact_name(&name)?;
    let not_there = |reason| (StatusCode::NOT_FOUND, reason);
    let run = boss
        .resolve_run(&pipeline, &run, &stage, &task, &name)
        .map_err(not_there)?;
    let path = boss
        .find_artifact(&run, RunNamed::ById, &stage, &task, &name)
        .map_err(not_there)?;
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
    AxumPath((task, path)): AxumPath<(String, String)>,
) -> Result<Response, Failure> {
    allowed(&boss, &headers, &peer, Role::Read)?;
    let dir = task_artifacts_dir(parse_id(&task)?).map_err(internal)?;
    let mut file = dir.clone();
    let (inner, directory) = match path.strip_suffix('/') {
        Some(inner) => (inner, true),
        None => (path.as_str(), false),
    };
    // No way out of the task's artifacts: unpacking one kept no links either (see share_tree).
    for part in inner.split('/') {
        if matches!(part, "" | "." | "..") {
            return Err(bad_request(format!(
                "{path:?} is not a path in an artifact"
            )));
        }
        file.push(part);
    }
    if directory {
        file.push("index.html");
    } else if file.is_dir() {
        return Ok(Redirect::temporary(&format!("/{task}/{path}/")).into_response());
    }
    let missing = |e: std::io::Error| match e.kind() {
        ErrorKind::NotFound => not_found(format!("{path} in the artifacts of task {task}")),
        _ => internal(e),
    };
    // The trace viewer of the report playwright() kept, on the task's page.
    if file == dir.join(PLAYWRIGHT_REPORT).join("trace/index.html") {
        let page = tokio::fs::read_to_string(&file).await.map_err(missing)?;
        let page = page.replacen("<head>", &format!("<head><script>{TRACE_JS}</script>"), 1);
        return Ok(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response());
    }
    let body = file_body(&file).await.map_err(missing)?;
    let kind = mime_guess::from_path(&file).first_or_octet_stream();
    Ok(([(header::CONTENT_TYPE, kind.as_ref())], body).into_response())
}

/// Streams the file at `path`, artifact `name`. An HTML page shows (a test report, in a view), but
/// sandboxed in an origin of its own: what a task made must not act as whoever looks at it.
pub(super) async fn file_response(path: &Path, name: &str) -> Result<Response, Failure> {
    let body = file_body(path).await.map_err(|e| match e.kind() {
        ErrorKind::NotFound => not_found(format!("artifact {name}")),
        _ => internal(e),
    })?;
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
