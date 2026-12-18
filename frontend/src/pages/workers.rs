// The workers page: every worker the boss knows, up or down, and what runs on it.

use crate::{BossClock, act, top, view};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use gloo_net::http::Request;
use serde_json::json;
use yew::prelude::*;

pub struct WorkersPage {
    snapshot: Option<WorkersSnapshot>,
    // The boss's clock as of the snapshot, as on the task page.
    clock: BossClock,
    notice: Option<String>,
    // The worker the forget window asks about, while it is open.
    forgetting: Option<String>,
    // The worker the update window asks about, while it is open.
    updating: Option<String>,
    _tick: Interval,
}

pub enum WorkersMsg {
    Live(Live<WorkersSnapshot>),
    Notice(String),
    Tick,
    Add,
    Forgetting(Option<String>),
    Forget,
    Sweep(String),
    Updating(Option<String>),
    Update,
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
            forgetting: None,
            updating: None,
            _tick: Interval::new(1_000, move || tick.emit(())),
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            WorkersMsg::Forgetting(url) => self.forgetting = url,
            WorkersMsg::Updating(url) => self.updating = url,
            WorkersMsg::Live(Live::Snapshot(snapshot)) => {
                self.clock = BossClock::new(snapshot.now);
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
            WorkersMsg::Sweep(url) => {
                // How it goes comes through the live stream, as the worker says.
                let request = Request::post("/api/sweep-worker").json(&json!({ "url": url }));
                let notice = ctx.link().callback(WorkersMsg::Notice);
                act(request, "could not sweep it", notice);
                return false;
            }
            WorkersMsg::Update => {
                let Some(url) = self.updating.take() else {
                    return false;
                };
                // The boss answers once the worker has installed the binary, which waits for its
                // tasks; meanwhile the row says it is updating, through the live stream.
                let request = Request::post("/api/update-worker").json(&json!({ "url": url }));
                let notice = ctx.link().callback(WorkersMsg::Notice);
                act(request, "could not update it", notice);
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
        let now = self.clock.now();
        let link = ctx.link();
        let forget_window = self.forgetting.as_ref().map(|url| {
            let cancel = link.callback(|_| WorkersMsg::Forgetting(None));
            view::forget_window(url, cancel, link.callback(|_| WorkersMsg::Forget))
        });
        let update_window = self.updating.as_ref().map(|url| {
            let cancel = link.callback(|_| WorkersMsg::Updating(None));
            view::update_window(url, cancel, link.callback(|_| WorkersMsg::Update))
        });
        let forget = link.callback(|url| WorkersMsg::Forgetting(Some(url)));
        let admin = crate::me().is_some_and(|me| me.role == Role::Admin);
        let sweep = admin.then(|| link.callback(WorkersMsg::Sweep));
        let update = admin.then(|| link.callback(|url| WorkersMsg::Updating(Some(url))));
        let body = (self.snapshot.as_ref()).map_or_else(view::loading, |s| {
            view::workers(&s.workers, now, &forget, sweep.as_ref(), update.as_ref())
        });
        // Above the list, as on the users page: in the header, a phone had no room for it.
        html! {
            <>
                { top(html! {}, html! {}, self.notice.as_deref()) }
                <main>
                    <div class="add">
                        <button class="primary" onclick={link.callback(|_| WorkersMsg::Add)}>{ "New Worker" }</button>
                    </div>
                    { body }
                </main>
                { for forget_window }
                { for update_window }
            </>
        }
    }
}
