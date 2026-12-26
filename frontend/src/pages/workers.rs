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
    terminal: Option<String>,
    _tick: Interval,
}

pub enum WorkersMsg {
    Live(Live<WorkersSnapshot>),
    Notice(String),
    // The boss answered what was posted for this worker.
    Answered(String),
    Tick,
    Add,
    Toggle(String, bool),
    Sweep(String),
    Ask(Option<(Ask, String)>),
    Terminal(Option<String>),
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
            terminal: None,
            _tick: Interval::new(1_000, move || tick.emit(())),
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            WorkersMsg::Ask(asking) => self.asking = asking,
            WorkersMsg::Terminal(url) => self.terminal = url,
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
                let Some(key) = gloo::dialogs::prompt(
                    "Worker key: the one in /var/tmp/bettertest/worker-key on its machine",
                    None,
                ) else {
                    return false;
                };
                let added = json!({ "url": url, "key": key });
                self.post_body(ctx, "/api/add-worker", added, url, "could not add it");
            }
            WorkersMsg::Toggle(url, disabled) => {
                let body = json!({ "url": url, "disabled": disabled });
                let failed = if disabled {
                    "could not disable it"
                } else {
                    "could not enable it"
                };
                self.post_body(ctx, "/api/set-worker-disabled", body, url, failed);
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
        let toggle = link.callback(|(url, disabled)| WorkersMsg::Toggle(url, disabled));
        let forget = link.callback(|url| WorkersMsg::Ask(Some((Ask::Forget, url))));
        let admin = crate::me().is_some_and(|me| me.role == Role::Admin);
        let sweep = admin.then(|| link.callback(WorkersMsg::Sweep));
        let update = admin.then(|| link.callback(|url| WorkersMsg::Ask(Some((Ask::Update, url)))));
        let terminal = admin.then(|| link.callback(|url| WorkersMsg::Terminal(Some(url))));
        let body = (self.snapshot.as_ref()).map_or_else(view::loading, |s| {
            view::workers(
                &s.workers,
                now,
                &toggle,
                &forget,
                sweep.as_ref(),
                update.as_ref(),
                terminal.as_ref(),
            )
        });
        let terminal_window = self.terminal.as_ref().map(|url| {
            let worker =
                (self.snapshot.as_ref()).and_then(|s| s.workers.iter().find(|w| &w.url == url));
            let title = worker.map_or(url.as_str(), view::worker_name).to_string();
            let close = link.callback(|_| WorkersMsg::Terminal(None));
            html! { <TerminalWindow url={url.clone()} {title} {close} /> }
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
                { for terminal_window }
            </>
        }
    }
}

impl WorkersPage {
    /// Posts worker `url` to `path`, telling the page `failed` and why if the boss refuses. What it
    /// changes, the worker added, swept, updated or forgotten, arrives through the live stream. A
    /// refusal before it goes: left up, it would read as this failing too.
    fn post(&mut self, ctx: &Context<Self>, path: &str, url: String, failed: &'static str) {
        self.post_body(ctx, path, json!({ "url": url }), url, failed);
    }

    /// Posts `body`, for worker `url`, to `path`, as `post` does.
    fn post_body(
        &mut self,
        ctx: &Context<Self>,
        path: &str,
        body: serde_json::Value,
        url: String,
        failed: &'static str,
    ) {
        self.notice = None;
        let request = Request::post(path).json(&body);
        let sent = async move { send(request).await.map_err(|e| format!("{failed}: {e}")) };
        crate::change(
            ctx.link(),
            sent,
            WorkersMsg::Notice,
            WorkersMsg::Answered(url),
        );
    }
}

#[derive(Properties, PartialEq)]
struct TerminalProps {
    url: String,
    title: String,
    close: Callback<MouseEvent>,
}

struct TerminalWindow {
    host: NodeRef,
    // The host as it was opened: a node ref is empty by the time the window is dropped.
    opened: Option<web_sys::Element>,
}

impl Component for TerminalWindow {
    type Message = ();
    type Properties = TerminalProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            host: NodeRef::default(),
            opened: None,
        }
    }

    fn rendered(&mut self, ctx: &Context<Self>, first_render: bool) {
        if first_render && let Some(el) = self.host.cast::<web_sys::Element>() {
            crate::open_terminal(&el, &ctx.props().url);
            self.opened = Some(el);
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        html! {
            <div class="backdrop">
                <div class="window terminal-window" role="dialog" aria-modal="true" aria-label={format!("Terminal {}", ctx.props().title)}>
                    <div class="terminal-bar">
                        <h2>{ format!("Terminal — {}", ctx.props().title) }</h2>
                        <span class="terminal-status">{ "connecting" }</span>
                        <button class="small terminal-close" onclick={ctx.props().close.clone()}>{ "Close" }</button>
                    </div>
                    <div class="terminal-host" ref={self.host.clone()}></div>
                </div>
            </div>
        }
    }
}

impl Drop for TerminalWindow {
    fn drop(&mut self) {
        if let Some(el) = &self.opened {
            crate::close_terminal(el);
        }
    }
}
