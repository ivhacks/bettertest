// Pure view functions: data in, html out. The components in main.rs own state and side effects;
// everything here can be tested by comparing exact html.

use bettertest_shared::*;
use std::collections::HashMap;
use yew::prelude::*;

/// The top of every page, one row: the mark, what this page is about and can do, then an icon for
/// each page and the account. On a phone a page's path takes a line below the icons.
pub fn header(crumbs: Html, actions: Html, account: Html) -> Html {
    html! {
        <header>
            <a class="home" href="/" aria-label="bettertest"></a>
            <span class="context">{ crumbs }<span class="actions">{ actions }</span></span>
            <nav class="links">
                { icon("Pipelines", Some("/"), html! {
                    <><rect x="3.5" y="4.5" width="17" height="15" /><path d="M3.5 9.5h17M3.5 14.5h17M9.5 9.5v10M15 9.5v10" /></>
                }) }
                { icon("Workers", Some("/workers"), html! {
                    <><rect x="3.5" y="4.5" width="17" height="6" /><rect x="3.5" y="13.5" width="17" height="6" /><path d="M7 7.5h2M7 16.5h2" /></>
                }) }
                { icon("Settings", Some("/settings"), html! {
                    <><path d="M3.5 7.5h17M3.5 16.5h17" /><circle cx="9" cy="7.5" r="2.5" fill="var(--background)" /><circle cx="15" cy="16.5" r="2.5" fill="var(--background)" /></>
                }) }
                { icon("Users", Some("/users"), html! {
                    <><circle cx="9" cy="8.5" r="3" /><path d="M3 19.5c1-3 3-4.5 6-4.5s5 1.5 6 4.5" /><path d="M15 5.8a3 3 0 0 1 0 5.4M17.5 15.3c1.6.6 2.7 2 3.3 4.2" /></>
                }) }
                { account }
            </nav>
        </header>
    }
}

/// One of the header's icons: a 24px line drawing in a 44px square that lights up and presses like
/// a button (`.icon` in style.css). A link to `href`, or with none, the button that opens the
/// account menu.
fn icon(name: &str, href: Option<&str>, shapes: Html) -> Html {
    let tag = if href.is_some() { "a" } else { "button" };
    let popover = href.is_none().then_some("account");
    html! {
        <@{tag} class="icon" href={href.map(str::to_string)} popovertarget={popover} title={name.to_string()} aria-label={name.to_string()}><svg aria-hidden="true">{ shapes }</svg></@>
    }
}

/// Until a page's data arrives.
pub fn loading() -> Html {
    html! { <p class="empty">{ "Loading…" }</p> }
}

/// What went wrong, or what a page has to say instead of its data.
pub fn notice(text: &str) -> Html {
    html! { <pre class="notice">{ text }</pre> }
}

/// One tab per pipeline along the bottom, like sheets in a spreadsheet.
pub fn tabs(names: &[String], current: &str) -> Html {
    html! {
        <nav class="tabs">
            { for names.iter().map(|name| {
                let class = if name == current { "tab current" } else { "tab" };
                html! { <a class={class} href={format!("/pipeline/{name}")}>{ name }</a> }
            }) }
        </nav>
    }
}

/// How the grid lays out the stage and task names and cells, measured in the browser (see
/// `label_layout`).
#[derive(Default)]
pub struct GridLayout {
    pub stages: Tilt,
    pub tasks: Tilt,
    // By stage: columns too narrow for gaps between them, so the stage's tasks run together into
    // one rectangle.
    pub dense: Vec<bool>,
}

/// How one row of names lies.
#[derive(Clone, Copy, Default)]
pub struct Tilt {
    // The sine of the angle the names tilt up by, all the same. 0 is flat. A sine, not an angle:
    // the browser takes its arcsine, so the wasm carries no trigonometry.
    pub sine: f64,
    // The height of the row, in px. 0 leaves it to the browser.
    pub height: f64,
}

/// How names `labels` px long lie, each over a column `columns` px wide, with lines `line` px
/// tall; a hidden name is 0 long. Flat when every name fits its column. Otherwise every name tilts
/// by the one angle that keeps them as flat as possible while neighbours keep half a line clear
/// between them across, so they never run together, and none reaches past the grid's right edge,
/// `rooms` px to the right of where each rises.
pub fn label_layout(columns: &[f64], rooms: &[f64], labels: &[f64], line: f64) -> Tilt {
    // Room on either side of a name, so neighbours never touch.
    const MARGIN: f64 = 8.0;
    let shown = || (columns.iter().zip(labels)).filter(|(_, l)| **l > 0.0);
    if shown().all(|(c, l)| l + MARGIN <= *c) {
        return Tilt::default();
    }
    let narrowest = shown().map(|(c, _)| *c).fold(f64::INFINITY, f64::min);
    // Neighbouring names are parallel, one column apart: `narrowest * sin(angle)` apart across.
    let mut sine = (1.5 * line / narrowest).clamp(0.0, 1.0);
    // A name rises to the right, `label * cos(angle)` across.
    for (room, label) in rooms.iter().zip(labels).filter(|(_, l)| **l > 0.0) {
        let cosine = ((room - MARGIN / 2.0) / label).clamp(0.0, 1.0);
        sine = sine.max((1.0 - cosine * cosine).sqrt());
    }
    let tallest = labels.iter().copied().fold(0.0, f64::max);
    let height = tallest * sine + line * (1.0 - sine * sine).sqrt() + 4.0;
    Tilt {
        sine,
        height: height.ceil(),
    }
}

/// One row per run, newest on top. The columns are the tasks of the pipedef as it is now. A run
/// from before a task existed shows an empty cell there. A CSS grid, one track per task, each
/// stage as wide as the square root of its tasks: more tasks make a stage wider, but each of them
/// narrower, so each of a stage of 2 gets 71% of a single task's width, not 50%. Stages sit
/// further apart than tasks. `rows` are rows whose cells `run_row` makes.
pub fn grid(pipeline: &Pipeline, layout: &GridLayout, rows: Html, node: &NodeRef) -> Html {
    // The run ids' own width: a running run is cancelled from its results or a task's page.
    let mut columns = String::from("max-content");
    for stage in &pipeline.stages {
        let each = (stage.tasks.len() as f64).sqrt() / stage.tasks.len() as f64;
        // minmax(0, …): the weights alone size the columns, never the names in them.
        columns += &format!(" minmax(0, {}fr)", decimal(each, 4)).repeat(stage.tasks.len());
    }
    let (stages, tasks) = (layout.stages, layout.tasks);
    html! {
        <div class="grid" ref={node} role="table" style={format!("grid-template-columns: {columns}; --stages: {}", pipeline.stages.len())}>
            <style>
                // Where a phone's stages do not fit a finger (46px) each beside the run's id (56px
                // and a pixel spare), a run is one cell. A pipeline yet to run keeps its stage names.
                { format!("@container (width<{}px){{.grid:has(.whole) .head,.grid>div>span{{display:none}}.grid .whole{{display:contents}}.whole a{{grid-column:2/-1}}}}", 57 + 46 * pipeline.stages.len()) }
            </style>
            <div class={classes!("head", stages.class())} role="row">
                <div class="run" role="columnheader"></div>
                { for pipeline.stages.iter().map(|stage| html! {
                    <div class="stage" role="columnheader" style={format!("--tasks: {}; {}", stage.tasks.len(), stages.height().unwrap_or_default())}>
                        <span style={stages.rotate()}>{ &stage.name }</span>
                    </div>
                }) }
            </div>
            <div class={classes!("head", tasks.class())} role="row">
                <div role="columnheader" style={tasks.height()}></div>
                { for pipeline.stages.iter().enumerate().flat_map(|(s, stage)| {
                    stage.tasks.iter().enumerate().map(move |(t, task)| html! {
                        // `first` opens a stage, after the wider gap between stages; `dense` packs its tasks.
                        <div class={classes!("task", (t == 0).then_some("first"), (layout.dense.get(s) == Some(&true)).then_some("dense"))} role="columnheader" style={tasks.height()}>
                            <span style={tasks.rotate()}>{ &task.name }</span>
                        </div>
                    })
                }) }
            </div>
            { rows }
        </div>
    }
}

impl Tilt {
    fn class(&self) -> Option<&'static str> {
        (self.sine > 0.0).then_some("tilted")
    }

    fn height(&self) -> Option<String> {
        (self.height > 0.0).then(|| format!("height: {}px", self.height as u64))
    }

    fn rotate(&self) -> Option<String> {
        (self.sine > 0.0).then(|| format!("transform: rotate(asin(-{}))", decimal(self.sine, 5)))
    }
}

/// One run's row of the grid, as HTML, for `RunRow`: the run's id, then a cell for each task of
/// the pipedef as it is now. A task the run predates shows an empty cell. In a stage of `dense`
/// (by stage), whose tasks run together with no gaps, tasks alike side by side are one cell across
/// their columns, which a pointer points at the one under it (`RunRow`): as an element each,
/// SQLite's 76,000 cells took 100 ms to paint. Elsewhere each task is a cell of its own, which
/// lights up alone. Built as text and handed over in one piece, which a browser takes in far
/// quicker than a node at a time.
pub fn run_row(pipeline: &Pipeline, run: &Run, dense: &[bool]) -> String {
    use std::fmt::Write;
    // By (stage, task): a stage can have thousands of tasks, too many to search for each cell.
    let task_runs: HashMap<(&str, &str), &TaskRun> = (run.stages.iter())
        .flat_map(|s| (s.tasks.iter()).map(move |t| ((s.name.as_str(), t.name.as_str()), t)))
        .collect();
    // Writing to a String cannot fail, so the results of write! are ignored.
    let mut row = format!(
        r#"<div class="run {}" role="rowheader""#,
        run.state.as_str()
    );
    if let Some(commit) = &run.commit {
        row.push_str(r#" title=""#);
        escape(&mut row, &commit.label());
        row.push('"');
    }
    let mut href = String::new();
    escape(&mut href, &run_href(run));
    let id = short_id(run.id);
    let _ = write!(row, r#"><a href="{href}">{id}</a></div>"#);
    let mut failed = vec![];
    for (s, stage) in pipeline.stages.iter().enumerate() {
        let stage_runs: Vec<Option<&TaskRun>> = (stage.tasks.iter())
            .map(|task| {
                task_runs
                    .get(&(stage.name.as_str(), task.name.as_str()))
                    .copied()
            })
            .collect();
        for task_run in stage_runs.iter().flatten() {
            if task_run.state == TaskState::Fail {
                failed.push(format!("{}.{}", stage.name, task_run.name));
            }
        }
        // On a phone a stage's tasks are too narrow to tell apart: one cell stands for them all,
        // the task most in need of a look (see style.css), then one that has not run. The first of
        // its kind, so it always starts a cell of tasks alike.
        let most = (stage_runs.iter().enumerate())
            .min_by_key(|(_, task_run)| (task_run.is_none(), task_run.map(|t| t.state)))
            .map(|(t, _)| t);
        // A link cannot be a table's cell (ARIA), so the stage's sit in one that makes no box.
        let n = stage.tasks.len();
        let dense = dense.get(s).copied().unwrap_or(false);
        let class = if dense { r#" class="dense""# } else { "" };
        let _ = write!(row, r#"<span role="cell"{class} aria-colspan="{n}">"#);
        let looks = |task_run: Option<&TaskRun>| {
            task_run.map(|t| (state_name(t), t.carried_from.is_some()))
        };
        let mut t = 0;
        for alike in stage_runs.chunk_by(|a, b| dense && looks(*a) == looks(*b)) {
            let task_run = alike.first().copied().flatten();
            let state = task_run.map_or("", |task_run| task_run.state.as_str());
            let carried = match task_run.is_some_and(|task_run| task_run.carried_from.is_some()) {
                true => " carried",
                false => "",
            };
            let first = if t == 0 { " first" } else { "" };
            let most = if most == Some(t) { " most" } else { "" };
            let span = alike.len();
            let mut attributes = format!(r#"class="cell {state}{carried}{first}{most}""#);
            if span > 1 {
                let _ = write!(attributes, r#" style="--span: {span}""#);
            }
            // A skipped task never ran: it has no page worth opening.
            match task_run.and_then(cell_link) {
                None => {
                    let _ = write!(row, "<span {attributes}></span>");
                }
                Some((href, title)) => {
                    let _ = write!(row, "<a {attributes}");
                    // Which of them the pointer is on, it tells the link.
                    if span > 1 {
                        let _ = write!(row, r#" data-stage="{s}" data-task="{t}""#);
                    }
                    let _ = write!(row, r#" href="{href}" title=""#);
                    escape(&mut row, &title);
                    row.push_str(r#"" draggable="false"></a>"#);
                }
            }
            t += span;
        }
        row.push_str("</span>");
    }
    let worst = task_runs
        .values()
        .map(|t| t.state)
        .min()
        .map_or("", TaskState::as_str);
    let _ = write!(
        row,
        r#"<div class="whole" role="cell" hidden><a class="cell {worst}" href="{href}" aria-label="{id} {worst}" draggable="false"></a></div>"#
    );
    // Under the cells, for where they cannot show their names (see style.css).
    if !failed.is_empty() {
        row.push_str(r#"<div class="failed" role="cell">"#);
        escape(&mut row, &failed.join(", "));
        row.push_str("</div>");
    }
    row
}

/// Where a task's cell leads and what it says when pointed at, for a task that has a page: a
/// skipped one never ran. The cell names its task, which a dense stage's header hides. A running
/// task's time would go stale in a tooltip, so only a finished one says it.
pub fn cell_link(task_run: &TaskRun) -> Option<(String, String)> {
    let state = state_name(task_run);
    if state == "skipped" {
        return None;
    }
    let mut title = format!("{}: {state}", task_run.name);
    if let (true, Some(ms)) = (task_run.state.is_over(), task_run.runtime(0)) {
        title += &format!(" in {}", duration(ms));
    }
    if task_run.carried_from.is_some() {
        title += ", carried over";
    }
    Some((format!("/task/{}", task_run.id), title))
}

/// Appends `text` to `html` as it can stand there, in an attribute or between tags.
fn escape(html: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => html.push_str("&amp;"),
            '<' => html.push_str("&lt;"),
            '>' => html.push_str("&gt;"),
            '"' => html.push_str("&quot;"),
            c => html.push(c),
        }
    }
}

/// A run in the header's path. On its own page that is the whole path: the tab names its pipeline,
/// as on the grid.
pub fn run_crumb(run: &Run) -> Html {
    html! { <span class="run"><a href={run_href(run)}>{ short_id(run.id) }</a></span> }
}

/// What a run tested, a fact about it rather than a step of the path.
pub fn commit(run: &Run) -> Html {
    html! { if let Some(c) = &run.commit { <span class="commit">{ c.label() }</span> } }
}

/// Cancels all of a running run: `cancel` gets the run's id.
pub fn cancel_button(run: &Run, cancel: &Callback<String>) -> Html {
    let id = run.id.to_string();
    html! { <button onclick={cancel.reform(move |_| id.clone())}>{ "Cancel Run" }</button> }
}

/// The path to a task. Its state shows unless it passed, the usual end.
pub fn task_crumbs(snapshot: &TaskSnapshot) -> Html {
    let state = state_name(&snapshot.task);
    html! {
        <>
            <a href={format!("/pipeline/{}", snapshot.run.pipeline)}>{ &snapshot.run.pipeline }</a>
            { run_crumb(&snapshot.run) }
            <span>{ &snapshot.stage }</span>
            <span>
                { &snapshot.task.name }
                if state != "pass" {
                    <span class={classes!("state", state)}>{ state }</span>
                }
            </span>
        </>
    }
}

/// Where a run's results are: on its pipeline's page, in place of the grid.
fn run_href(run: &Run) -> String {
    format!("/pipeline/{}?run={}", run.pipeline, run.id)
}

/// What the tasks of a run came to: how many of them passed, failed and so on, how many tests they
/// ran and how long the run took, beside the same of the run `before` it, then every task, failures
/// first and the slowest next. A task that failed without failing a test errored: it crashed, timed
/// out, or never said what its tests did.
/// Cancel Run heads a running run's: the header has no room for it at 320px.
pub fn results(run: &Run, before: Option<&Run>, cancel: &Callback<String>, views: Html) -> Html {
    let outcome = |task: &TaskRun| match (task.state, task.tests) {
        (TaskState::Fail, Some(tests)) if tests.failed > 0 => "failed",
        (TaskState::Fail, _) => "errored",
        (TaskState::Pass, _) => "passed",
        _ => state_name(task),
    };
    let took = |task: &TaskRun| task.state.is_over().then(|| task.runtime(0)).flatten();
    let mut tasks: Vec<_> = (run.stages.iter())
        .flat_map(|stage| stage.tasks.iter().map(|task| (stage.name.as_str(), task)))
        .collect();
    // Fails first, those that failed a test before those that errored, then the slowest first.
    tasks.sort_by_key(|(_, t)| (t.state, outcome(t) == "errored", std::cmp::Reverse(took(t))));
    let of = |o: &str| tasks.iter().filter(|(_, task)| outcome(task) == o).count();
    // Passed tasks lead, as how far the run got; the rest say what needs a look.
    let others = ["failed", "errored", "running", "pending", "cancelled", "skipped"].map(|o| {
        html! { if of(o) > 0 { <span class={classes!("state", o)}>{ format!("{} {o}", count(of(o) as u64)) }</span> } }
    });
    let previous = before.map(|before| {
        let lead = html! {
            <span>{ "Previous run " }<a href={run_href(before)}>{ short_id(before.id) }</a></span>
        };
        html! { <p class="totals previous">{ totals(before, lead, html! {}) }</p> }
    });
    let rows = tasks.iter().map(|(stage, task)| {
        html! {
            <tr>
                <td><span class={classes!("state", outcome(task))}>{ outcome(task) }</span></td>
                <td>{ *stage }</td>
                <td><a href={format!("/task/{}", task.id)}>{ &task.name }</a></td>
                <td class="number" data-label="took">{ for took(task).map(duration) }</td>
                <td class="number" data-label="tests">{ for task.tests.map(|t| count(t.total)) }</td>
                <td class="number" data-label="failed">{ for task.tests.map(|t| count(t.failed)) }</td>
            </tr>
        }
    });
    html! {
        <>
            if run.state == RunState::Running {
                <div class="add">{ cancel_button(run, cancel) }</div>
            }
            <p class="totals">{ totals(run, html! {}, html! { { for others } }) }</p>
            { for previous }
            { views }
            <table class="results">
                { head(&["", "Stage", "Task", "Took", "Tests", "Failed"]) }
                <tbody>{ for rows }</tbody>
            </table>
        </>
    }
}

/// What a run came to: `lead`, whether it was cancelled, how many of its tasks passed, `others`, how
/// many of the tests they ran failed and, once it is over, how long it took ("took 4m 59s"): from
/// the first of its tasks starting to the last ending. Tasks a restart carried over ran before the
/// run did.
fn totals(run: &Run, lead: Html, others: Html) -> Html {
    // A cancel cuts the tasks running short. With none running, it leaves a failed run with no
    // failed task, which a failure always has.
    let cancelled = run.state == RunState::Fail
        && (run.tasks().any(|task| state_name(task) == "cancelled")
            || run.tasks().all(|task| task.state != TaskState::Fail));
    let passed = run.tasks().filter(|task| task.state == TaskState::Pass);
    let tests = run.tasks().filter_map(|task| task.tests);
    let (failed, total) = tests.fold((0, 0), |(f, t), tests| (f + tests.failed, t + tests.total));
    let ran = || run.tasks().filter(|task| task.carried_from.is_none());
    let started = ran().filter_map(|task| task.started).min();
    let ended = ran().filter_map(|task| task.ended).max();
    let took = started
        .zip(ended)
        .filter(|_| run.state != RunState::Running);
    html! {
        <>
            { lead }
            if cancelled {
                <span class="state run-cancelled">{ "run cancelled" }</span>
            }
            { tally(passed.count() as u64, run.tasks().count() as u64, "task", "passed") }
            { others }
            { tally(failed, total, "test", "failed") }
            if let Some((started, ended)) = took {
                <span>{ "took " }{ duration(ended.saturating_sub(started)) }</span>
            }
        </>
    }
}

/// A task's state in words: one a cancel cut short started, so it was cancelled, not skipped.
fn state_name(task: &TaskRun) -> &'static str {
    match task.state {
        TaskState::Skipped if task.started.is_some() => "cancelled",
        state => state.as_str(),
    }
}

/// What one of the pipedef's views shows of a run (views_json in the library): a Plotly figure,
/// an HTML artifact, or why it could not draw.
#[derive(serde::Deserialize)]
pub struct View {
    pub name: String,
    pub wide: bool,
    pub figure: Option<serde_json::Value>,
    pub page: Option<String>,
    pub error: Option<String>,
}

/// The views of a run, above its tasks. Drawing a figure takes a component: `figure` makes one.
pub fn views(views: &[View], figure: impl Fn(&serde_json::Value) -> Html) -> Html {
    if views.is_empty() {
        return html! {};
    }
    let shown = |view: &View| match (&view.error, &view.figure, &view.page) {
        (Some(error), ..) => notice(error),
        (_, Some(drawn), _) => figure(drawn),
        (_, _, Some(page)) => {
            html! { <iframe src={page.clone()} sandbox="allow-scripts" title={view.name.clone()}></iframe> }
        }
        _ => html! {},
    };
    html! {
        <section class="views">
            { for views.iter().map(|view| html! {
                <figure class={classes!("view", view.wide.then_some("wide"))}>
                    <figcaption>{ view.name.replace('_', " ") }</figcaption>
                    { shown(view) }
                </figure>
            }) }
        </section>
    }
}

/// A table's head: a column of each name.
fn head(names: &[&str]) -> Html {
    html! { <thead><tr>{ for names.iter().map(|name| html! { <th>{ *name }</th> }) }</tr></thead> }
}

/// "2 of 6 tasks passed", "0 of 1 test failed". None at all shows nothing: "0 tests" says nothing.
fn tally(part: u64, total: u64, noun: &str, verb: &str) -> Html {
    let s = if total == 1 { "" } else { "s" };
    html! { if total > 0 { <span>{ format!("{} of {} {noun}{s} {verb}", count(part), count(total)) }</span> } }
}

/// "1,031,284": a count, for people to read.
fn count(n: u64) -> String {
    let digits = n.to_string();
    let groups: Vec<_> = (digits.as_bytes().rchunks(3).rev())
        .map(String::from_utf8_lossy)
        .collect();
    groups.join(",")
}

/// Where and how long the task ran (so far, by `now`). Nothing before it has started.
pub fn task_facts(worker: Option<&str>, task: &TaskRun, now: u64) -> Html {
    html! {
        <>
            if let Some(worker) = worker {
                <span class="worker">{ "on " }{ worker.split_once("://").map_or(worker, |(_, host)| host) }</span>
            }
            if let Some(ms) = task.runtime(now) {
                <span class="runtime">{ duration(ms) }</span>
            }
        </>
    }
}

/// The restart buttons for task `task` of `run` in `stage`, from the task page, under one label.
/// Each restarts that much of the run, and every stage after it: `restart` gets the request's path.
/// A failed task's own is the one to press. A stage after one that failed never ran, so there is
/// nothing to restart from it: only the whole run.
pub fn restart_buttons(run: &Run, stage: &str, task: &TaskRun, restart: &Callback<String>) -> Html {
    let whole = format!("/api/restart/{}", run.id);
    let from_stage = format!("{whole}/{stage}");
    let button = |url: String, label: &str, primary: bool| {
        let onclick = restart.reform(move |_| url.clone());
        html! { <button class={classes!(primary.then_some("primary"))} {onclick}>{ label }</button> }
    };
    let mut before = run.stages.iter().take_while(|s| s.name != stage);
    let ran = before.all(|s| s.tasks.iter().all(|t| t.state == TaskState::Pass));
    html! {
        <span class="restart" role="group" aria-label="Restart">
            { "Restart" }
            if ran {
                { button(format!("{from_stage}/{}", task.name), "Task", task.state == TaskState::Fail) }
                { button(from_stage, "Stage", false) }
            }
            { button(whole, "Run", false) }
        </span>
    }
}

/// For a task a restart carried over: where its result, log and artifacts come from.
pub fn carried(snapshot: &TaskSnapshot) -> Html {
    let (Some(task), Some(run)) = (snapshot.task.carried_from, snapshot.carried_from) else {
        return html! {};
    };
    html! {
        <p class="note">
            { "Carried over from run " }<a href={format!("/task/{task}")}>{ short_id(run) }</a>
            { "." }
        </p>
    }
}

/// Why a task's log or artifacts are gone, once retention deleted them. A task that never started
/// had no log to delete.
pub fn retention_note(snapshot: &TaskSnapshot) -> Html {
    let log = snapshot.log_deleted.is_some() && snapshot.task.started.is_some();
    let what = match (log, snapshot.artifacts_deleted.is_some()) {
        (true, true) => "log and artifacts",
        (true, false) => "log",
        (false, true) => "artifacts",
        (false, false) => return html! {},
    };
    html! {
        <p class="note">
            { format!("Retention deleted this task's {what}. ") }
            <a href="/settings">{ "Settings" }</a>{ " say how long they are kept." }
        </p>
    }
}

/// The settings form. Empty means forever.
pub fn settings(
    settings: &Settings,
    artifacts: &NodeRef,
    logs: &NodeRef,
    onsubmit: Callback<SubmitEvent>,
) -> Html {
    let field = |what: &str, input: &NodeRef, days: Option<u32>| {
        html! {
            <label>
                { format!("Keep {what} for ") }
                <input ref={input} type="number" min="1" max="36500" placeholder="forever" value={days.map(|d| d.to_string()).unwrap_or_default()} />
                { " days" }
            </label>
        }
    };
    html! {
        <form class="settings" {onsubmit}>
            { field("artifacts", artifacts, settings.artifact_days) }
            { field("logs", logs, settings.log_days) }
            <p class="hint">
                { "Counted from when each task ends." }
            </p>
            <button class="primary" type="submit">{ "Save" }</button>
        </form>
    }
}

/// The header's last icons: Secrets, for anyone logged in and for logged out while it is admin (a
/// boss nobody locked down), then the person: a link to log in when logged out, else the button
/// that opens their `menu`.
pub fn account(me: &Me) -> Html {
    let person = html! { <><circle cx="12" cy="8" r="3.5" /><path d="M5 20c1.3-3.3 3.7-5 7-5s5.7 1.7 7 5" /></> };
    let lock = html! { <><rect x="5.5" y="10.5" width="13" height="9" /><path d="M8.5 10.5v-3a3.5 3.5 0 0 1 7 0v3" /></> };
    let secrets =
        (me.logged_in || me.role == Role::Admin).then(|| icon("Secrets", Some("/secrets"), lock));
    let person = match me.logged_in {
        true => icon(&format!("Account, {}", me.name), None, person),
        false => icon("Log In", Some("/login"), person),
    };
    html! {
        <>
            { secrets }
            { person }
        </>
    }
}

/// Who is logged in, with a way out: the popover the account icon opens. One for every page, since
/// pages stay in the document, hidden, once left.
pub fn menu(me: &Me, logout: Callback<MouseEvent>, passkey: Callback<MouseEvent>) -> Html {
    if !me.logged_in {
        return html! {};
    }
    html! {
        <span id="account" class="menu" popover="auto">
            <span class="me">{ &me.name }</span>
            <button class="small" onclick={passkey}>{ "Add Passkey" }</button>
            <button class="small" onclick={logout}>{ "Log Out" }</button>
        </span>
    }
}

/// One row per user, logged out first, with a column per way of logging in. `change` gets a user's
/// id and its new role; `password`, `token`, `certificate`, `passkey` and `remove` a user's id;
/// `revoke` a certificate's or passkey's.
pub struct UserActions {
    pub change: Callback<(i64, Role)>,
    pub password: Callback<i64>,
    pub token: Callback<i64>,
    pub certificate: Callback<i64>,
    pub passkey: Callback<i64>,
    pub revoke: Callback<i64>,
    pub remove: Callback<i64>,
}

pub fn users(users: &[User], loads: u32, actions: &UserActions) -> Html {
    // Each with its label, and when it expires if it does.
    let credential = |id: i64, label: &str, title: Option<String>| {
        html! {
            <span class="cert" {title}>
                { label }
                <button class="small" onclick={actions.revoke.reform(move |_| id)}>{ "Revoke" }</button>
            </span>
        }
    };
    html! {
        <table class="users">
            { head(&["User", "Role", "Password", "Certificate", "Passkey", "API Tokens", ""]) }
            <tbody>
                { for users.iter().map(|u| {
                    let id = u.id;
                    let onchange = actions.change.reform(move |e: yew::Event| {
                        let value = e.target_unchecked_into::<web_sys::HtmlSelectElement>().value();
                        (id, Role::parse(&value).unwrap_or(Role::None))
                    });
                    let button = |act: &Callback<i64>, label: &'static str| html! {
                        <button class="small" onclick={act.reform(move |_| id)}>{ label }</button>
                    };
                    let buttons = (u.id != 0).then(|| html! {
                        <>
                            { button(&actions.password, "Set Password") }
                            { button(&actions.token, "New Token") }
                            if u.certs.len() < MOST_CERTIFICATES {
                                { button(&actions.certificate, "New Certificate") }
                            }
                            if u.keys.len() < MOST_PASSKEYS {
                                { button(&actions.passkey, "New Passkey") }
                            }
                            { button(&actions.remove, "Remove") }
                        </>
                    });
                    html! {
                        <tr>
                            <td class="name">{ &u.name }</td>
                            <td data-label="role">
                                <select key={loads} {onchange}>
                                    { for [Role::None, Role::Read, Role::Write, Role::Admin].map(|r| html! {
                                        <option value={r.as_str()} selected={r == u.role}>{ r.as_str() }</option>
                                    }) }
                                </select>
                            </td>
                            if u.id == 0 {
                                <td colspan="4" class="hint">{ "Anyone who has not logged in" }</td>
                            } else {
                                <td data-label="password">{ if u.passwords > 0 { "set" } else { "-" } }</td>
                                <td data-label="certificate">if u.certs.is_empty() { { "-" } }{ for u.certs.iter().map(|c| credential(c.id, &c.label, Some(format!("expires {}", c.expires)))) }</td>
                                <td data-label="passkey">if u.keys.is_empty() { { "-" } }{ for u.keys.iter().map(|k| credential(k.id, &k.label, None)) }</td>
                                <td data-label="api tokens">{ match u.tokens { 0 => "-".to_string(), n => n.to_string() } }</td>
                            }
                            <td class="actions">{ for buttons }</td>
                        </tr>
                    }
                }) }
            </tbody>
        </table>
    }
}

/// One row per secret, by name: its value is the boss's and the tasks' alone. `remove` gets a
/// secret's name. Laid out as the users table is, with no head: the page says what they are.
pub fn secrets(names: &[String], remove: &Callback<String>) -> Html {
    html! {
        <table class="users secrets">
            <tbody>
                { for names.iter().map(|name| {
                    let named = name.clone();
                    html! {
                        <tr>
                            <td><code>{ name }</code></td>
                            <td class="actions"><button class="small" onclick={remove.reform(move |_| named.clone())}>{ "Remove" }</button></td>
                        </tr>
                    }
                }) }
            </tbody>
        </table>
    }
}

/// Whether the boss speaks HTTPS, which `--cert` and `--key` decide when it starts, so the page only
/// says so. A certificate that expires within 30 days says that too: renewing it takes someone with
/// the site's certificate authority, and a restart.
pub fn https(https: Option<&Https>) -> Html {
    html! {
        <section class="https">
            <h2>{ "HTTPS" }</h2>
            if let Some(https) = https {
                <p>{ format!("On, with a certificate for {}, expiring {}.", https.names.join(", "), https.expires) }</p>
                if https.days_left < 30 {
                    { notice(&format!(
                        "The certificate expires in {} day{}. Restart the boss with a new one before then.",
                        https.days_left,
                        if https.days_left == 1 { "" } else { "s" }
                    )) }
                }
            } else {
                <p>{ "Off. Start the boss with --cert and --key to turn it on." }</p>
            }
        </section>
    }
}

/// A pop-up window over the page, headed `title`.
pub fn window(title: &str, body: Html) -> Html {
    html! {
        <div class="backdrop">
            <div class="window" role="dialog">
                <h2>{ title }</h2>
                { body }
            </div>
        </div>
    }
}

/// Asks before forgetting worker `url`.
pub fn forget_window(
    url: &str,
    cancel: Callback<MouseEvent>,
    forget: Callback<MouseEvent>,
) -> Html {
    let body = html! {
        <>
            <p>{ format!("{url} stops getting tasks. A pipedef that names it will add it back.") }</p>
            <div class="buttons">
                <button onclick={cancel}>{ "Cancel" }</button>
                <button class="primary" onclick={forget}>{ "Forget" }</button>
            </div>
        </>
    };
    window("Forget Worker?", body)
}

/// Asks before updating worker `url`.
pub fn update_window(
    url: &str,
    cancel: Callback<MouseEvent>,
    update: Callback<MouseEvent>,
) -> Html {
    let body = html! {
        <>
            <p>{ format!(
                "{url} gets this boss's bettertest binary once its running tasks end, then reboots \
                 its machine."
            ) }</p>
            <div class="buttons">
                <button onclick={cancel}>{ "Cancel" }</button>
                <button class="primary" onclick={update}>{ "Update & Reboot" }</button>
            </div>
        </>
    };
    window("Update and Reboot Worker?", body)
}

/// Links to the files and directories the task published, served at `files`. Nothing at all when
/// there are none.
pub fn artifacts(files: &str, artifacts: &[Artifact]) -> Html {
    if artifacts.is_empty() {
        return html! {};
    }
    html! {
        <nav class="artifacts">
            { for artifacts.iter().map(|a| html! {
                <a href={format!("{files}/{}", a.name)}>
                    { &a.name }<span class="size">{ size(a.size) }</span>
                </a>
            }) }
        </nav>
    }
}

/// The trace of the test playwright() chose, `trace` in the report a task kept, its files served
/// at `files`, in the trace viewer the report carries. A test with no trace ('') shows the report.
pub fn playwright_trace(files: &str, trace: &str) -> Html {
    let report = format!("{files}/{PLAYWRIGHT_REPORT}");
    let src = match trace {
        "" => format!("{report}/"),
        trace => format!("{report}/trace/index.html?trace={report}/{trace}"),
    };
    html! {
        // Its own origin, so the frame may run as one, service worker and all.
        <iframe class="playwright" {src} title="Playwright trace"
            sandbox="allow-scripts allow-same-origin allow-downloads"></iframe>
    }
}

/// One row per worker the boss knows, connected or not, with what runs on it now. `now` is the
/// boss's clock, for how long each has been up or down.
/// `sweep` and `update` are for an admin, the one who may sweep or update a worker: None shows no
/// Sweep or Update and Reboot button.
/// Every row keeps to one line, whatever its cells hold: what does not fit ends in an ellipsis.
pub fn workers(
    workers: &[Worker],
    now: u64,
    forget: &Callback<String>,
    sweep: Option<&Callback<String>>,
    update: Option<&Callback<String>>,
) -> Html {
    if workers.is_empty() {
        return html! {
            <p class="empty">{ "No workers yet. A pipedef that names one adds it." }</p>
        };
    }
    // A class a column, for its width (style.css), which a phone narrows to nothing for some.
    let columns = [
        "worker", "address", "arch", "labels", "version", "busy", "memory", "disk", "since",
        "tasks", "buttons",
    ];
    html! {
        <table class="workers">
            <colgroup>{ for columns.iter().map(|class| html! { <col class={*class} /> }) }</colgroup>
            <thead>
                <tr>
                    { column("Worker", SERVER) }
                    { column("IP", ETHERNET) }
                    { column("Arch", CHIP) }
                    { column("Labels", TAG) }
                    { column("Version", CODE) }
                    { column("Busy", GAUGE) }
                    { column("Memory", RAM) }
                    { column("Disk", DRIVE) }
                    <th aria-label="Uptime"></th>
                    { column("Running", PLAY) }
                    <th></th>
                </tr>
            </thead>
            <tbody>
                { for workers.iter().map(|w| worker_row(w, now, forget, sweep, update)) }
            </tbody>
        </table>
    }
}

// The workers table's icons. OpenBridge's own (@oicl/openbridge-webcomponents 2.1.1), as it draws
// them: a rack server, an ethernet port, code, a gauge, play and a bin.
const SERVER: &str = "M7.5 5.4998C7.08333 5.4998 6.72917 5.64563 6.4375 5.9373C6.14583 6.22897 6 6.58314 6 6.9998C6 7.41647 6.14583 7.77064 6.4375 8.0623C6.72917 8.35397 7.08333 8.4998 7.5 8.4998C7.91667 8.4998 8.27083 8.35397 8.5625 8.0623C8.85417 7.77064 9 7.41647 9 6.9998C9 6.58314 8.85417 6.22897 8.5625 5.9373C8.27083 5.64563 7.91667 5.4998 7.5 5.4998ZM7.5 15.4998C7.08333 15.4998 6.72917 15.6456 6.4375 15.9373C6.14583 16.229 6 16.5831 6 16.9998C6 17.4165 6.14583 17.7706 6.4375 18.0623C6.72917 18.354 7.08333 18.4998 7.5 18.4998C7.91667 18.4998 8.27083 18.354 8.5625 18.0623C8.85417 17.7706 9 17.4165 9 16.9998C9 16.5831 8.85417 16.229 8.5625 15.9373C8.27083 15.6456 7.91667 15.4998 7.5 15.4998ZM4 2.4998H20C20.2833 2.4998 20.5208 2.59563 20.7125 2.7873C20.9042 2.97897 21 3.21647 21 3.4998V10.4998C21 10.7831 20.9042 11.0206 20.7125 11.2123C20.5208 11.404 20.2833 11.4998 20 11.4998H4C3.71667 11.4998 3.47917 11.404 3.2875 11.2123C3.09583 11.0206 3 10.7831 3 10.4998V3.4998C3 3.21647 3.09583 2.97897 3.2875 2.7873C3.47917 2.59563 3.71667 2.4998 4 2.4998ZM5 4.4998V9.4998H19V4.4998H5ZM4 12.4998H20C20.2833 12.4998 20.5208 12.5956 20.7125 12.7873C20.9042 12.979 21 13.2165 21 13.4998V20.4998C21 20.7831 20.9042 21.0206 20.7125 21.2123C20.5208 21.404 20.2833 21.4998 20 21.4998H4C3.71667 21.4998 3.47917 21.404 3.2875 21.2123C3.09583 21.0206 3 20.7831 3 20.4998V13.4998C3 13.2165 3.09583 12.979 3.2875 12.7873C3.47917 12.5956 3.71667 12.4998 4 12.4998ZM5 14.4998V19.4998H19V14.4998H5Z";
const ETHERNET: &str = "M17 18L15.6 16.6L20.15 12L15.6 7.4L17 6L23 12L17 18ZM7 18L1 12L7 6L8.4 7.4L3.85 12L8.4 16.6L7 18ZM8 13C7.71667 13 7.47917 12.9042 7.2875 12.7125C7.09583 12.5208 7 12.2833 7 12C7 11.7167 7.09583 11.4792 7.2875 11.2875C7.47917 11.0958 7.71667 11 8 11C8.28333 11 8.52083 11.0958 8.7125 11.2875C8.90417 11.4792 9 11.7167 9 12C9 12.2833 8.90417 12.5208 8.7125 12.7125C8.52083 12.9042 8.28333 13 8 13ZM12 13C11.7167 13 11.4792 12.9042 11.2875 12.7125C11.0958 12.5208 11 12.2833 11 12C11 11.7167 11.0958 11.4792 11.2875 11.2875C11.4792 11.0958 11.7167 11 12 11C12.2833 11 12.5208 11.0958 12.7125 11.2875C12.9042 11.4792 13 11.7167 13 12C13 12.2833 12.9042 12.5208 12.7125 12.7125C12.5208 12.9042 12.2833 13 12 13ZM16 13C15.7167 13 15.4792 12.9042 15.2875 12.7125C15.0958 12.5208 15 12.2833 15 12C15 11.7167 15.0958 11.4792 15.2875 11.2875C15.4792 11.0958 15.7167 11 16 11C16.2833 11 16.5208 11.0958 16.7125 11.2875C16.9042 11.4792 17 11.7167 17 12C17 12.2833 16.9042 12.5208 16.7125 12.7125C16.5208 12.9042 16.2833 13 16 13Z";
const CODE: &str = "M8 18L2 12L8 6L9.425 7.425L4.825 12.025L9.4 16.6L8 18ZM16 18L14.575 16.575L19.175 11.975L14.6 7.4L16 6L22 12L16 18Z";
const GAUGE: &str = "M12 6C7.58172 6 4 9.58172 4 14C4 15.4597 4.38939 16.8247 5.0704 18.001H18.9296C19.6106 16.8247 20 15.4597 20 14C20 12.5344 19.6059 11.1608 18.9179 9.97954C19.3078 9.36537 19.7118 8.72919 20.0944 8.1267C21.293 9.77579 22 11.8053 22 14C22 14.0041 22 14.0081 22 14.0122C22 14.0163 22 14.0203 22 14.0244C22 16.2647 21.2633 18.3329 20.019 20H20.0007L20 20.001H4L3.99927 20H3.98099C2.73667 18.3329 2 16.2647 2 14.0244C2 14.0198 2 14.0153 2.00001 14.0107C2 14.0071 2 14.0036 2 14C2 8.47715 6.47715 4 12 4C14.196 4 16.2266 4.70783 17.8762 5.90778C17.2669 6.29419 16.6384 6.69276 16.0225 7.08332C14.8407 6.39456 13.4664 6 12 6ZM13.4136 15.4141C12.6326 16.1952 11.3662 16.1952 10.5852 15.4141C9.80413 14.6331 9.80413 13.3668 10.5852 12.5857C11.1969 11.974 16.0551 8.85071 18.133 7.52507C18.3579 7.38163 18.6177 7.64147 18.4743 7.86632C17.1486 9.94426 14.0253 14.8024 13.4136 15.4141Z";
const PLAY: &str = "M8 19.5V4.5L20 12L8 19.5Z";
const BIN: &str = "M7 21C6.45 21 5.97917 20.8042 5.5875 20.4125C5.19583 20.0208 5 19.55 5 19V6H4C3.44772 6 3 5.55228 3 5C3 4.44772 3.44772 4 4 4H9V3.5C9 2.94772 9.44772 2.5 10 2.5H14C14.5523 2.5 15 2.94772 15 3.5V4H20C20.5523 4 21 4.44772 21 5C21 5.55228 20.5523 6 20 6H19V19C19 19.55 18.8042 20.0208 18.4125 20.4125C18.0208 20.8042 17.55 21 17 21H7ZM17 6H7V19H17V6ZM9 10C9 9.44772 9.44772 9 10 9C10.5523 9 11 9.44772 11 10V16C11 16.5523 10.5523 17 10 17C9.44772 17 9 16.5523 9 16V10ZM13 10C13 9.44772 13.4477 9 14 9C14.5523 9 15 9.44772 15 10V16C15 16.5523 14.5523 17 14 17C13.4477 17 13 16.5523 13 16V10Z";
// OpenBridge has no chip, tag, memory stick, broom or update: these are drawn in its manner,
// filled shapes with 2px edges, so they sit beside its own. DRIVE, a hard drive with its platter
// and head showing, is drawn that way too: OpenBridge has none like it.
const CHIP: &str = "M6 5h12a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1Zm1 2v10h10V7H7Zm2 2h6v6H9V9ZM8 2h2v3H8V2Zm3 0h2v3h-2V2Zm3 0h2v3h-2V2ZM8 19h2v3H8v-3Zm3 0h2v3h-2v-3Zm3 0h2v3h-2v-3ZM2 8h3v2H2V8Zm0 3h3v2H2v-2Zm0 3h3v2H2v-2Zm17-6h3v2h-3V8Zm0 3h3v2h-3v-2Zm0 3h3v2h-3v-2Z";
const TAG: &str = "M8 5h12a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H8l-6-7 6-7Zm.92 2-4.29 5 4.29 5H19V7H8.92ZM9 10.5a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3Z";
const RAM: &str = "M3 6h18a1 1 0 0 1 1 1v9H2V7a1 1 0 0 1 1-1Zm1 2v6h16V8H4Zm2 1.5h3v3H6v-3Zm4.5 0h3v3h-3v-3Zm4.5 0h3v3h-3v-3ZM4 16h2v3H4v-3Zm4 0h2v3H8v-3Zm6 0h2v3h-2v-3Zm4 0h2v3h-2v-3Z";
const DRIVE: &str = "M6 1.5H18A2 2 0 0 1 20 3.5V20.5A2 2 0 0 1 18 22.5H6A2 2 0 0 1 4 20.5V3.5A2 2 0 0 1 6 1.5ZM5 10.2A7 7 0 1 0 19 10.2A7 7 0 1 0 5 10.2ZM6 10.2A6 6 0 1 0 18 10.2A6 6 0 1 0 6 10.2ZM10.4 10.2A1.6 1.6 0 1 0 13.6 10.2A1.6 1.6 0 1 0 10.4 10.2ZM8.98 20.11L11.55 12.9A0.9 0.9 0 0 0 9.99 12.05L5.33 18.12A2.1 2.1 0 1 0 8.98 20.11Z";
const BROOM: &str = "M20 2.6 21.4 4 15.4 10 14 8.6ZM11.8 7.2 16.8 12.2 15.4 13.6 10.4 8.6ZM9.7 9.3 11.1 10.8 5.1 15.3 2.6 12.9ZM11.7 11.3 12.7 12.3 7.9 18.2 5.8 16.1ZM13.2 12.9 14.7 14.3 11.1 21.4 8.7 18.9Z";
// An arrow up into a tray: a new binary going in.
const UPDATE: &str = "M12 3 18 9 16.6 10.4 13 6.8V16H11V6.8L7.4 10.4 6 9ZM4 15H6V19H18V15H20V21H4Z";

/// A 24px icon, `path` filled in the color of the text around it. What it stands for is named by
/// whatever holds it.
fn glyph(path: &'static str) -> Html {
    html! { <svg viewBox="0 0 24 24" aria-hidden="true"><path d={path} /></svg> }
}

/// A column's heading: its icon, named for those who hover over it and for screen readers.
fn column(name: &'static str, path: &'static str) -> Html {
    html! { <th title={name} aria-label={name}>{ glyph(path) }</th> }
}

fn worker_row(
    worker: &Worker,
    now: u64,
    forget: &Callback<String>,
    sweep: Option<&Callback<String>>,
    update: Option<&Callback<String>>,
) -> Html {
    let url = worker.url.clone();
    let onclick = forget.reform(move |_| url.clone());
    let stats = worker.stats.as_ref().filter(|_| worker.info.is_some());
    // An updating worker is about to reboot: nothing more to ask of it, but to forget it.
    let idle = !worker.updating;
    let sweep = sweep
        .filter(|_| idle && stats.is_some_and(|s| s.sweep == SweepState::Idle))
        .map(|sweep| {
            let url = worker.url.clone();
            html! {
                <button class="glyph" title="Sweep" aria-label="Sweep" onclick={sweep.reform(move |_| url.clone())}>
                    { glyph(BROOM) }
                </button>
            }
        });
    let update = update
        .filter(|_| idle && worker.info.is_some())
        .map(|update| {
            let url = worker.url.clone();
            html! {
                <button class="glyph" title="Update and reboot" aria-label="Update and reboot" onclick={update.reform(move |_| url.clone())}>
                    { glyph(UPDATE) }
                </button>
            }
        });
    // Its own name for itself, once it has said it; until then, where the boss reaches it.
    let name = match &worker.info {
        Some(info) if !info.hostname.is_empty() => &info.hostname,
        _ => &worker.url,
    };
    let about = match &worker.info {
        Some(info) => {
            let labels = info.labels.join(", ");
            html! {
                <>
                    <td>{ info.arch.as_str() }</td>
                    <td title={labels.clone()}>{ labels }</td>
                    <td>{ &info.version }</td>
                    <td>{ format!("{}/{}", worker.tasks.len(), info.capacity) }</td>
                    { stats.map_or_else(|| html! { <><td></td><td></td></> }, |s| machine(s, now)) }
                </>
            }
        }
        None => {
            let problem = worker.problem.as_deref().unwrap_or("connecting");
            html! { <td colspan="6" class="problem" title={problem.to_string()}>{ problem }</td> }
        }
    };
    let state = if worker.info.is_some() { "up" } else { "down" };
    let running = (worker.tasks.iter())
        .map(|t| format!("{} {} {}.{}", t.pipeline, short_id(t.run), t.stage, t.task))
        .collect::<Vec<_>>();
    html! {
        <tr class={state}>
            <td class="worker" title={worker.url.clone()}>{ name }</td>
            <td class="address">{ address(&worker.url) }</td>
            { about }
            <td class="since">{ format!("{state} {}", duration(now.saturating_sub(worker.since))) }</td>
            <td class="tasks" title={(!running.is_empty()).then(|| running.join(", "))}>
                { for worker.tasks.iter().zip(&running).map(|(t, text)| html! {
                    <a href={format!("/task/{}", t.id)}>{ text }</a>
                }) }
            </td>
            <td class="buttons">
                if worker.updating { <span class="updating">{ "updating" }</span> }
                { for sweep }
                { for update }
                <button class="glyph" title="Forget" aria-label="Forget" {onclick}>{ glyph(BIN) }</button>
            </td>
        </tr>
    }
}

/// The host of a worker's url, the address the boss reaches it at: `::1` of `http://[::1]:7358`,
/// `ci-1` of `http://ci-1:7358`.
fn address(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => host.split(':').next().unwrap_or(host),
    }
}

/// `available` of `total` free, short: `4.7/7.9 GB`, the unit once when both share it, or
/// `512 MB/4.0 GB` when they do not.
fn free(available: u64, total: u64) -> String {
    let (available, total) = (size(available), size(total));
    match (available.split_once(' '), total.split_once(' ')) {
        (Some((free, unit)), Some((_, same))) if unit == same => format!("{free}/{total}"),
        _ => format!("{available}/{total}"),
    }
}

/// A worker's memory and disk cells: what is free of each, and how its sweeping goes, said short
/// on the row and whole in the disk cell's title.
fn machine(stats: &WorkerStats, now: u64) -> Html {
    let memory = free(stats.memory_available, stats.memory_total);
    let disk = free(stats.disk_available, stats.disk_total);
    let sweep = match (stats.sweep, &stats.swept) {
        (SweepState::Waiting, _) => Some((
            "waiting to sweep".to_string(),
            "sweeping once its runs end".to_string(),
        )),
        (SweepState::Sweeping, _) => Some(("sweeping".to_string(), "sweeping".to_string())),
        (SweepState::Idle, Some(Sweep { at, freed })) => {
            let ago = duration(now.saturating_sub(*at));
            Some((
                format!("swept {ago} ago"),
                format!("swept {ago} ago, {} freed", size(*freed)),
            ))
        }
        (SweepState::Idle, None) => None,
    };
    let full = format!(
        "{} of {} free",
        size(stats.disk_available),
        size(stats.disk_total)
    );
    let title = match &sweep {
        Some((_, whole)) => format!("{full}, {whole}"),
        None => full,
    };
    html! {
        <>
            <td title={format!(
                "{} of {} free",
                size(stats.memory_available),
                size(stats.memory_total),
            )}>
                { memory }
            </td>
            // A low disk's badge first, where cutting the line short never reaches it.
            <td {title}>
                if stats.disk_low() { <><span class="state low">{ "low" }</span>{ " " }</> }
                { disk }
                { for sweep.map(|(short, _)| html! { <>{ " " }<span class="swept">{ short }</span></> }) }
            </td>
        </>
    }
}

/// `x`, 0 or more, to `places` decimals: integers only, which keep the float formatting machinery
/// (11 KB) out of the wasm.
fn decimal(x: f64, places: u32) -> String {
    let scale = 10u64.pow(places);
    let n = (x * scale as f64).round() as u64;
    format!("{}.{:02$}", n / scale, n % scale, places as usize)
}

fn size(bytes: u64) -> String {
    let mut shown = format!("{bytes} B");
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        // 999.95 and up would show as 1000.0.
        if value < 999.95 {
            break;
        }
        value /= 1000.0;
        shown = format!("{} {unit}", decimal(value, 1));
    }
    shown
}

/// A task's log. The first line naming each of `failures`, the tests the task failed, is marked:
/// the page opens there. Each block of lines has a key, its place in the log, so one that comes is
/// added after the others and moves none of them: a reader scrolled up to a failure stays there.
pub fn log(lines: &[LogLine], failures: &[String]) -> Html {
    let mut unseen: Vec<&str> = failures.iter().map(String::as_str).collect();
    html! {
        <pre class="log">
            { for lines.iter().enumerate().map(|(i, l)| html! {
                <div key={i} class={l.stream.as_str()}>{ marked(&l.line, &mut unseen) }</div>
            }) }
        </pre>
    }
}

/// `text`, its first line naming any of `unseen` marked as a failure, as is the first line naming
/// any of those left, and so on. The names it finds are no longer unseen.
fn marked(text: &str, unseen: &mut Vec<&str>) -> Html {
    if !unseen.iter().any(|name| text.contains(name)) {
        return html! { <>{ text }</> };
    }
    let lines: Vec<(bool, &str)> = (text.split('\n'))
        .map(|line| {
            let before = unseen.len();
            unseen.retain(|name| !line.contains(name));
            (unseen.len() < before, line)
        })
        .collect();
    // A marked line is a block (see style.css), which breaks the lines around it. Those between
    // marked lines stay together.
    let pieces = lines.chunk_by(|a, b| !a.0 && !b.0).map(|chunk| match chunk {
        [(true, line)] => html! { <span class="failure">{ *line }</span> },
        _ => html! { <>{ chunk.iter().map(|(_, line)| *line).collect::<Vec<_>>().join("\n") }</> },
    });
    html! { <>{ for pieces }</> }
}

#[cfg(test)]
#[path = "../test/view.rs"]
mod tests;
