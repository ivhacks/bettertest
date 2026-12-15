// Artifacts: files uploaded to the boss, and files tasks published.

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
        let found = run.task(stage, task);
        let Some(id) = found.map(|t| t.carried_from.unwrap_or(t.id)) else {
            return Err(format!("{cant}: {run_name} has no task {producer}."));
        };
        let db = self.db();
        let unfinished = match db.task_state(id).map_err(text)? {
            None | Some(TaskState::Pending) => Some(format!("hasn't run yet{in_run}.{earlier}")),
            Some(TaskState::Running) => Some(format!("is still running{in_run}.{earlier}")),
            Some(TaskState::Skipped) => {
                Some(format!("was skipped{in_run}, so it published nothing."))
            }
            Some(TaskState::Pass | TaskState::Fail) => None,
        };
        if let Some(why) = unfinished {
            return Err(format!("{cant} because {producer} {why}"));
        }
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

// Artifacts are files anyone can upload and anything can download: docker images for workers
// without internet, vm disk images, build outputs. An artifact never changes once uploaded, so
// workers can cache them by URL.

/// 400 for a name that could reach outside the artifact directories.
fn check_artifact_name(name: &str) -> Result<(), Failure> {
    let why = "artifact names are letters, digits, '.', '-' and '_', not starting with '.'";
    (valid_artifact_name(name).then_some(())).ok_or_else(|| bad_request(why))
}

fn artifact_path(name: &str) -> Result<PathBuf, Failure> {
    check_artifact_name(name)?;
    Ok(workdir::dir("artifacts").map_err(internal)?.join(name))
}

pub(super) async fn get_artifact(AxumPath(name): AxumPath<String>) -> Result<Response, Failure> {
    let path = artifact_path(&name)?;
    file_response(&path, &name).await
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

pub(super) async fn put_artifact(
    AxumPath(name): AxumPath<String>,
    body: Body,
) -> Result<StatusCode, Failure> {
    let path = artifact_path(&name)?;
    if path.exists() {
        return Err(conflict(format!("artifact {name} already exists")));
    }
    // Upload beside the final name (a leading '.' keeps it out of the artifact namespace), then
    // hard link into place: that fails rather than overwrites if someone else got there first.
    let partial = workdir::sibling(&path, &Uuid::new_v4().simple().to_string());
    let file = workdir::new_shared_file(&partial).map_err(internal)?;
    let mut file = tokio::fs::File::from_std(file);
    let mut stream = body.into_data_stream();
    let written = async {
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| format!("upload interrupted: {e}"))?;
            file.write_all(&chunk).await.map_err(text)?;
        }
        file.flush().await.map_err(text)
    }
    .await;
    let linked = written.and_then(|()| fs::hard_link(&partial, &path).map_err(text));
    let _ = fs::remove_file(&partial);
    match linked {
        Ok(()) => Ok(StatusCode::CREATED),
        Err(e) if path.exists() => Err(conflict(format!("artifact {name} already exists: {e}"))),
        Err(e) => Err(internal(e)),
    }
}
