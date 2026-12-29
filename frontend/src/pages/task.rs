// The task page: one task of one run, its live log, artifacts and restart buttons.

use crate::{BossClock, PageProps, Throttle, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::{
    events::EventListener,
    timers::callback::{Interval, Timeout},
    utils::window,
};
use gloo_net::http::Request;
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::JsCast;
use web_sys::MessageEvent;
use yew::prelude::*;

pub struct TaskPage {
    // Its lines move into `log` as they come.
    snapshot: Option<TaskSnapshot>,
    log: Log,
    // The boss's clock as of the snapshot: a running task's time counts up from there.
    clock: BossClock,
    notice: Option<String>,
    // A restart sent and not yet answered: another press would start a second run.
    restarting: bool,
    // The pane that follows the log's end: there is none under a Playwright trace.
    pane: NodeRef,
    // Whether the pane was at the log's end as the page drew, which keeps it there. column-reverse
    // does that by itself, but in WebKit, once a pane of a fractional height (565.5px, under a
    // phone's header) grows, its end is -1 and no longer 0, where WebKit follows: the pane fell
    // behind with every line. Noted in view, just before the DOM changes: noted at every message,
    // it was stale by the time of a redraw that waited, or that hiding the tab brought, and put a
    // log scrolled up back at its end.
    at_end: Cell<bool>,
    // Lines come every 20 ms while the task prints, and each redraw lays out the log's end again.
    redraw: Throttle<Timeout>,
    _tick: Interval,
    // The trace viewer's frame says how tall it has to be for none of its panes to scroll (see
    // core/scripts/trace.js).
    _frame: EventListener,
    _stream: Option<crate::Followed>,
    // How many times what workers are called changed, so the log's chunks draw again for it.
    renamed: u32,
}

pub enum TaskMsg {
    // Boxed: a snapshot is far bigger than a notice.
    Live(Box<Live<TaskSnapshot>>),
    Notice(String),
    Tick,
    // Draws the lines that came since the last time, if any.
    Redraw,
    Renamed,
    // The request's path.
    Restart(String),
    // The run the restart made.
    Restarted(Run),
}

impl Component for TaskPage {
    type Message = TaskMsg;
    type Properties = PageProps;

    fn create(ctx: &Context<Self>) -> Self {
        let tick = ctx.link().callback(|()| TaskMsg::Tick);
        let renamed = ctx.link().callback(|()| TaskMsg::Renamed);
        crate::RENAMED.with(|cell| *cell.borrow_mut() = Some(renamed));
        Self {
            snapshot: None,
            log: Log::default(),
            clock: BossClock::default(),
            notice: None,
            restarting: false,
            pane: NodeRef::default(),
            at_end: Cell::default(),
            redraw: Throttle::every(ctx.link(), LOG_MS, || TaskMsg::Redraw),
            _tick: Interval::new(1_000, move || tick.emit(())),
            _frame: EventListener::new(&window(), "message", fit_frame),
            _stream: follow_task(ctx),
            renamed: 0,
        }
    }

    // Out of sight, it lets go of its stream: a browser opens six connections to the boss, for all
    // its tabs.
    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        self._stream = follow_task(ctx);
        // It draws now, lines that waited and all.
        self.redraw.cancel();
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            TaskMsg::Restart(_) if self.restarting => return false,
            TaskMsg::Restart(url) => {
                self.restarting = true;
                let request = Request::post(&url).build();
                let refused = |e: String| TaskMsg::Notice(format!("could not restart: {e}"));
                load(ctx.link(), request, TaskMsg::Restarted, refused);
                return false;
            }
            TaskMsg::Restarted(restart) => {
                // Play's task is this page's own, which stays.
                self.restarting = false;
                if let Some(task) = self.snapshot.as_ref().and_then(TaskSnapshot::task) {
                    crate::navigate(&restarted(&restart, &task.name));
                }
                return false;
            }
            TaskMsg::Live(live) => match *live {
                Live::Snapshot(mut snapshot) => {
                    self.clock = BossClock::new(snapshot.now);
                    self.log = Log::new(std::mem::take(&mut snapshot.lines));
                    self.snapshot = Some(snapshot);
                    self.notice = None;
                    // It draws now, lines that waited and all: none is left for the window's end.
                    return self.redraw.change(true);
                }
                Live::Event(event) => {
                    let now = draws_at_once(&event);
                    if let Some(snapshot) = &mut self.snapshot {
                        let carried = snapshot.carried_from.is_some();
                        snapshot.apply(event);
                        // Put back to pending, a carried task lets go of the log, another task's.
                        if carried && snapshot.carried_from.is_none() {
                            self.log = Log::default();
                        }
                        self.log.add(snapshot.lines.drain(..));
                    }
                    return self.redraw.change(now);
                }
            },
            TaskMsg::Redraw => return self.redraw.over(),
            TaskMsg::Renamed => {
                self.renamed += 1;
                return self.redraw.change(true);
            }
            TaskMsg::Notice(text) => {
                // Whatever went wrong, a restart may be pressed again.
                self.restarting = false;
                self.notice = Some(text);
            }
            TaskMsg::Tick => {
                let task = self.snapshot.as_ref().and_then(TaskSnapshot::task);
                return counts_up(task, ctx.props().shown);
            }
        }
        true
    }

    fn rendered(&mut self, _ctx: &Context<Self>, _first_render: bool) {
        if self.at_end.get()
            && let Some(pane) = self.pane.cast::<web_sys::Element>()
        {
            // As far down as it goes: 0, or -1 in WebKit's off-by-one.
            pane.set_scroll_top(0);
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let pane = self.pane.cast::<web_sys::Element>();
        self.at_end.set(pane.is_some_and(|p| p.scroll_top() >= -1));
        let shown = self.snapshot.as_ref().and_then(|s| Some((s, s.task()?)));
        let Some((snapshot, task)) = shown else {
            // Under why there is no task to show (there is no such task, or no boss), the way on.
            let body = match self.notice {
                Some(_) => html! { <a href="/">{ "Back to Pipelines" }</a> },
                None => view::loading(),
            };
            return crate::plain(self.notice.as_deref(), body);
        };
        // A disabled task a normal run skipped has not run: Play starts it in this run, and Cancel Run is
        // for a run this page is watching, not one this task never joined.
        let waiting = task.left_out();
        let button = match snapshot.run.state {
            RunState::Running if waiting => html! {},
            RunState::Running => view::cancel_button(
                &snapshot.run,
                &cancel_run(ctx.link().callback(TaskMsg::Notice)),
            ),
            _ => view::restart_buttons(&snapshot.run, &ctx.link().callback(TaskMsg::Restart)),
        };
        let files = crate::artifacts_of(task);
        let log = self.log.view(self.renamed);
        let now = self.clock.now();
        let right = html! {
            <>
                { view::task_facts(snapshot.worker.as_deref(), task, now) }
                { view::commit(&snapshot.run) }
                { button }
            </>
        };
        html! {
            <>
                { top(view::task_crumbs(&snapshot.run, task), right, self.notice.as_deref()) }
                { view::carried(task, snapshot.carried_from) }
                { view::retention_note(snapshot, task) }
                if waiting {
                    <main class="kick">
                        { view::play_button(
                            format!("/api/start-task/{}", task.id),
                            &ctx.link().callback(TaskMsg::Restart),
                        ) }
                    </main>
                } else if let Some(trace) = &snapshot.playwright_trace {
                    // A Playwright trace is all a task shows but its log, under it. Without one, the
                    // log follows its newest line.
                    <main>
                        { view::playwright_trace(&files, trace) }
                        { log }
                    </main>
                } else {
                    { view::artifacts(&files, &snapshot.artifacts) }
                    <main class="follow" ref={self.pane.clone()}>{ log }</main>
                }
            </>
        }
    }
}

/// Blocks of lines a chunk of the log holds. A redraw diffs every chunk's props, then draws the
/// chunks whose lines changed: the last one, as lines come.
const CHUNK: usize = 256;

/// A task's log, in chunks of CHUNK blocks of lines, each drawn by a LogChunk of its own: a line
/// that comes, or a second that passes, draws no chunk before the last again.
#[derive(Default)]
struct Log {
    chunks: Vec<Chunk>,
}

impl Log {
    fn new(lines: Vec<LogLine>) -> Self {
        let mut log = Self::default();
        log.add(lines);
        log
    }

    /// Adds `lines` at the end: to the last chunk, or a new one once it is full. Only the last
    /// chunk changes, copied if a LogChunk still draws it.
    fn add(&mut self, lines: impl IntoIterator<Item = LogLine>) {
        for line in lines {
            if self
                .chunks
                .last()
                .is_none_or(|last| last.lines.len() == CHUNK)
            {
                let lines = Rc::default();
                self.chunks.push(Chunk { lines, renamed: 0 });
            }
            if let Some(last) = self.chunks.last_mut() {
                Rc::make_mut(&mut last.lines).push(line);
            }
        }
    }

    fn view(&self, renamed: u32) -> Html {
        let chunks = self.chunks.iter().enumerate().map(|(i, chunk)| {
            html! { <LogChunk key={i} lines={chunk.lines.clone()} {renamed} /> }
        });
        html! { <pre class="log">{ for chunks }</pre> }
    }
}

/// CHUNK blocks of a log's lines, or fewer in the last chunk.
#[derive(Clone, Properties)]
struct Chunk {
    lines: Rc<Vec<LogLine>>,
    renamed: u32,
}

/// Lines are the same lines by their place in memory, never by every line's text: comparing a
/// chunk is a pointer, and lines that change are a copy (`Log::add`).
impl PartialEq for Chunk {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.lines, &other.lines) && self.renamed == other.renamed
    }
}

/// A chunk of the log, drawn again only once its props change. Its own element, so the browser lays
/// out and paints only the chunks in sight (`.log > div` in the CSS).
struct LogChunk;

impl Component for LogChunk {
    type Message = ();
    type Properties = Chunk;

    fn create(_ctx: &Context<Self>) -> Self {
        Self
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        html! { <div>{ view::log_lines(&ctx.props().lines) }</div> }
    }
}

/// Where to go once `restart` has started: `task` in the new run, to watch it run
/// again, or the grid of the new run's pipeline where the run has no such task.
fn restarted(restart: &Run, task: &str) -> String {
    match restart.task(task) {
        Some(t) => format!("/task/{}", t.id),
        None => format!("/pipeline/{}", restart.pipeline),
    }
}

/// How long lines wait to be drawn, together: a few redraws of a long log a second, not fifty.
const LOG_MS: u32 = 250;

/// Whether `event` draws at once, rather than with the lines that come after it. Only lines wait:
/// what else a task page hears is rare, and its end above all shows at once, with every line
/// before it.
fn draws_at_once(event: &bettertest_shared::Event) -> bool {
    !matches!(event, bettertest_shared::Event::Log { .. })
}

/// Whether a second passing changes what the page shows: only a running task's time, and only in
/// sight. Hidden, a redraw each second would draw the whole log again for nobody; shown again, the
/// page draws anyway.
fn counts_up(task: Option<&TaskRun>, shown: bool) -> bool {
    shown && task.is_some_and(|task| task.state == TaskState::Running)
}

fn follow_task(ctx: &Context<TaskPage>) -> Option<crate::Followed> {
    ctx.props().shown.then(|| {
        let url = format!("/api/task/{}/events", ctx.props().id);
        let live = |live| TaskMsg::Live(Box::new(live));
        let missing = Some("There is no such task.");
        follow(ctx.link(), &url, live, TaskMsg::Notice, missing)
    })
}

/// Makes the trace viewer's frame as tall as the viewer says it has to be. Only the artifacts'
/// origin may say so: nothing else frames on a task's page.
fn fit_frame(event: &web_sys::Event) {
    let Some(event) = event.dyn_ref::<MessageEvent>() else {
        return;
    };
    let Some(height) = event.data().as_f64() else {
        return;
    };
    if event.origin() != crate::artifacts_origin() {
        return;
    }
    if let Ok(Some(frame)) = gloo::utils::document().query_selector(".playwright") {
        let _ = frame.set_attribute("style", &format!("height: {height}px"));
    }
}

#[cfg(test)]
#[path = "../../test/pages/task.rs"]
mod tests;
