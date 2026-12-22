// The workers page: every worker the boss knows, up or down, and what runs on it.

use crate::{
    BossClock, send,
    view::{self, Ask},
};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use gloo_net::http::Request;
use serde_json::json;
use std::collections::HashSet;
use yew::prelude::*;

pub struct WorkersPage {
    snapshot: Option<WorkersSnapshot>,
    // The boss's clock as of the snapshot, as on the task page.
    clock: BossClock,
    notice: Option<String>,
    // What a window asks before doing to a worker, while it is open.
    asking: Option<(Ask, String)>,
    // The workers a sweep was asked of and the boss has not answered for: until the worker says it
    // sweeps, its Sweep stays, and another press would be refused as one already under way.
    sweeps: HashSet<String>,
    _tick: Interval,
}

pub enum WorkersMsg {
    Live(Live<WorkersSnapshot>),
    Notice(String),
    // The boss answered what was posted for this worker.
    Answered(String),
    Tick,
    Add,
    Sweep(String),
    Ask(Option<(Ask, String)>),
    // Does what the window asked about.
    Confirm,
}

// Fed by the pipeline page's stream, the tab's one, from the start.
impl Component for WorkersPage {
    type Message = WorkersMsg;
    type Properties = crate::PageProps;

    fn create(ctx: &Context<Self>) -> Self {
        let tick = ctx.link().callback(|()| WorkersMsg::Tick);
        let live = ctx.link().callback(WorkersMsg::Live);
        crate::WORKERS.with(|cell| *cell.borrow_mut() = Some(live));
        Self {
            snapshot: None,
            clock: BossClock::default(),
            notice: None,
            asking: None,
            sweeps: HashSet::new(),
            _tick: Interval::new(1_000, move || tick.emit(())),
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            WorkersMsg::Ask(asking) => self.asking = asking,
            WorkersMsg::Live(Live::Snapshot(snapshot)) => {
                self.clock = BossClock::new(snapshot.now);
                self.snapshot = Some(snapshot);
                self.notice = None;
            }
            WorkersMsg::Live(Live::Event(event)) => {
                if let Some(snapshot) = &mut self.snapshot {
                    snapshot.apply(event);
                }
            }
            WorkersMsg::Notice(text) => self.notice = Some(text),
            WorkersMsg::Answered(url) => {
                self.sweeps.remove(&url);
                return false;
            }
            // Hidden, or before the workers came, the clock moves nothing anyone sees; showing the
            // page again renders it.
            WorkersMsg::Tick => return ctx.props().shown && self.snapshot.is_some(),
            WorkersMsg::Add => {
                let Some(url) =
                    gloo::dialogs::prompt("Worker url", Some("http://worker-host:7358"))
                else {
                    return false;
                };
                self.post(ctx, "/api/add-worker", url, "could not add it");
            }
            WorkersMsg::Sweep(url) if self.sweeps.contains(&url) => return false,
            WorkersMsg::Sweep(url) => {
                self.sweeps.insert(url.clone());
                self.post(ctx, "/api/sweep-worker", url, "could not sweep it");
            }
            // The window closes now.
            WorkersMsg::Confirm => match self.asking.take() {
                Some((Ask::Forget, url)) => {
                    self.post(ctx, "/api/forget-worker", url, "could not forget it");
                }
                // The boss answers once the worker has installed the binary, which waits for its
                // tasks; meanwhile the row says it is updating.
                Some((Ask::Update, url)) => {
                    self.post(ctx, "/api/update-worker", url, "could not update it");
                }
                None => return false,
            },
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let now = self.clock.now();
        let link = ctx.link();
        let window = self.asking.as_ref().map(|(ask, url)| {
            let cancel = link.callback(|_| WorkersMsg::Ask(None));
            let confirm = link.callback(|_| WorkersMsg::Confirm);
            view::ask_window(*ask, url, cancel, confirm)
        });
        let forget = link.callback(|url| WorkersMsg::Ask(Some((Ask::Forget, url))));
        let admin = crate::me().is_some_and(|me| me.role == Role::Admin);
        let sweep = admin.then(|| link.callback(WorkersMsg::Sweep));
        let update = admin.then(|| link.callback(|url| WorkersMsg::Ask(Some((Ask::Update, url)))));
        let body = (self.snapshot.as_ref()).map_or_else(view::loading, |s| {
            view::workers(&s.workers, now, &forget, sweep.as_ref(), update.as_ref())
        });
        // Above the list, as on the users page: in the header, a phone had no room for it.
        let main = html! {
            <>
                <div class="add">
                    <button class="primary" onclick={link.callback(|_| WorkersMsg::Add)}>{ "New Worker" }</button>
                </div>
                { body }
            </>
        };
        html! {
            <>
                { crate::plain(self.notice.as_deref(), main) }
                { for window }
            </>
        }
    }
}

impl WorkersPage {
    /// Posts worker `url` to `path`, telling the page `failed` and why if the boss refuses. What it
    /// changes, the worker added, swept, updated or forgotten, arrives through the live stream. A
    /// refusal before it goes: left up, it would read as this failing too.
    fn post(&mut self, ctx: &Context<Self>, path: &str, url: String, failed: &'static str) {
        self.notice = None;
        let request = Request::post(path).json(&json!({ "url": url }));
        let sent = async move { send(request).await.map_err(|e| format!("{failed}: {e}")) };
        crate::change(
            ctx.link(),
            sent,
            WorkersMsg::Notice,
            WorkersMsg::Answered(url),
        );
    }
}
