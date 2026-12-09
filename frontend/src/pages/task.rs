// The task page: one task of one run, its live log, artifacts and restart buttons.

use crate::{PageProps, cancel_run, fetch, follow, monotonic, top, view};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use gloo_net::http::Request;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

pub struct TaskPage {
    snapshot: Option<TaskSnapshot>,
    // The boss's clock when the snapshot arrived, and the browser's monotonic clock at that moment:
    // a running task's time counts up from there, whatever the browser's wall clock says.
    clock: (u64, f64),
    notice: Option<String>,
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
}

impl Component for TaskPage {
    type Message = TaskMsg;
    type Properties = PageProps;

    fn create(ctx: &Context<Self>) -> Self {
        let tick = ctx.link().callback(|()| TaskMsg::Tick);
        Self {
            snapshot: None,
            clock: (0, 0.0),
            notice: None,
            _tick: Interval::new(1_000, move || tick.emit(())),
            _stream: follow_task(ctx),
        }
    }

    // As WorkersPage.
    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        self._stream = follow_task(ctx);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            TaskMsg::Restart(url) => {
                let Some(snapshot) = &self.snapshot else {
                    return false;
                };
                let (stage, task) = (snapshot.stage.clone(), snapshot.task.name.clone());
                let link = ctx.link().clone();
                // Off to this task in the new run, to watch it run again.
                spawn_local(async move {
                    match fetch::<Run>(Request::post(&url).build()).await {
                        Ok(restart) => {
                            let page = match restart.task(&stage, &task) {
                                Some(t) => format!("/task/{}", t.id),
                                None => format!("/pipeline/{}", restart.pipeline),
                            };
                            crate::navigate(&page);
                        }
                        Err(e) => {
                            link.send_message(TaskMsg::Notice(format!("could not restart: {e}")))
                        }
                    }
                });
                return false;
            }
            TaskMsg::Live(live) => match *live {
                Live::Snapshot(snapshot) => {
                    self.clock = (snapshot.now, monotonic());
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
                let shown = self.snapshot.as_ref();
                return shown.is_some_and(|s| s.task.state == TaskState::Running);
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let (boss_then, then) = self.clock;
        // Whole milliseconds are plenty, and a clock that ran backwards counts as standing still.
        let now = boss_then + (monotonic() - then).max(0.0) as u64;
        let (crumbs, right, carried, artifacts, lines) = match &self.snapshot {
            Some(snapshot) => {
                let cancel = cancel_run(ctx.link().callback(TaskMsg::Notice));
                // Only a run that is over can be restarted.
                let button = match snapshot.run.state {
                    RunState::Running => view::cancel_button(&snapshot.run, &cancel),
                    _ => view::restart_buttons(
                        &snapshot.run,
                        &snapshot.stage,
                        &snapshot.task,
                        &ctx.link().callback(TaskMsg::Restart),
                    ),
                };
                let right = html! {
                    <>
                        { view::task_facts(&snapshot.task, now) }
                        { view::commit(&snapshot.run) }
                        { button }
                    </>
                };
                (
                    view::task_crumbs(snapshot),
                    right,
                    html! { <>{ view::carried(snapshot) }{ view::retention_note(snapshot) }</> },
                    view::artifacts(&snapshot.task, &snapshot.artifacts),
                    view::log(&snapshot.lines),
                )
            }
            None => (html! {}, html! {}, html! {}, html! {}, view::loading()),
        };
        html! {
            <>
                { top(crumbs, right, &self.notice) }
                { carried }
                { artifacts }
                // column-reverse makes the browser keep the newest lines in view while the user
                // is at the bottom, and leaves them alone once they scroll up.
                <main class="follow">{ lines }</main>
            </>
        }
    }
}

fn follow_task(ctx: &Context<TaskPage>) -> Option<crate::Followed> {
    let url = format!("/api/task/{}/events", ctx.props().id);
    let live = |live| TaskMsg::Live(Box::new(live));
    ctx.props()
        .shown
        .then(|| follow(ctx.link(), &url, live, TaskMsg::Notice))
}
