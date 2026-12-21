// The task page: one task of one run, its live log, artifacts and restart buttons.

use crate::{BossClock, PageProps, Throttle, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::{
    events::EventListener,
    timers::callback::{Interval, Timeout},
    utils::window,
};
use gloo_net::http::Request;
use wasm_bindgen::JsCast;
use web_sys::MessageEvent;
use yew::prelude::*;

pub struct TaskPage {
    snapshot: Option<TaskSnapshot>,
    // The boss's clock as of the snapshot: a running task's time counts up from there.
    clock: BossClock,
    notice: Option<String>,
    // Whether the log has opened at the first failure it marks, which happens once.
    opened: bool,
    // Lines come every 20 ms while the task prints, and each redraw lays out the whole log again.
    redraw: Throttle<Timeout>,
    _tick: Interval,
    // The trace viewer's frame says how tall it has to be for none of its panes to scroll (see
    // core/scripts/trace.js).
    _frame: EventListener,
    _stream: Option<crate::Followed>,
}

pub enum TaskMsg {
    // Boxed: a snapshot is far bigger than a notice.
    Live(Box<Live<TaskSnapshot>>),
    Notice(String),
    Tick,
    // Draws the lines that came since the last time, if any.
    Redraw,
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
        Self {
            snapshot: None,
            clock: BossClock::default(),
            notice: None,
            opened: false,
            redraw: Throttle::every(ctx.link(), LOG_MS, || TaskMsg::Redraw),
            _tick: Interval::new(1_000, move || tick.emit(())),
            _frame: EventListener::new(&window(), "message", fit_frame),
            _stream: follow_task(ctx),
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
            TaskMsg::Restart(url) => {
                let request = Request::post(&url).build();
                let refused = |e: String| TaskMsg::Notice(format!("could not restart: {e}"));
                load(ctx.link(), request, TaskMsg::Restarted, refused);
                return false;
            }
            TaskMsg::Restarted(restart) => {
                if let Some(snapshot) = &self.snapshot {
                    crate::navigate(&restarted(&restart, &snapshot.stage, &snapshot.task.name));
                }
                return false;
            }
            TaskMsg::Live(live) => match *live {
                Live::Snapshot(snapshot) => {
                    self.clock = BossClock::new(snapshot.now);
                    self.snapshot = Some(snapshot);
                    self.notice = None;
                }
                Live::Event(event) => {
                    let now = draws_at_once(&event);
                    if let Some(snapshot) = &mut self.snapshot {
                        snapshot.apply(event);
                    }
                    return self.redraw.change(now);
                }
            },
            TaskMsg::Redraw => return self.redraw.over(),
            TaskMsg::Notice(text) => self.notice = Some(text),
            TaskMsg::Tick => {
                let task = self.snapshot.as_ref().map(|s| &s.task);
                return counts_up(task, ctx.props().shown);
            }
        }
        true
    }

    // A failed task's log opens at its first failed test, as the log names it, rather than at its
    // end. A task with a Playwright trace opens at the trace instead, which the log is under.
    fn rendered(&mut self, _ctx: &Context<Self>, _first_render: bool) {
        // Nothing is marked, nor will be until the task names its failures: no need to look.
        let marked = (self.snapshot.as_ref())
            .is_some_and(|s| !s.failures.is_empty() && s.playwright_trace.is_none());
        if self.opened || !marked {
            return;
        }
        // A task page is the only one with a log.
        if let Ok(Some(first)) = gloo::utils::document().query_selector(".log .failure") {
            first.scroll_into_view();
            self.opened = true;
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let Some(snapshot) = &self.snapshot else {
            // Under why there is no task to show (there is no such task, or no boss), the way on.
            let body = match self.notice {
                Some(_) => html! { <a href="/">{ "Back to Pipelines" }</a> },
                None => view::loading(),
            };
            return crate::plain(self.notice.as_deref(), body);
        };
        // Only a run that is over can be restarted.
        let button = match snapshot.run.state {
            RunState::Running => view::cancel_button(
                &snapshot.run,
                &cancel_run(ctx.link().callback(TaskMsg::Notice)),
            ),
            _ => view::restart_buttons(
                &snapshot.run,
                snapshot.pipeline.as_ref(),
                &snapshot.stage,
                &snapshot.task,
                &ctx.link().callback(TaskMsg::Restart),
            ),
        };
        let files = crate::artifacts_of(&snapshot.task);
        let log = view::log(&snapshot.lines, &snapshot.failures);
        let now = self.clock.now();
        let right = html! {
            <>
                { view::task_facts(snapshot.worker.as_deref(), &snapshot.task, now) }
                { view::commit(&snapshot.run) }
                { button }
            </>
        };
        html! {
            <>
                { top(view::task_crumbs(snapshot), right, self.notice.as_deref()) }
                { view::carried(snapshot) }
                { view::retention_note(snapshot) }
                // A Playwright trace is all a task shows but its log, under it. Without one, the
                // log follows its newest line.
                if let Some(trace) = &snapshot.playwright_trace {
                    <main>
                        { view::playwright_trace(&files, trace) }
                        { log }
                    </main>
                } else {
                    { view::artifacts(&files, &snapshot.artifacts) }
                    <main class="follow">{ log }</main>
                }
            </>
        }
    }
}

/// Where to go once `restart` has started: this task, `stage.task`, in the new run, to watch it run
/// again, or the grid of the new run's pipeline where the run has no such task.
fn restarted(restart: &Run, stage: &str, task: &str) -> String {
    match restart.task(stage, task) {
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
