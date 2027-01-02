// Pure view functions: data in, html out. The components in main.rs own state and side effects;
// everything here can be tested by comparing exact html. The one thing held between calls is what
// the workers are called (`worker_name`), which every page shows.

use bettertest_shared::*;
use std::{borrow::Cow, cell::RefCell, collections::BTreeMap};
// Writing to a String cannot fail, so the results of write! are ignored.
use std::fmt::Write;
use uuid::Uuid;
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
    html! { <pre class="notice">{ naming_workers(text).into_owned() }</pre> }
}

/// One tab per pipeline along the bottom, like sheets in a spreadsheet. None, no bar.
pub fn tabs(names: &[String], current: &str) -> Html {
    if names.is_empty() {
        return html! {};
    }
    html! {
        <nav class="tabs">
            { for names.iter().map(|name| {
                let class = if name == current { "tab current" } else { "tab" };
                html! { <a class={class} href={format!("/pipeline/{name}")}>{ name }</a> }
            }) }
        </nav>
    }
}

/// How the grid lays out, measured in the browser: how its task names lie (see `label_layout`), and
/// how wide a run's tasks are, all of them together, which says how they pack (see `packing`).
#[derive(Clone, Default)]
pub struct GridLayout {
    pub names: Tilt,
    pub width: f64,
}

/// The least a pointer may aim at, across and down: a run's row is this tall.
const TARGET: f64 = 24.0;
/// The most rows a packed run tiles its tasks in: 2px tall in a 24px row.
const MOST_ROWS: u32 = 12;
/// The narrowest a tile is drawn: a pixel's column, which a screen still shows. Narrower, columns
/// blur into each other, and a summary says more.
const THINNEST: f64 = 1.0;
/// How a run's tasks show in its row, by how much room they have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Packing {
    /// A cell a task, each 24px or wider, each a link to its task.
    Cells,
    /// One link for them all, to the run's results, its tasks tiles in this many rows (1 to 12),
    /// column by column: the first task at the top left, the second under it.
    Tiles(u32),
    /// One link for them all, too narrow for tiles a pixel wide: a bar of how many are in each
    /// state.
    Summary,
}

/// How a row `width` px wide shows `tasks` tasks: a cell each where each is 24px or wider, or else
/// one link, its tasks tiles in rows of the 24px row's height shared. The most rows whose tiles are
/// no wider than they are tall, so a task's tile is never a wide band, only a square or taller: one
/// row of tiles the row's full height, narrower than 24px, until two rows' tiles would be square,
/// and so on down to twelve rows of tiles 2px tall. Past tiles a pixel wide, a summary. A lone task
/// is its cell, however narrow: that is already the whole row, one rectangle, and links the task
/// itself.
pub fn packing(width: f64, tasks: usize) -> Packing {
    if tasks <= 1 || width / tasks as f64 >= TARGET {
        return Packing::Cells;
    }
    let tile_width = |rows: u32| width / tasks.div_ceil(rows as usize) as f64;
    // More rows than tasks would leave rows empty: a column of them shares the row's height.
    let most = MOST_ROWS.min(u32::try_from(tasks).unwrap_or(MOST_ROWS));
    let rows = (1..=most)
        .rev()
        .find(|&rows| tile_width(rows) <= TARGET / f64::from(rows))
        .unwrap_or(1);
    if tile_width(rows) < THINNEST {
        return Packing::Summary;
    }
    Packing::Tiles(rows)
}

/// How many units tall a column of `tasks` tasks tiled in `rows` rows is: a whole one's
/// tasks are as many units each, and the last column's, fewer than `rows` of them, share it all,
/// so no tile is ever missing at the bottom of the last column.
fn column_height(tasks: usize, rows: usize) -> usize {
    rows * (tasks % rows.max(1)).max(1)
}

/// The rectangles, `[x, y, width, height]`, x in columns and y in `column_height` units, that tasks
/// `from` to `to` (not included) of `tasks` tiled in `rows` rows cover: a column's end,
/// the whole columns, a column's start, and their share of a last column that is not full. At most
/// four, however many tasks, so 1,520 alike are a few rectangles, not 1,520.
fn tiles(from: usize, to: usize, rows: usize, tasks: usize) -> Vec<[usize; 4]> {
    let rows = rows.max(1);
    let to = to.min(tasks);
    // The tasks in whole columns, and how tall each of their tiles is.
    let whole = tasks - tasks % rows;
    let tall = column_height(tasks, rows) / rows;
    let mut rects = vec![];
    let mut at = from;
    while at < to.min(whole) {
        // Column by column: the tasks run top to bottom, then on to the next column.
        let (column, row) = (at / rows, at % rows);
        let left = to.min(whole) - at;
        // From a column's top, every whole column the tasks fill; else down the column they are in.
        let (width, height) = match (row, left / rows) {
            (0, columns @ 1..) => (columns, rows),
            _ => (1, (rows - row).min(left)),
        };
        rects.push([column, row * tall, width, height * tall]);
        at += width * height;
    }
    // The last column's tasks, each `rows` units of it.
    let start = from.max(whole);
    if start < to {
        rects.push([whole / rows, (start - whole) * rows, 1, (to - start) * rows]);
    }
    rects
}

/// How the task names lie.
#[derive(Clone, Copy, Default)]
pub struct Tilt {
    // The sine of the angle the names tilt up by, all the same. 0 is flat. A sine, not an angle:
    // the browser takes its arcsine, so the wasm carries no trigonometry.
    pub sine: f64,
    // The height of the row, in px. 0 leaves it to the browser.
    pub height: f64,
}

/// How names `labels` px long lie, each over its column of the same share of `width` px, with lines
/// `line` px tall. Flat when every name fits its column. Otherwise every name tilts by the one angle
/// that keeps them as flat as possible while neighbours keep half a line clear between them across,
/// so they never run together, and none reaches past the grid's right edge from the middle of its
/// column, where it rises.
pub fn label_layout(width: f64, labels: &[f64], line: f64) -> Tilt {
    // Room on either side of a name, so neighbours never touch.
    const MARGIN: f64 = 8.0;
    let column = width / labels.len().max(1) as f64;
    let longest = labels.iter().copied().fold(0.0, f64::max);
    if longest + MARGIN <= column {
        return Tilt::default();
    }
    // Neighbouring names are parallel, one column apart: `column * sin(angle)` apart across.
    let mut sine = (1.5 * line / column).clamp(0.0, 1.0);
    // A name rises to the right, `label * cos(angle)` across.
    for (after, label) in labels.iter().rev().enumerate() {
        let room = (after as f64 + 0.5) * column;
        let cosine = ((room - MARGIN / 2.0) / label).clamp(0.0, 1.0);
        sine = sine.max((1.0 - cosine * cosine).sqrt());
    }
    let height = longest * sine + line * (1.0 - sine * sine).sqrt() + 4.0;
    Tilt {
        sine,
        height: height.ceil(),
    }
}

/// One row per run, newest on top. The header is the pipedef as it is now: what New Run would
/// start. It names each task over its cells, where they are wide enough to tell apart. Each run's
/// row is the pipedef that run ran, so a branch run shows its own tasks, not empty slots of
/// master's. `rows` are rows whose cells `run_row` makes.
pub fn grid(pipeline: &Pipeline, layout: &GridLayout, rows: Html, node: &NodeRef) -> Html {
    let tasks = &pipeline.tasks;
    let named = packing(layout.width, tasks.len()) == Packing::Cells;
    let names = layout.names;
    html! {
        <div class="grid" ref={node} role="table">
            <div class={classes!("head", names.class())} role="row" style={names.height()}>
                <div class="run" role="columnheader"></div>
                if named {
                    { for tasks.iter().map(|task| html! {
                        <div class="task" role="columnheader">
                            <span style={names.rotate()}>{ &task.name }</span>
                        </div>
                    }) }
                }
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

/// One run's row of the grid, as HTML, for `RunRow`: the run's id, then its tasks as `packing` has
/// them. Cells are a link for each task, which lights up alone. Packed, they are one link, to the
/// run's results, the tasks drawn in it with no gaps: a few rectangles of tasks alike, however many
/// tasks (as an element each, SQLite's 76,000 cells took 100 ms to paint), which the pointer lights
/// up whole. Built as text and handed over in one piece, which a browser takes in far quicker than
/// a node at a time.
pub fn run_row(run: &Run, packing: Packing) -> String {
    let mut row = format!(
        r#"<div class="run {}" role="rowheader""#,
        run.state.as_str()
    );
    if let Some(commit) = &run.commit {
        row.push_str(r#" title=""#);
        escape(&mut row, &commit.label());
        row.push('"');
    }
    row.push_str(r#"><a href=""#);
    escape(&mut row, &run_href(run));
    let tasks = &run.tasks;
    let _ = write!(
        row,
        r#"">{}</a></div><div class="tasks" role="cell" aria-colspan="{}">"#,
        short_id(run.id),
        tasks.len()
    );
    // On a phone the tasks are too narrow to tell apart: one cell stands for them all, the task
    // most in need of a look (see style.css).
    let most = (tasks.iter().enumerate())
        .min_by_key(|(_, task)| look_rank(task))
        .map(|(t, _)| t);
    if packing == Packing::Cells {
        for (t, task) in tasks.iter().enumerate() {
            cell(&mut row, task, most == Some(t));
        }
    } else {
        bar(&mut row, run, packing);
        // Hidden but on a phone.
        if let Some(task) = most.and_then(|t| tasks.get(t)) {
            cell(&mut row, task, true);
        }
    }
    row.push_str("</div>");
    // Under the cells, for where they cannot show their names (see style.css).
    let failed: Vec<&str> = (tasks.iter())
        .filter(|task| task.state == TaskState::Fail)
        .map(|task| task.name.as_str())
        .collect();
    if !failed.is_empty() {
        row.push_str(r#"<div class="failed" role="cell">"#);
        escape(&mut row, &failed.join(", "));
        row.push_str("</div>");
    }
    row
}

/// How much a task needs a look, for the one cell that stands for a run on a phone:
/// failed, then running, pending, cancelled (cut short by a cancel, so it started), passed, and
/// last skipped (disabled, or never reached). A skipped task that never ran says nothing about
/// how the rest went: ranked before passed, the disabled task every soundslurp run skips painted
/// each passing run gray on a phone.
fn look_rank(task: &TaskRun) -> u8 {
    match task.state {
        TaskState::Fail => 0,
        TaskState::Running => 1,
        TaskState::Pending => 2,
        TaskState::Skipped if task.started.is_some() => 3,
        TaskState::Pass => 4,
        TaskState::Skipped => 5,
    }
}

/// Appends a task's cell to `row`: a link to it, or for a task with no page (skipped) a cell that
/// opens nothing. `most` is the one a phone shows.
fn cell(row: &mut String, task_run: &TaskRun, most: bool) {
    let state = state_name(task_run);
    let most = if most { " most" } else { "" };
    let class = format!(r#"class="cell {state}{most}""#);
    // A skipped task never ran: it has no page worth opening, unless it is disabled and Restart
    // Task is how it is run.
    match cell_link(task_run) {
        None => {
            let _ = write!(row, "<span {class}></span>");
        }
        Some((href, title)) => {
            let _ = write!(row, r#"<a {class} href="{href}" title=""#);
            escape(row, &title);
            row.push_str(r#"" draggable="false"></a>"#);
        }
    }
}

/// How each state looks in a packed run, in the order a summary draws them: passed, running,
/// failed, then what has not run.
const SUMMARY: [&str; 5] = ["pass", "running", "fail", "pending", "skipped"];

/// Appends the link packed run `run` is, to its results, its tasks drawn in it as `packing` says:
/// tiles, a rectangle for each stretch of tasks alike, or a summary, a bar each state as wide as its
/// share of the tasks.
fn bar(row: &mut String, run: &Run, packing: Packing) {
    let tasks: Vec<&TaskRun> = run.tasks.iter().collect();
    row.push_str(r#"<a class="bar" href=""#);
    escape(row, &run_href(run));
    let _ = write!(row, r#"" aria-label="{}"#, short_id(run.id));
    for counted in counts(&tasks) {
        let _ = write!(row, ", {counted}");
    }
    row.push_str(r#"" draggable="false">"#);
    let n = tasks.len();
    let look = |task_run: &&TaskRun| state_name(task_run);
    match packing {
        Packing::Tiles(rows) => {
            let rows = rows as usize;
            let _ = write!(
                row,
                r#"<svg viewBox="0 0 {} {}" preserveAspectRatio="none" shape-rendering="crispEdges" aria-hidden="true">"#,
                n.div_ceil(rows.max(1)),
                column_height(n, rows),
            );
            let mut from = 0;
            for alike in tasks.chunk_by(|a, b| look(a) == look(b)) {
                let to = from + alike.len();
                let state = alike.first().map_or("", look);
                for [x, y, width, height] in tiles(from, to, rows, n) {
                    let _ = write!(
                        row,
                        r#"<rect class="{state}" x="{x}" y="{y}" width="{width}" height="{height}"/>"#
                    );
                }
                from = to;
            }
            row.push_str("</svg>");
        }
        _ => {
            row.push_str(r#"<span class="summary" aria-hidden="true">"#);
            for state in SUMMARY {
                let count = tasks.iter().filter(|t| t.state.as_str() == state).count();
                if count > 0 {
                    let _ = write!(row, r#"<i class="{state}" style="flex-grow: {count}"></i>"#);
                }
            }
            row.push_str("</span>");
        }
    }
    row.push_str("</a>");
}

/// How many of `tasks` are in each state that has any, in words: "3 passed", "1 failed" and so on.
fn counts(tasks: &[&TaskRun]) -> Vec<String> {
    let outcomes = [
        "passed",
        "running",
        "failed",
        "pending",
        "cancelled",
        "skipped",
    ];
    (outcomes.into_iter())
        .filter_map(|said| {
            let of = tasks.iter().filter(|task| outcome(task) == said).count();
            (of > 0).then(|| format!("{} {said}", count(of as u64)))
        })
        .collect()
}

/// The most of a task's name the popup shows. Longer, it is cut short there: no test is named
/// that long but by accident.
const LONGEST_NAME: usize = 96;

/// Which side of a run's row the popup over it goes: the one with more of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Above,
    Below,
}

/// The side of a row from `top` to `bottom` px down a window `high` px tall with more room.
pub fn side(top: f64, bottom: f64, high: f64) -> Side {
    if high - bottom >= top {
        Side::Below
    } else {
        Side::Above
    }
}

/// The tasks of packed run `run` in the order the popup shows them, and the pointer goes through
/// them (see `scrub`): the run's, or a summary's, by state.
pub fn popup_tasks(run: &Run, packing: Packing) -> Vec<&TaskRun> {
    let mut tasks: Vec<_> = run.tasks.iter().collect();
    if packing == Packing::Summary {
        tasks.sort_by_key(|t| SUMMARY.iter().position(|s| *s == t.state.as_str()));
    }
    tasks
}

/// The popup over a packed run or a graph group, as HTML: how many of its `tasks` are in each
/// state, then each task as a row in a vertical scrollable list, a link to its task page in its
/// state's color.
/// A task with no page (skipped, unless it is disabled) is the same row, opening nothing.
pub fn popup(tasks: &[&TaskRun]) -> String {
    let mut html = String::from(r#"<p class="counts">"#);
    for counted in counts(tasks) {
        let _ = write!(html, "<span>{counted}</span>");
    }
    html.push_str(r#"</p><div class="strip">"#);
    for task_run in tasks.iter() {
        let name = &task_run.name;
        let state = state_name(task_run);
        let classes = format!("chip {state}");
        let (tag, title) = match cell_link(task_run) {
            Some((href, title)) => {
                let _ = write!(html, r#"<a class="{classes}" href="{href}""#);
                ("a", title)
            }
            None => {
                let _ = write!(html, r#"<span class="{classes}""#);
                ("span", name.clone())
            }
        };
        html.push_str(r#" title=""#);
        escape(&mut html, &title);
        html.push_str(r#""><span>"#);
        escape(&mut html, &short_name(name));
        let _ = write!(html, "</span></{tag}>");
    }
    html.push_str("</div>");
    html
}

/// `name`, cut short past `LONGEST_NAME` characters.
fn short_name(name: &str) -> String {
    match name.char_indices().nth(LONGEST_NAME) {
        Some((end, _)) => format!("{}…", &name[..end]),
        None => name.to_string(),
    }
}

/// Where a task's cell leads and what it says when pointed at, for a task that has a page: a
/// skipped one never ran, unless it is disabled and Play is how it is run. The cell names
/// its task, which a phone's header hides. A running task's time would go stale in a
/// tooltip, so only a finished one says it.
fn cell_link(task_run: &TaskRun) -> Option<(String, String)> {
    let state = state_name(task_run);
    if state == "skipped" && !task_run.disabled {
        return None;
    }
    let mut title = format!("{}: {state}", task_run.name);
    if let Some(ms) = took(task_run) {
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

/// Cancels all of running run `run`: `cancel` gets its id.
pub fn cancel_button(run: &Run, cancel: &Callback<String>) -> Html {
    let id = run.id.to_string();
    html! { <button onclick={cancel.reform(move |_| id.clone())}>{ "Cancel Run" }</button> }
}

/// Play, where a skipped disabled task's log would be: starts that task in its run, `url`.
pub fn play_button(url: String, restart: &Callback<String>) -> Html {
    let onclick = restart.reform(move |_| url.clone());
    html! {
        <button class="play primary" title="Play" aria-label="Play" {onclick}>
            { glyph(PLAY) }
        </button>
    }
}

/// The path to a task. Its state shows unless it passed, the usual end.
pub fn task_crumbs(run: &Run, task: &TaskRun) -> Html {
    let state = state_name(task);
    html! {
        <>
            <a href={format!("/pipeline/{}", run.pipeline)}>{ &run.pipeline }</a>
            { run_crumb(run) }
            <span>
                { &task.name }
                if state != "pass" {
                    { " " }<span class={classes!("state", state)}>{ state }</span>
                }
            </span>
        </>
    }
}

/// Where the history of `pipeline`'s task `task` is.
pub fn history_href(pipeline: &str, task: &str) -> String {
    format!("/pipeline/{pipeline}/task_history/{task}")
}

/// The path to a task's history.
pub fn history_crumbs(history: &HistorySnapshot) -> Html {
    html! {
        <>
            <a href={format!("/pipeline/{}", history.pipeline)}>{ &history.pipeline }</a>
            <span>{ &history.task }</span>
            <span>{ "History" }</span>
        </>
    }
}

/// A task's runs, newest first, a row each: all of it a link to the task's page in that run. How
/// long it ran, or has been running by `now`, comes first: it is what people look for here. A task
/// that has not started has no worker and no times yet. `when` says a time as people read it.
pub fn history(history: &HistorySnapshot, now: u64, when: impl Fn(u64) -> String) -> Html {
    let older = history.runs.last().and_then(|run| run.tasks.last());
    let older = older.filter(|_| history.older);
    let here = history_href(&history.pipeline, &history.task);
    let runs = history.runs.iter();
    let rows = runs.flat_map(|run| run.tasks.iter().map(move |task| (run, task)));
    let rows = rows.map(|(run, task)| {
        html! {
            <a key={task.id.to_string()} href={format!("/task/{}", task.id)}>
                <span class={classes!("cell", state_name(task))}></span>
                <span class="runtime">{ task.runtime(now).map_or("–".into(), duration) }</span>
                <span>{ outcome(task) }</span>
                <code>{ short_id(run.id) }</code>
                <code>{ for run.commit.as_ref().map(Commit::label) }</code>
                <code>{ for task.worker.as_deref().map(worker_name) }</code>
                <code>{ for task.started.map(&when) }</code>
            </a>
        }
    });
    let titles = ["", "Run Time", "", "Run", "Commit", "Worker", "Started"];
    html! {
        <>
            if history.runs.is_empty() {
                <p class="empty">{ "No runs yet" }</p>
            } else {
                <div class="history">
                    <div class="titles">{ for titles.map(|title| html! { <span>{ title }</span> }) }</div>
                    { for rows }
                </div>
            }
            <p class="older">
                if !history.newest { <a href={here.clone()}>{ "Newest" }</a> }
                if let Some(task) = older { <a href={format!("{here}?before={}", task.id)}>{ "Older" }</a> }
            </p>
        </>
    }
}

/// Where a run's results are: on its pipeline's page, in place of the grid.
fn run_href(run: &Run) -> String {
    format!("/pipeline/{}?run={}", run.pipeline, run.id)
}

/// The run graph as a desktop shows it.
#[cfg(test)]
pub fn graph_view(pipeline: &Pipeline, run: &Run) -> Html {
    let layout = crate::graph::layout_graph(pipeline, crate::graph::GraphViewport::desktop());
    graph_view_for(&layout, pipeline, run, None)
}

/// The graph of a run's tasks (see graph.rs), for a pipeline that groups any of them.
pub fn graph_view_for(
    layout: &crate::graph::GraphLayout,
    pipeline: &Pipeline,
    run: &Run,
    hovered_task: Option<usize>,
) -> Html {
    if pipeline.tasks.is_empty() || pipeline.groups.is_empty() {
        return html! {};
    }
    let svg = crate::graph::render_graph_svg(layout, pipeline, run, hovered_task);
    if svg.is_empty() {
        return html! {};
    }
    html! {
        <div class="graph-view">
            { Html::from_html_unchecked(svg.into()) }
        </div>
    }
}

/// The timeline of a run: one row per worker that ran its tasks, each task a bar on the run's wall
/// clock from when it started, as long as it took. A worker runs several tasks at once, so its row
/// stacks them in thin sub-lanes: each task goes in the first lane free when it starts. A task that
/// never ran on a worker has no bar and is not shown; a note says how many. A running one runs to
/// the latest time the run knows. A row is named by `worker_name`.
pub fn timeline(run: &Run) -> Html {
    let latest = run
        .tasks
        .iter()
        .flat_map(|t| [t.started, t.ended])
        .flatten()
        .max();
    let ran: Vec<&TaskRun> = run
        .tasks
        .iter()
        .filter(|t| t.started.is_some() && t.worker.is_some())
        .collect();
    let origin = ran.iter().filter_map(|t| t.started).min();
    let span = origin
        .zip(latest)
        .map_or(0, |(a, b)| b.saturating_sub(a))
        .max(1) as f64;
    let end_of = |t: &TaskRun| {
        let started = t.started.unwrap_or_default();
        t.ended.or(latest).unwrap_or(started).max(started)
    };
    // Workers in the order they first started a task.
    let mut workers: Vec<&str> = vec![];
    let mut by_start = ran.clone();
    by_start.sort_by_key(|t| t.started);
    for worker in by_start.iter().filter_map(|t| t.worker.as_deref()) {
        if !workers.contains(&worker) {
            workers.push(worker);
        }
    }
    let rows = workers.iter().map(|worker| {
        let mut tasks: Vec<&&TaskRun> = by_start
            .iter()
            .filter(|t| t.worker.as_deref() == Some(worker))
            .collect();
        tasks.sort_by_key(|t| t.started);
        let mut lane_ends: Vec<u64> = vec![];
        let origin = origin.unwrap_or_default();
        let pct = |t: u64| t.saturating_sub(origin) as f64 / span * 100.0;
        // Each task's lane, and where it starts and ends on the clock, in percent.
        let placed = tasks
            .iter()
            .map(|task| {
                let started = task.started.unwrap_or_default();
                let end = end_of(task);
                let lane = lane_ends
                    .iter()
                    .position(|&lane_end| lane_end <= started)
                    .unwrap_or(lane_ends.len());
                if lane == lane_ends.len() {
                    lane_ends.push(end);
                } else {
                    lane_ends[lane] = end;
                }
                (task, lane, pct(started), pct(end))
            })
            .collect::<Vec<_>>();
        // A short task's link is wider than its bar took, so it is big enough to click: it takes
        // the free time around it in its lane, up to halfway to the task before and the task
        // after. So the links of a lane meet and none covers another.
        let bars = placed.iter().enumerate().map(|(i, (task, lane, start, end))| {
            let before = placed[..i].iter().rev().find(|p| p.1 == *lane);
            let after = placed[i + 1..].iter().find(|p| p.1 == *lane);
            let left = before.map_or(*start, |p| (p.3 + start) / 2.0);
            let right = after.map_or(*end, |p| (end + p.2) / 2.0);
            let width = right - left;
            let (shift, fill) = if width > 0.0 {
                ((start - left) / width * 100.0, (end - start) / width * 100.0)
            } else {
                (0.0, 100.0)
            };
            let took = took(task).map(duration).unwrap_or_default();
            let title = format!("{} {took}", task.name);
            html! {
                <a class={classes!("timeline-bar", state_name(task))} href={format!("/task/{}", task.id)}
                    title={title.trim().to_string()} style={format!("left: {left:.3}%; width: {width:.3}%; --shift: {shift:.3}; --fill: {fill:.3}; --wide: {:.3}; --slot: {lane}", end - start)}>
                    <span>{ &task.name }</span>
                </a>
            }
        }).collect::<Vec<_>>();
        let lanes = lane_ends.len().max(1);
        html! {
            <div class="timeline-row">
                <span class="timeline-worker" title={worker.to_string()}>{ worker_name(worker) }</span>
                <span class="timeline-track" style={format!("--lanes: {lanes}")}>{ for bars }</span>
            </div>
        }
    });
    let total = origin
        .zip(latest)
        .map(|(a, b)| duration(b.saturating_sub(a)));
    let unrun = run.tasks.len() - ran.len();
    html! {
        <div class="timeline-view">
            if !workers.is_empty() {
                <div class="timeline-row timeline-axis">
                    <span></span>
                    <span class="timeline-track"><span>{ "0" }</span><span>{ for total }</span></span>
                </div>
            }
            { for rows }
            if unrun > 0 {
                <p class="timeline-note">{ format!("{unrun} {} did not run on a worker.", if unrun == 1 { "task" } else { "tasks" }) }</p>
            }
        </div>
    }
}

/// The tasks of a group of the graph in a pipeline's run, for the popup over its bar. `group` has
/// their places in the pipeline.
pub fn group_tasks<'a>(pipeline: &Pipeline, run: &'a Run, group: &[usize]) -> Vec<&'a TaskRun> {
    group
        .iter()
        .filter_map(|&task| run.task(&pipeline.tasks.get(task)?.name))
        .collect()
}

/// What the tasks of a run came to: how many of them passed, failed and so on, and how long the
/// run took, beside the same of the run `before` it, then each task, failures first and the slowest
/// next.
/// Cancel Run heads a running run's: the header has no room for it at 320px.
#[cfg(test)]
pub fn results(
    run: &Run,
    before: Option<&Run>,
    cancel: &Callback<String>,
    views: Html,
    pipeline: Option<&Pipeline>,
) -> Html {
    let graph = pipeline.map(|p| graph_view(p, run)).unwrap_or_default();
    results_for(run, before, cancel, graph, views, false, &Callback::noop())
}

#[allow(clippy::too_many_arguments)]
pub fn results_for(
    run: &Run,
    before: Option<&Run>,
    cancel: &Callback<String>,
    graph: Html,
    views: Html,
    flame: bool,
    show: &Callback<bool>,
) -> Html {
    let mut tasks: Vec<&TaskRun> = run.tasks.iter().collect();
    tasks.sort_by_key(|t| (t.state, std::cmp::Reverse(took(t))));
    let rows = tasks.iter().map(|task| {
        html! {
            <tr>
                <td><span class={classes!("state", outcome(task))}>{ outcome(task) }</span></td>
                <td><a href={format!("/task/{}", task.id)}>{ &task.name }</a></td>
                <td class="number" data-label="took">{ for took(task).map(duration) }</td>
            </tr>
        }
    });
    let of = |o: &str| run.tasks.iter().filter(|task| outcome(task) == o).count();
    let others = ["failed", "running", "pending", "cancelled", "skipped"].map(|o| {
        let n = of(o) as u64;
        html! { if n > 0 { <span class={classes!("state", o)}>{ format!("{} {o}", count(n)) }</span> } }
    });
    let previous = before.map(|before| {
        let lead = html! {
            <span>{ "Previous run " }<a href={run_href(before)}>{ short_id(before.id) }</a></span>
        };
        html! { <p class="totals previous">{ totals(before, lead, html! {}) }</p> }
    });
    let tab = |label: &str, on: bool| {
        let show = show.clone();
        let class = if flame == on {
            "view-tab current"
        } else {
            "view-tab"
        };
        html! {
            <button class={class} role="tab" aria-selected={(flame == on).to_string()}
                onclick={Callback::from(move |_| show.emit(on))}>{ label }</button>
        }
    };
    html! {
        <>
            if run.state == RunState::Running {
                <div class="add">{ cancel_button(run, cancel) }</div>
            }
            <p class="totals">
                { totals(run, html! {}, html! { { for others } }) }
                if !run.tasks.is_empty() {
                    <span class="view-tabs" role="tablist" aria-label="Run view">
                        { tab("Graph", false) }
                        { tab("Timeline", true) }
                    </span>
                }
            </p>
            { for previous }
            { graph }
            { views }
            <table class="results">
                { head(&["", "Task", "Took"]) }
                <tbody>{ for rows }</tbody>
            </table>
        </>
    }
}

/// A task's state as the page's words for it: "passed" and "failed", or its state's name.
fn outcome(task: &TaskRun) -> &'static str {
    match task.state {
        TaskState::Fail => "failed",
        TaskState::Pass => "passed",
        _ => state_name(task),
    }
}

/// What a run came to: `lead`, whether it was cancelled, how many of its tasks passed, `others`,
/// and, once it is over, how long it took ("took 4m 59s"): from the first of its tasks starting to
/// the last ending. Tasks a restart carried over ran before the run did.
fn totals(run: &Run, lead: Html, others: Html) -> Html {
    // A cancel cuts the tasks running short. With none running, it leaves a failed run with no
    // failed task, which a failure always has.
    let cancelled = run.state == RunState::Fail
        && (run.tasks.iter().any(|task| state_name(task) == "cancelled")
            || run.tasks.iter().all(|task| task.state != TaskState::Fail));
    let passed = run
        .tasks
        .iter()
        .filter(|task| task.state == TaskState::Pass);
    let ran = || run.tasks.iter().filter(|task| task.carried_from.is_none());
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
            { tally(passed.count() as u64, run.tasks.len() as u64) }
            { others }
            if let Some((started, ended)) = took {
                <span>{ "took " }{ duration(ended.saturating_sub(started)) }</span>
            }
        </>
    }
}

/// How long a finished task took.
fn took(task: &TaskRun) -> Option<u64> {
    task.state.is_over().then(|| task.runtime(0)).flatten()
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

/// "2 of 6 tasks passed". Of no tasks at all, nothing.
fn tally(passed: u64, total: u64) -> Html {
    let s = if total == 1 { "" } else { "s" };
    html! { if total > 0 { <span>{ format!("{} of {} task{s} passed", count(passed), count(total)) }</span> } }
}

/// "1,031,284": a count, for people to read.
fn count(n: u64) -> String {
    let digits = n.to_string();
    let groups: Vec<_> = (digits.as_bytes().rchunks(3).rev())
        .map(String::from_utf8_lossy)
        .collect();
    groups.join(",")
}

/// Where and how long the task ran (so far, by `now`), the time in the color of its state.
/// Nothing before it has started.
pub fn task_facts(worker: Option<&str>, task: &TaskRun, now: u64) -> Html {
    html! {
        <>
            if let Some(worker) = worker {
                <span class="worker">{ "on " }{ worker_name(worker) }</span>
            }
            if let Some(ms) = task.runtime(now) {
                <span class={classes!("runtime", state_name(task))}>{ duration(ms) }</span>
            }
        </>
    }
}

/// The Restart Run button of a run, from the task page, under its label: a new run of the whole
/// pipeline at the commit the run ran. `restart` gets the request's path.
pub fn restart_buttons(run: &Run, restart: &Callback<String>) -> Html {
    let url = format!("/api/restart/{}", run.id);
    let onclick = restart.reform(move |_| url.clone());
    html! {
        <span class="restart" role="group" aria-label="Restart">
            { "Restart" }
            <button {onclick}>{ "Run" }</button>
        </span>
    }
}

/// For a task a restart carried over from `run`: where its result, log and artifacts come from.
pub fn carried(task: &TaskRun, run: Option<Uuid>) -> Html {
    let (Some(task), Some(run)) = (task.carried_from, run) else {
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
pub fn retention_note(snapshot: &TaskSnapshot, task: &TaskRun) -> Html {
    let log = snapshot.log_deleted.is_some() && task.started.is_some();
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
                { small_button("Revoke", &actions.revoke, id) }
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
                    let buttons = (u.id != 0).then(|| html! {
                        <>
                            { small_button("Set Password", &actions.password, id) }
                            { small_button("New Token", &actions.token, id) }
                            if u.certs.len() < MOST_CERTIFICATES {
                                { small_button("New Certificate", &actions.certificate, id) }
                            }
                            if u.keys.len() < MOST_PASSKEYS {
                                { small_button("New Passkey", &actions.passkey, id) }
                            }
                            { small_button("Remove", &actions.remove, id) }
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
                { for names.iter().map(|name| html! {
                    <tr>
                        <td><code>{ name }</code></td>
                        <td class="actions">{ small_button("Remove", remove, name.clone()) }</td>
                    </tr>
                }) }
            </tbody>
        </table>
    }
}

/// A small button that gives `act` its `value`.
fn small_button<T: Clone + 'static>(label: &'static str, act: &Callback<T>, value: T) -> Html {
    html! { <button class="small" onclick={act.reform(move |_| value.clone())}>{ label }</button> }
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

/// What the workers page asks before doing it to a worker.
#[derive(Clone, Copy)]
pub enum Ask {
    Forget,
    Update,
}

/// Asks before doing `ask` to worker `url`; `confirm` does it.
pub fn ask_window(
    ask: Ask,
    url: &str,
    cancel: Callback<MouseEvent>,
    confirm: Callback<MouseEvent>,
) -> Html {
    let (title, text, action) = match ask {
        Ask::Forget => ("Forget Worker?", "stops getting tasks.", "Forget"),
        Ask::Update => (
            "Update and Reboot Worker?",
            "gets this boss's bettertest binary and upgrades its system packages once its \
             running tasks end, then reboots its machine.",
            "Update & Reboot",
        ),
    };
    let body = html! {
        <>
            <p>{ format!("{} {text}", worker_name(url)) }</p>
            <div class="buttons">
                <button onclick={cancel}>{ "Cancel" }</button>
                <button class="primary" onclick={confirm}>{ action }</button>
            </div>
        </>
    };
    window(title, body)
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
/// From 1250px every row keeps to one line, whatever its cells hold: its free text ends in an
/// ellipsis, the whole of it in the cell's title.
pub fn workers(
    workers: &[Worker],
    now: u64,
    toggle: &Callback<(String, bool)>,
    forget: &Callback<String>,
    sweep: Option<&Callback<String>>,
    update: Option<&Callback<String>>,
    terminal: Option<&Callback<String>>,
) -> Html {
    if workers.is_empty() {
        return html! {
            <p class="empty">{ "No workers yet." }</p>
        };
    }
    html! {
        <table class="workers">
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
                { for workers.iter().map(|w| worker_row(w, now, toggle, forget, sweep, update, terminal)) }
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
const TERMINAL: &str = "M4 4H20C20.55 4 21 4.45 21 5V19C21 19.55 20.55 20 20 20H4C3.45 20 3 19.55 3 19V5C3 4.45 3.45 4 4 4ZM5 6V18H19V6H5ZM7.7 8.3L11.4 12L7.7 15.7L6.3 14.3L8.6 12L6.3 9.7L7.7 8.3ZM12 14H17V16H12V14Z";
// OpenBridge has no chip, tag, memory stick or broom: these are drawn in its manner,
// filled shapes with 2px edges, so they sit beside its own. DRIVE, a hard drive with its platter
// and head showing, is drawn that way too: OpenBridge has none like it.
const CHIP: &str = "M6 5h12a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1Zm1 2v10h10V7H7Zm2 2h6v6H9V9ZM8 2h2v3H8V2Zm3 0h2v3h-2V2Zm3 0h2v3h-2V2ZM8 19h2v3H8v-3Zm3 0h2v3h-2v-3Zm3 0h2v3h-2v-3ZM2 8h3v2H2V8Zm0 3h3v2H2v-2Zm0 3h3v2H2v-2Zm17-6h3v2h-3V8Zm0 3h3v2h-3v-2Zm0 3h3v2h-3v-2Z";
const TAG: &str = "M8 5h12a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H8l-6-7 6-7Zm.92 2-4.29 5 4.29 5H19V7H8.92ZM9 10.5a1.5 1.5 0 1 1 0 3 1.5 1.5 0 0 1 0-3Z";
const RAM: &str = "M3 6h18a1 1 0 0 1 1 1v9H2V7a1 1 0 0 1 1-1Zm1 2v6h16V8H4Zm2 1.5h3v3H6v-3Zm4.5 0h3v3h-3v-3Zm4.5 0h3v3h-3v-3ZM4 16h2v3H4v-3Zm4 0h2v3H8v-3Zm6 0h2v3h-2v-3Zm4 0h2v3h-2v-3Z";
const DRIVE: &str = "M6 1.5H18A2 2 0 0 1 20 3.5V20.5A2 2 0 0 1 18 22.5H6A2 2 0 0 1 4 20.5V3.5A2 2 0 0 1 6 1.5ZM5 10.2A7 7 0 1 0 19 10.2A7 7 0 1 0 5 10.2ZM6 10.2A6 6 0 1 0 18 10.2A6 6 0 1 0 6 10.2ZM10.4 10.2A1.6 1.6 0 1 0 13.6 10.2A1.6 1.6 0 1 0 10.4 10.2ZM8.98 20.11L11.55 12.9A0.9 0.9 0 0 0 9.99 12.05L5.33 18.12A2.1 2.1 0 1 0 8.98 20.11Z";
const BROOM: &str = "M20 2.6 21.4 4 15.4 10 14 8.6ZM11.8 7.2 16.8 12.2 15.4 13.6 10.4 8.6ZM9.7 9.3 11.1 10.8 5.1 15.3 2.6 12.9ZM11.7 11.3 12.7 12.3 7.9 18.2 5.8 16.1ZM13.2 12.9 14.7 14.3 11.1 21.4 8.7 18.9Z";
// OpenBridge's sync (`icon-sync-google`): two arrows chasing each other round a circle, as
// an update and reboot goes round.
const UPDATE: &str = "M4 20V18H6.75L6.35 17.65C5.48333 16.8833 4.875 16.0083 4.525 15.025C4.175 14.0417 4 13.05 4 12.05C4 10.2 4.55417 8.55417 5.6625 7.1125C6.77083 5.67083 8.21667 4.71667 10 4.25V6.35C8.8 6.78333 7.83333 7.52083 7.1 8.5625C6.36667 9.60417 6 10.7667 6 12.05C6 12.8 6.14167 13.5292 6.425 14.2375C6.70833 14.9458 7.15 15.6 7.75 16.2L8 16.45V14H10V20H4ZM14 19.75V17.65C15.2 17.2167 16.1667 16.4792 16.9 15.4375C17.6333 14.3958 18 13.2333 18 11.95C18 11.2 17.8583 10.4708 17.575 9.7625C17.2917 9.05417 16.85 8.4 16.25 7.8L16 7.55V10H14V4H20V6H17.25L17.65 6.35C18.4667 7.16667 19.0625 8.05417 19.4375 9.0125C19.8125 9.97083 20 10.95 20 11.95C20 13.8 19.4458 15.4458 18.3375 16.8875C17.2292 18.3292 15.7833 19.2833 14 19.75Z";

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
    toggle: &Callback<(String, bool)>,
    forget: &Callback<String>,
    sweep: Option<&Callback<String>>,
    update: Option<&Callback<String>>,
    terminal: Option<&Callback<String>>,
) -> Html {
    let stats = worker.stats.as_ref().filter(|_| worker.info.is_some());
    // An icon, named, that gives `act` the worker's url.
    let button = |name: &str, path: &'static str, act: &Callback<String>| {
        let (url, name) = (worker.url.clone(), name.to_string());
        html! {
            <button class="glyph" title={name.clone()} aria-label={name} onclick={act.reform(move |_| url.clone())}>
                { glyph(path) }
            </button>
        }
    };
    // A sweep under way shows with the tasks; the last one, no news, in Sweep's name.
    let sweeping = match stats.map(|s| s.sweep) {
        Some(SweepState::Waiting) => Some("waiting to sweep"),
        Some(SweepState::Sweeping) => Some("sweeping"),
        _ => None,
    };
    // An updating worker is about to reboot: nothing more to ask of it, but to forget it.
    let idle = !worker.updating;
    let swept = stats.and_then(|s| s.swept.as_ref());
    let sweep = sweep
        .filter(|_| idle && stats.is_some_and(|s| s.sweep == SweepState::Idle))
        .map(|sweep| button(&last_sweep(swept, now), BROOM, sweep));
    let update = update
        .filter(|_| idle && worker.info.is_some())
        .map(|update| button("Update and reboot", UPDATE, update));
    let terminal = terminal
        .filter(|_| idle && worker.info.is_some())
        .map(|terminal| button("Terminal", TERMINAL, terminal));
    let about = match &worker.info {
        Some(info) => {
            let labels = info.labels.join(", ");
            html! {
                <>
                    <td>{ info.arch.as_str() }</td>
                    <td class="labels" title={labels.clone()}>{ labels }</td>
                    <td>{ &info.version }</td>
                    <td>{ format!("{}/{}", worker.tasks.len(), info.capacity) }</td>
                    { stats.map_or_else(|| html! { <><td></td><td></td></> }, machine) }
                </>
            }
        }
        None => {
            let problem = worker.problem.as_deref().unwrap_or("connecting");
            html! { <td colspan="6" class="problem" title={problem.to_string()}>{ problem }</td> }
        }
    };
    let enabled = !worker.disabled;
    let toggle_url = worker.url.clone();
    let toggle_button = html! {
        <button
            class={classes!("switch", enabled.then_some("on"))}
            role="switch"
            aria-checked={enabled.to_string()}
            title={if enabled { "Disable" } else { "Enable" }}
            aria-label="Takes new tasks"
            onclick={toggle.reform(move |_| (toggle_url.clone(), enabled))}
        >
            <span class="track"><span class="knob"></span></span>
        </button>
    };
    let state = if worker.info.is_some() { "up" } else { "down" };
    let row_class = classes!(state, worker.disabled.then_some("disabled"));
    let running = (worker.tasks.iter())
        .map(|t| format!("{} {} {}", t.pipeline, short_id(t.run), t.task))
        .collect::<Vec<_>>();
    html! {
        <tr class={row_class}>
            <td class="worker" title={whole_name(worker)}>{ worker_name(&worker.url) }</td>
            <td class="address" title={address(&worker.url).to_string()}>{ address(&worker.url) }</td>
            { about }
            <td class="since">{ format!("{state} {}", duration(now.saturating_sub(worker.since))) }</td>
            <td class="tasks" title={(!running.is_empty()).then(|| running.join(", "))}>
                if let Some(sweeping) = sweeping { <span class="sweeping">{ sweeping }</span> }
                { for worker.tasks.iter().zip(&running).map(|(t, text)| html! {
                    <a href={format!("/task/{}", t.id)}>{ text }</a>
                }) }
            </td>
            <td class="buttons">
                if worker.updating { <span class="updating">{ "updating" }</span> }
                { toggle_button }
                { for terminal }
                { for sweep }
                { for update }
                { button("Forget", BIN, forget) }
            </td>
        </tr>
    }
}

thread_local! {
    // The hostname each connected worker gave, by its url.
    static HOSTNAMES: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
}

/// Takes in what the tab's stream says of the workers. Whether what any of them is called changed.
pub fn learn_workers(live: &Live<WorkersSnapshot>) -> bool {
    HOSTNAMES.with_borrow_mut(|names| {
        let learn = |names: &mut BTreeMap<String, String>, worker: &Worker| {
            let was = names.remove(&worker.url);
            if let Some(info) = worker.info.as_ref().filter(|i| !i.hostname.is_empty()) {
                names.insert(worker.url.clone(), info.hostname.clone());
            }
            names.get(&worker.url) != was.as_ref()
        };
        match live {
            Live::Snapshot(snapshot) => {
                let was = std::mem::take(names);
                for worker in &snapshot.workers {
                    learn(names, worker);
                }
                *names != was
            }
            Live::Event(bettertest_shared::Event::Worker(worker)) => learn(names, worker),
            Live::Event(bettertest_shared::Event::WorkerForgotten { url }) => {
                names.remove(url).is_some()
            }
            Live::Event(_) => false,
        }
    })
}

/// What every page calls the worker at `url`: the hostname it gave, or until one is known, the
/// url, of which only the host and port are worth reading.
pub fn worker_name(url: &str) -> String {
    HOSTNAMES
        .with_borrow(|names| names.get(url).cloned())
        .unwrap_or_else(|| (url.split_once("://").map_or(url, |(_, host)| host)).to_string())
}

/// `text` the boss wrote, with each worker it names by url called by `worker_name`.
fn naming_workers(text: &str) -> Cow<'_, str> {
    if !text.contains("://") {
        return Cow::Borrowed(text);
    }
    HOSTNAMES.with_borrow(|names| {
        let mut named = Cow::Borrowed(text);
        for url in names.keys().filter(|url| text.contains(url.as_str())) {
            let parts: Vec<&str> = named.split(url.as_str()).collect();
            let mut out = parts[0].to_string();
            for part in &parts[1..] {
                // Another worker's url may only begin with this one: :735 of :7358.
                let longer = part.starts_with(|c: char| c.is_ascii_alphanumeric());
                if longer {
                    out += url;
                } else {
                    out += &worker_name(url);
                }
                out += part;
            }
            named = Cow::Owned(out);
        }
        named
    })
}

/// A worker's name and where the boss reaches it, for its cell's title, which shows the url alone
/// when no hostname is known.
fn whole_name(worker: &Worker) -> String {
    match HOSTNAMES.with_borrow(|names| names.contains_key(&worker.url)) {
        false => worker.url.clone(),
        true => format!("{}, {}", worker_name(&worker.url), worker.url),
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

/// `available` of `total` in use, both in `total`'s unit: short for its cell, `0.6/7.5 GiB`, and
/// whole for its title, `0.6 GiB of 7.5 GiB used`; to `places` decimals.
fn used(available: u64, total: u64, places: u32) -> (String, String) {
    let (unit, size) = binary(total, places);
    let [used, total] =
        [total.saturating_sub(available), total].map(|n| decimal(n as f64 / size, places));
    let short = format!("{used}/{total} {unit}");
    (short, format!("{used} {unit} of {total} {unit} used"))
}

/// The Sweep button's name, with when the worker last swept and what that freed.
fn last_sweep(swept: Option<&Sweep>, now: u64) -> String {
    match swept {
        Some(Sweep { at, freed }) => {
            let (unit, size) = binary(*freed, 1);
            let freed = decimal(*freed as f64 / size, 1);
            let ago = duration(now.saturating_sub(*at));
            format!("Sweep (last swept {ago} ago, {freed} {unit} freed)")
        }
        None => "Sweep".into(),
    }
}

/// A worker's memory and disk cells: how much of each is used of its total, short on the row and
/// whole in its cell's title.
fn machine(stats: &WorkerStats) -> Html {
    let (memory, memory_title) = used(stats.memory_available, stats.memory_total, 1);
    let (disk, title) = used(stats.disk_available, stats.disk_total, 0);
    html! {
        <>
            <td title={memory_title} data-label="memory">{ memory }</td>
            <td {title} data-label="disk">
                if stats.disk_low() { <><span class="state low">{ "low" }</span>{ " " }</> }
                { disk }
            </td>
        </>
    }
}

/// `x`, 0 or more, to `places` decimals: integers only, which keep the float formatting machinery
/// (11 KB) out of the wasm.
fn decimal(x: f64, places: u32) -> String {
    let scale = 10u64.pow(places);
    let n = (x * scale as f64).round() as u64;
    match places {
        0 => n.to_string(),
        _ => format!("{}.{:02$}", n / scale, n % scale, places as usize),
    }
}

/// `x` px, to a hundredth, as CSS takes it, below 0 too.
pub fn px(x: f64) -> String {
    let sign = if x < 0.0 { "-" } else { "" };
    format!("{sign}{}px", decimal(x.abs(), 2))
}

/// The binary unit (B, KiB, MiB, GiB, TiB) `bytes` reads in to `places` decimals, and its size.
fn binary(bytes: u64, places: u32) -> (&'static str, f64) {
    let mut unit = ("B", 1.0);
    for next in ["KiB", "MiB", "GiB", "TiB"] {
        // Just short of the next unit rounds into it.
        if bytes as f64 / unit.1 < 1024.0 - 0.5 / 10f64.powi(places as i32) {
            break;
        }
        unit = (next, unit.1 * 1024.0);
    }
    unit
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

/// A chunk of a task's log (see pages/task.rs). Each block of lines has a key, its place in the
/// chunk, so one that comes is added after the others and moves none of them: a reader scrolled up
/// stays there.
pub fn log_lines(lines: &[LogLine]) -> Html {
    html! {
        { for lines.iter().enumerate().map(|(i, l)| html! {
            <div key={i} class={l.stream.as_str()}>{ log_text(l) }</div>
        }) }
    }
}

/// What a log line says: bettertest's own lines name workers by `worker_name`, and what the task
/// printed stays as it is.
fn log_text(line: &LogLine) -> AttrValue {
    match line.stream {
        LogStream::Bettertest => naming_workers(&line.line).into_owned().into(),
        _ => line.line.as_str().into(),
    }
}

#[cfg(test)]
#[path = "../test/view.rs"]
mod tests;
