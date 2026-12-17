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
                { dense_rule(layout) }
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

/// One run's row of the grid, as HTML, for `RunRow`: the run's id, then a link a stage, whose
/// background draws a cell for each task of the pipedef as it is now: SQLite's 76,000 cells as
/// elements took 100 ms to paint. A task the run predates shows an empty cell. The link opens the
/// task most in need of a look, until a pointer picks the one under it. Nothing here depends on
/// how the names are laid out, so measuring them never draws the rows again.
pub fn run_row(pipeline: &Pipeline, run: &Run) -> String {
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
        let tasks: Vec<(&Task, Option<&TaskRun>)> = (stage.tasks.iter())
            .map(|task| {
                (
                    task,
                    task_runs
                        .get(&(stage.name.as_str(), task.name.as_str()))
                        .copied(),
                )
            })
            .collect();
        for (task, task_run) in &tasks {
            if task_run.is_some_and(|t| t.state == TaskState::Fail) {
                failed.push(format!("{}.{}", stage.name, task.name));
            }
        }
        // What a phone shows of the stage, the first of equals.
        let most = (tasks.iter()).filter_map(|(task, task_run)| Some((*task, (*task_run)?)));
        let most = most.min_by_key(|(_, task_run)| task_run.state);
        let state = most.map_or("", |(_, task_run)| task_run.state.as_str());
        let carried = most.filter(|(_, task_run)| task_run.carried_from.is_some());
        let carried = carried.map_or("", |_| " carried");
        let n = tasks.len();
        let _ = write!(
            row,
            r#"<span role="cell" aria-colspan="{n}"><a class="cell {state}{carried}" data-stage="{s}""#
        );
        if let Some((href, title)) = most.and_then(|(task, task_run)| cell_link(task, task_run)) {
            let _ = write!(row, r#" href="{href}" title=""#);
            escape(&mut row, &title);
            row.push('"');
        }
        let _ = write!(row, r#" style="--tasks: {n}"#);
        // The cells, failures over them, and running tasks over those, which pulse.
        let only = |state, color| {
            move |task_run: Option<&TaskRun>| {
                task_run
                    .filter(|t| t.state == state)
                    .map(|_| (color, false))
            }
        };
        let layers = [
            ("cells", gradient(&tasks, 0.0, fill)),
            (
                "fails",
                gradient(&tasks, FAILED_HALF, only(TaskState::Fail, "var(--fail)")),
            ),
            (
                "live",
                gradient(&tasks, 0.0, only(TaskState::Running, "var(--running)")),
            ),
        ];
        for (name, layer) in layers {
            if let Some(layer) = layer {
                let _ = write!(row, "; --{name}: {layer}");
            }
        }
        row.push_str(r#"" draggable="false"></a></span>"#);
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

/// Half the width a failure is drawn at least, in px, over its neighbours.
pub const FAILED_HALF: f64 = 5.0;

/// Where a task's cell leads and what it says when pointed at, for a task that has a page: a
/// skipped one never ran. The cell names its task, which a dense stage's header hides. A running
/// task's time would go stale in a tooltip, so only a finished one says it.
pub fn cell_link(task: &Task, task_run: &TaskRun) -> Option<(String, String)> {
    let state = state_name(task_run);
    if state == "skipped" {
        return None;
    }
    let mut title = format!("{}: {state}", task.name);
    if let (true, Some(ms)) = (task_run.state.is_over(), task_run.runtime(0)) {
        title += &format!(" in {}", duration(ms));
    }
    if task_run.carried_from.is_some() {
        title += ", carried over";
    }
    Some((format!("/task/{}", task_run.id), title))
}

/// The color of a task's cell, and whether it is carried over, which fades it; a task the run
/// predates is empty. A running task's is drawn over it, pulsing.
fn fill(task_run: Option<&TaskRun>) -> Option<(&'static str, bool)> {
    let Some(task_run) = task_run else {
        return Some(("var(--surface)", false));
    };
    let color = match task_run.state {
        TaskState::Pass => "var(--pass)",
        TaskState::Fail => "var(--fail)",
        TaskState::Running => return None,
        TaskState::Pending => "var(--surface)",
        TaskState::Skipped => "var(--skipped)",
    };
    Some((color, task_run.carried_from.is_some()))
}

/// A gradient across a stage's link that draws the `fill` of each of `tasks`, each run of equal
/// ones as one stretch, at least `half` px either side of its middle; none where nothing shows.
fn gradient(
    tasks: &[(&Task, Option<&TaskRun>)],
    half: f64,
    fill: impl Fn(Option<&TaskRun>) -> Option<(&'static str, bool)>,
) -> Option<String> {
    let fills: Vec<_> = tasks.iter().map(|(_, task_run)| fill(*task_run)).collect();
    let percent = |t: usize| format!("{}%", decimal(100.0 * t as f64 / fills.len() as f64, 3));
    let mut stops = vec![];
    let mut start = 0;
    for same in fills.chunk_by(|a, b| a == b) {
        let end = start + same.len();
        if let Some(Some((color, carried))) = same.first() {
            let color = match carried {
                true => format!("color-mix(in srgb, {color} 55%, transparent)"),
                false => color.to_string(),
            };
            let (mut from, mut to) = (percent(start), percent(end));
            // Drawn wider, it reaches over its neighbours, but not past the link's ends.
            if half > 0.0 {
                let (middle, wide) = (
                    decimal(50.0 * (start + end) as f64 / fills.len() as f64, 3),
                    2.0 * half,
                );
                from = format!("min({from}, clamp(0%, {middle}% - {half}px, 100% - {wide}px))");
                to = format!("max({to}, clamp({wide}px, {middle}% + {half}px, 100%))");
            }
            // Between transparent stops, so nothing blends into it.
            stops.push(format!(
                "transparent {from}, {color} {from} {to}, transparent {to}"
            ));
        }
        start = end;
    }
    let stops = (!stops.is_empty()).then(|| stops.join(", "))?;
    Some(format!("linear-gradient(90deg, {stops})"))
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

/// The rule packing the tasks of each dense stage together in the rows, with no gaps between
/// them (the header's task names carry a `dense` class instead). The rows carry nothing that
/// depends on the layout, so a new layout changes this rule, not the rows.
fn dense_rule(layout: &GridLayout) -> String {
    // Each row's first child is the run's id, so the first stage is child 2.
    let selectors: Vec<String> = (2..)
        .zip(&layout.dense)
        .filter(|(_, dense)| **dense)
        .map(|(child, _)| format!(".grid>div>:nth-child({child})>.cell"))
        .collect();
    if selectors.is_empty() {
        String::new()
    } else {
        format!("{}{{--gap:0px}}", selectors.join(","))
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

/// The header's last icons: for the logged-out user a person, a link to log in; for anyone else
/// Secrets, which are for someone logged in, then the person, the button that opens their `menu`.
pub fn account(me: &Me) -> Html {
    let person = html! { <><circle cx="12" cy="8" r="3.5" /><path d="M5 20c1.3-3.3 3.7-5 7-5s5.7 1.7 7 5" /></> };
    if !me.logged_in {
        return icon("Log In", Some("/login"), person);
    }
    let lock = html! { <><rect x="5.5" y="10.5" width="13" height="9" /><path d="M8.5 10.5v-3a3.5 3.5 0 0 1 7 0v3" /></> };
    html! {
        <>
            { icon("Secrets", Some("/secrets"), lock) }
            { icon(&format!("Account, {}", me.name), None, person) }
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
pub fn workers(workers: &[Worker], now: u64, forget: &Callback<String>) -> Html {
    if workers.is_empty() {
        return html! {
            <p class="empty">{ "No workers yet. A pipedef that names one adds it." }</p>
        };
    }
    html! {
        <table class="workers">
            { head(&["Worker", "Host", "Arch", "Labels", "Version", "Busy", "For", "Running", ""]) }
            <tbody>
                { for workers.iter().map(|w| worker_row(w, now, forget)) }
            </tbody>
        </table>
    }
}

fn worker_row(worker: &Worker, now: u64, forget: &Callback<String>) -> Html {
    let url = worker.url.clone();
    let onclick = forget.reform(move |_| url.clone());
    let about = match &worker.info {
        Some(info) => html! {
            <>
                <td data-label="host">{ &info.hostname }</td>
                <td data-label="arch">{ info.arch.as_str() }</td>
                <td data-label="labels">{ info.labels.join(", ") }</td>
                <td data-label="version">{ &info.version }</td>
                <td data-label="busy">{ format!("{}/{}", worker.tasks.len(), info.capacity) }</td>
            </>
        },
        None => {
            let problem = worker.problem.as_deref().unwrap_or("connecting");
            html! { <td colspan="5" class="problem">{ problem }</td> }
        }
    };
    let state = if worker.info.is_some() { "up" } else { "down" };
    html! {
        <tr class={state}>
            <td class="url">{ &worker.url }</td>
            { about }
            <td class="since">{ format!("{state} {}", duration(now.saturating_sub(worker.since))) }</td>
            <td class="tasks">
                { for worker.tasks.iter().map(|t| html! {
                    <a href={format!("/task/{}", t.id)}>
                        { format!("{} {} {}.{}", t.pipeline, short_id(t.run), t.stage, t.task) }
                    </a>
                }) }
            </td>
            <td><button {onclick}>{ "Forget" }</button></td>
        </tr>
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
