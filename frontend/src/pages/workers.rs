// The workers page: every worker the boss knows, up or down, and what runs on it.

use crate::{act, follow, monotonic, top, view};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use gloo_net::http::Request;
use serde_json::json;
use yew::prelude::*;

pub struct WorkersPage {
    snapshot: Option<WorkersSnapshot>,
    // As on the task page: the boss's clock at the snapshot, and the browser's monotonic one then.
    clock: (u64, f64),
    notice: Option<String>,
    // The worker the forget window asks about, while it is open.
    forgetting: Option<String>,
    _tick: Interval,
    _stream: Option<crate::Followed>,
}

pub enum WorkersMsg {
    Live(Live<WorkersSnapshot>),
    Notice(String),
    Tick,
    Add,
    AskForget(String),
    Cancel,
    Forget,
}

// Kept up once left, so coming back paints the workers at once.
impl Component for WorkersPage {
    type Message = WorkersMsg;
    type Properties = crate::PageProps;

    fn create(ctx: &Context<Self>) -> Self {
        let tick = ctx.link().callback(|()| WorkersMsg::Tick);
        Self {
            snapshot: None,
            clock: (0, 0.0),
            notice: None,
            forgetting: None,
            _tick: Interval::new(1_000, move || tick.emit(())),
            _stream: follow_workers(ctx),
        }
    }

    // Hidden, it lets go of its stream: a browser opens six connections to the boss, for all tabs.
    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        self._stream = follow_workers(ctx);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            WorkersMsg::AskForget(url) => self.forgetting = Some(url),
            WorkersMsg::Cancel => self.forgetting = None,
            WorkersMsg::Live(Live::Snapshot(snapshot)) => {
                self.clock = (snapshot.now, monotonic());
                self.snapshot = Some(snapshot);
                self.notice = None;
            }
            WorkersMsg::Live(Live::Event(event)) => {
                if let Some(snapshot) = &mut self.snapshot {
                    snapshot.apply(&event);
                }
            }
            WorkersMsg::Notice(text) => self.notice = Some(text),
            // Hidden, the clock moves nothing anyone sees; showing the page again renders it.
            WorkersMsg::Tick => return ctx.props().shown,
            WorkersMsg::Add => {
                let Some(url) =
                    gloo::dialogs::prompt("Worker url", Some("http://worker-host:7358"))
                else {
                    return false;
                };
                // The worker shows up through the live stream like any other change.
                let request = Request::post("/api/add-worker").json(&json!({ "url": url }));
                let notice = ctx.link().callback(WorkersMsg::Notice);
                act(request, "could not add it", notice);
                return false;
            }
            WorkersMsg::Forget => {
                let Some(url) = self.forgetting.take() else {
                    return false;
                };
                let request = Request::post("/api/forget-worker").json(&json!({ "url": url }));
                let notice = ctx.link().callback(WorkersMsg::Notice);
                act(request, "could not forget it", notice);
                // The window closes now; the worker leaves through the live stream.
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let (boss_then, then) = self.clock;
        let now = boss_then + (monotonic() - then).max(0.0) as u64;
        let link = ctx.link();
        let window = self.forgetting.as_ref().map(|url| {
            let cancel = link.callback(|_| WorkersMsg::Cancel);
            view::forget_window(url, cancel, link.callback(|_| WorkersMsg::Forget))
        });
        let forget = link.callback(WorkersMsg::AskForget);
        let body = (self.snapshot.as_ref())
            .map_or_else(view::loading, |s| view::workers(&s.workers, now, &forget));
        // Above the list, as on the users page: in the header, a phone had no room for it.
        html! {
            <>
                { top(html! {}, html! {}, &self.notice) }
                <main>
                    <div class="add">
                        <button class="primary" onclick={link.callback(|_| WorkersMsg::Add)}>{ "New Worker" }</button>
                    </div>
                    { body }
                </main>
                { for window }
            </>
        }
    }
}

fn follow_workers(ctx: &Context<WorkersPage>) -> Option<crate::Followed> {
    let url = "/api/workers/events";
    ctx.props()
        .shown
        .then(|| follow(ctx.link(), url, WorkersMsg::Live, WorkersMsg::Notice))
}
