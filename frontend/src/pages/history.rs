// The history page: every run of a pipeline that had a task of this name, each a link to the task's
// page in that run.

use crate::{BossClock, follow, top, view};
use bettertest_shared::*;
use gloo::timers::callback::Interval;
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::js_sys::Date;
use yew::prelude::*;

/// What the URL names, and whether the page is in sight.
#[derive(Properties, PartialEq)]
pub struct HistoryProps {
    pub pipeline: String,
    // As the URL has it, percent-encoded; the snapshot says it as people read it.
    pub task: String,
    // `?before=`: the task run to list the older ones than, rather than the newest.
    pub before: Option<String>,
    pub shown: bool,
}

pub struct HistoryPage {
    snapshot: Option<HistorySnapshot>,
    // The boss's clock as of the snapshot, as on the task page.
    clock: BossClock,
    notice: Option<String>,
    _tick: Interval,
    _stream: Option<crate::Followed>,
}

pub enum HistoryMsg {
    Live(Live<HistorySnapshot>),
    Notice(String),
    Tick,
    Renamed,
}

impl Component for HistoryPage {
    type Message = HistoryMsg;
    type Properties = HistoryProps;

    fn create(ctx: &Context<Self>) -> Self {
        let tick = ctx.link().callback(|()| HistoryMsg::Tick);
        let renamed = ctx.link().callback(|()| HistoryMsg::Renamed);
        crate::RENAMED.with(|cell| *cell.borrow_mut() = Some(renamed));
        Self {
            snapshot: None,
            clock: BossClock::default(),
            notice: None,
            _tick: Interval::new(1_000, move || tick.emit(())),
            _stream: follow_history(ctx),
        }
    }

    // Out of sight, it lets go of its stream, as a task page does.
    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        self._stream = follow_history(ctx);
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            HistoryMsg::Live(Live::Snapshot(snapshot)) => {
                self.clock = BossClock::new(snapshot.now);
                self.snapshot = Some(snapshot);
                self.notice = None;
            }
            HistoryMsg::Live(Live::Event(event)) => {
                if let Some(snapshot) = &mut self.snapshot {
                    snapshot.apply(event);
                }
            }
            HistoryMsg::Notice(text) => self.notice = Some(text),
            // A second passing changes only how long a running task has been at it.
            HistoryMsg::Tick => {
                let mut tasks = self
                    .snapshot
                    .iter()
                    .flat_map(|s| &s.runs)
                    .flat_map(|r| &r.tasks);
                return ctx.props().shown && tasks.any(|task| task.state == TaskState::Running);
            }
            HistoryMsg::Renamed => {}
        }
        true
    }

    fn view(&self, _ctx: &Context<Self>) -> Html {
        let Some(snapshot) = &self.snapshot else {
            return crate::no_data(self.notice.as_deref());
        };
        html! {
            <>
                { top(view::history_crumbs(snapshot), html! {}, self.notice.as_deref()) }
                <main>{ view::history(snapshot, self.clock.now(), local_time) }</main>
            </>
        }
    }
}

fn follow_history(ctx: &Context<HistoryPage>) -> Option<crate::Followed> {
    let props = ctx.props();
    props.shown.then(|| {
        let before = props.before.as_ref().map(|task| format!("?before={task}"));
        let url = format!(
            "/api{}/events{}",
            view::history_href(&props.pipeline, &props.task),
            before.unwrap_or_default()
        );
        let missing = Some("There is no such pipeline or task.");
        follow(
            ctx.link(),
            &url,
            HistoryMsg::Live,
            HistoryMsg::Notice,
            missing,
        )
    })
}

/// "2026-12-30 14:03", in the browser's time zone.
fn local_time(ms: u64) -> String {
    let date = Date::new(&JsValue::from_f64(ms as f64));
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date(),
        date.get_hours(),
        date.get_minutes()
    )
}
