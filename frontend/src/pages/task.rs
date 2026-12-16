// The task page: one task of one run, its live log, artifacts and restart buttons.

use crate::{BossClock, PageProps, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use gloo_net::http::Request;
use yew::prelude::*;

pub struct TaskPage {
    snapshot: Option<TaskSnapshot>,
    // The boss's clock as of the snapshot: a running task's time counts up from there.
    clock: BossClock,
    notice: Option<String>,
    // Whether the log has opened at the first failure it marks, which happens once.
    opened: bool,
    _tick: Interval,
    _stream: Option<crate::Followed>,
}

pub enum TaskMsg {
    // Boxed: a snapshot is far bigger than a notice.
    Live(Box<Live<TaskSnapshot>>),
    Notice(String),
    Tick,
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
            _tick: Interval::new(1_000, move || tick.emit(())),
            _stream: follow_task(ctx),
        }
    }

    // Out of sight, it lets go of its stream: a browser opens six connections to the boss, for all
    // its tabs.
    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        self._stream = follow_task(ctx);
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
            // Off to this task in the new run, to watch it run again.
            TaskMsg::Restarted(restart) => {
                let Some(snapshot) = &self.snapshot else {
                    return false;
                };
                let page = match restart.task(&snapshot.stage, &snapshot.task.name) {
                    Some(t) => format!("/task/{}", t.id),
                    None => format!("/pipeline/{}", restart.pipeline),
                };
                crate::navigate(&page);
                return false;
            }
            TaskMsg::Live(live) => match *live {
                Live::Snapshot(snapshot) => {
                    self.clock = BossClock::new(snapshot.now);
                    self.snapshot = Some(snapshot);
                    self.notice = None;
                }
                Live::Event(event) => {
                    if let Some(snapshot) = &mut self.snapshot {
                        snapshot.apply(&event);
                    }
                }
            },
            TaskMsg::Notice(text) => self.notice = Some(text),
            // Only a running task's time changes.
            TaskMsg::Tick => {
                return (self.snapshot.as_ref())
                    .is_some_and(|s| s.task.state == TaskState::Running);
            }
        }
        true
    }

    // A failed task's log opens at its first failed test, as the log names it, rather than at its
    // end. A task with a Playwright report opens at the report instead, which the log is under.
    fn rendered(&mut self, _ctx: &Context<Self>, _first_render: bool) {
        let report = (self.snapshot.as_ref()).is_some_and(|s| s.playwright_test.is_some());
        if self.opened || report {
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
            return html! {
                <>
                    { top(html! {}, html! {}, self.notice.as_deref()) }
                    <main>{ body }</main>
                </>
            };
        };
        // Only a run that is over can be restarted.
        let button = match snapshot.run.state {
            RunState::Running => view::cancel_button(
                &snapshot.run,
                &cancel_run(ctx.link().callback(TaskMsg::Notice)),
            ),
            _ => view::restart_buttons(
                &snapshot.run,
                &snapshot.stage,
                &snapshot.task,
                &ctx.link().callback(TaskMsg::Restart),
            ),
        };
        let files = crate::artifacts_of(&snapshot.task);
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
                { view::artifacts(&files, &snapshot.artifacts) }
                // A Playwright report fills what shows of the page, with the log under it. With
                // none, the log follows its newest line.
                if let Some(test) = &snapshot.playwright_test {
                    <main>
                        { view::playwright_test(&files, test) }
                        { view::log(&snapshot.lines, &snapshot.failures) }
                    </main>
                } else {
                    <main class="follow">{ view::log(&snapshot.lines, &snapshot.failures) }</main>
                }
            </>
        }
    }
}

fn follow_task(ctx: &Context<TaskPage>) -> Option<crate::Followed> {
    let url = format!("/api/task/{}/events", ctx.props().id);
    let live = |live| TaskMsg::Live(Box::new(live));
    ctx.props().shown.then(|| {
        follow(
            ctx.link(),
            &url,
            live,
            TaskMsg::Notice,
            Some("There is no such task."),
        )
    })
}
