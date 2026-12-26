// The pipeline page: the run grid, newest run on top, with New Run and the pipeline tabs. With
// ?run=<id>, what the tasks of that run came to instead of the grid, under the pipedef's views.
// One page stays mounted across pipelines and holds them all, live, from the tab's one stream (the
// URL's first), so a tab paints from memory. A grid shows its header, is measured, then gets its
// rows, before the browser paints (not_browser_env).

use crate::{Throttle, act, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::{
    events::{EventListener, EventListenerOptions},
    render::{AnimationFrame, request_animation_frame},
    timers::callback::Timeout,
    utils::{document, window},
};
use gloo_net::http::Request;
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc, sync::Arc};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::js_sys;
use web_sys::{Element, HtmlElement, KeyboardEvent, Node, WheelEvent};
use yew::prelude::*;

pub struct PipelinePage {
    // Every pipeline loaded so far, by name.
    pipelines: HashMap<String, PipelineSnapshot>,
    // How each pipeline's grid lays out at the width it has now, once measured. Until the one on
    // screen is, its grid is only its header: the rows go in after, laid out once, rather than
    // laid out and then restyled for the measured layout.
    layouts: HashMap<String, view::GridLayout>,
    // The pipeline on screen. Behind the URL while the one a tab chose loads.
    shown: Option<String>,
    // Every pipeline the boss has, as its newest snapshot lists them: the tabs, and how a URL
    // naming one it lacks is told from one still loading. None until the boss has said.
    names: Option<Vec<String>>,
    notice: Option<String>,
    // The run whose results show and the one before it, where the pipeline's snapshot lacks either,
    // from a stream of their own (see follow_run).
    older: Vec<Arc<Run>>,
    older_stream: Option<crate::Followed>,
    // Why that stream has no run to show.
    no_run: Option<String>,
    // The views of the run whose results show, once the boss has drawn them.
    views: Vec<view::View>,
    // A new size, font or pipedef may move a column; nothing else does. (A pipeline not yet measured is
    // measured whatever this says: see rendered.)
    measure: bool,
    grid: NodeRef,
    // The run whose results show instead of the grid.
    run: Option<String>,
    // Over the packed run a right click opened it on: its tasks, side by side (see RunRow).
    popup: Rc<Popup>,
    // A press or Escape anywhere may close the popup (see Popup::pressed and Popup::key).
    _press: EventListener,
    _keys: EventListener,
    _resize: EventListener,
    _fonts: EventListener,
    all: Option<crate::Followed>,
    // Live events drawn at most once a second (see Redraw).
    redraw: Throttle<Timeout>,
}

pub enum PipelineMsg {
    All(Live<Part>),
    // From the stream of a run the snapshot lacks: it and the one before it, or why there is none.
    Older(Live<Vec<Arc<Run>>>),
    NoRun(String),
    Notice(String),
    // The run the views were drawn for, so a late reply cannot land on another.
    Views(String, Vec<view::View>),
    StartRun,
    // How the named pipeline's grid lays out, measured on screen or off.
    Measured(String, view::GridLayout),
    Resized,
    // Draws the live events since the last time, if any. A run of SQLite's 1520 tasks has ten a
    // second, and drawn one by one, each laying out the grid again, they kept the browser busy all
    // the time and froze it for seconds.
    Redraw,
}

impl Component for PipelinePage {
    type Message = PipelineMsg;
    type Properties = crate::PageProps;

    fn create(ctx: &Context<Self>) -> Self {
        let link = ctx.link();
        let resized = link.callback(|()| PipelineMsg::Resized);
        // Names are measured in the embedded font, which may arrive after the first render.
        let fonts_loaded = resized.clone();
        let fonts = document().fonts();
        let popup = Rc::<Popup>::default();
        let (pressed, keyed) = (popup.clone(), popup.clone());
        Self {
            pipelines: HashMap::new(),
            layouts: HashMap::new(),
            shown: None,
            // A document naming no first pipeline came from a boss with none, which no snapshot
            // will say.
            names: crate::first().is_none().then(Vec::new),
            notice: None,
            older: vec![],
            older_stream: None,
            no_run: None,
            views: vec![],
            measure: true,
            grid: NodeRef::default(),
            run: ctx.props().run.clone(),
            popup,
            _press: EventListener::new(&document(), "pointerdown", move |e| pressed.pressed(e)),
            _keys: EventListener::new(&document(), "keydown", move |e| keyed.key(e)),
            _resize: EventListener::new(&window(), "resize", move |_| resized.emit(())),
            _fonts: EventListener::new(&fonts, "loadingdone", move |_| fonts_loaded.emit(())),
            all: follow_all(ctx),
            redraw: Throttle::every(link, REDRAW_MS, || PipelineMsg::Redraw),
        }
    }

    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        if ctx.props().live != old.live {
            self.all = follow_all(ctx);
        }
        let props = ctx.props();
        if (&props.id, &props.run) == (&old.id, &old.run) {
            self.follow_run(ctx);
            // Drawn and measured while hidden, the page shows as it is.
            return false;
        }
        self.settle(ctx);
        // settle opens the URL's run as it switches pipelines. Back on the one still on screen
        // while another loaded (a run id clicked on its grid meanwhile), it switches nothing.
        if self.shown.as_ref() == Some(&props.id) && self.run != props.run {
            self.open_run(ctx);
        }
        true
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            PipelineMsg::All(Live::Snapshot(Part::Pipeline(snapshot))) => {
                // The stream says the page's pipeline anew: whatever went wrong with it is over.
                if snapshot.name == ctx.props().id {
                    self.notice = None;
                }
                self.keep(snapshot);
                self.settle(ctx);
                self.follow_run(ctx);
            }
            PipelineMsg::All(Live::Snapshot(Part::Workers(workers))) => {
                crate::to_workers(Live::Snapshot(workers));
                return false;
            }
            PipelineMsg::All(Live::Event(event)) => {
                let Some((name, _)) = event.run() else {
                    crate::to_workers(Live::Event(event));
                    return false;
                };
                let shown = self.shown.as_deref() == Some(name);
                if let Some(snapshot) = self.pipelines.get_mut(name) {
                    snapshot.apply(&event);
                }
                // A new run may push the one whose results show out of the snapshot.
                if shown {
                    self.follow_run(ctx);
                }
                // Views drawn while the run ran showed it unfinished.
                if shown
                    && let (bettertest_shared::Event::RunFinished { run, .. }, Some(id)) =
                        (&event, &self.run)
                    && run.to_string() == *id
                {
                    draw_views(ctx.link(), id);
                }
                return shown && self.redraw.change(false);
            }
            PipelineMsg::Older(Live::Snapshot(runs)) => {
                let showed = self.results().is_some();
                self.older = runs;
                self.no_run = None;
                if !showed && let Some(run) = &self.run {
                    draw_views(ctx.link(), run);
                }
            }
            PipelineMsg::Older(Live::Event(event)) => {
                for run in &mut self.older {
                    Arc::make_mut(run).apply(&event);
                }
                return self.redraw.change(false);
            }
            PipelineMsg::NoRun(why) => self.no_run = Some(why),
            PipelineMsg::Redraw => return self.redraw.over(),
            PipelineMsg::Notice(text) => self.notice = Some(text),
            PipelineMsg::Views(run, views) => {
                if self.run.as_ref() != Some(&run) {
                    return false;
                }
                self.views = views;
            }
            PipelineMsg::Measured(name, layout) => {
                self.layouts.insert(name, layout);
                // Measured again: only as wide as it is now may the grid name its tasks. And hidden (see
                // style.css), its rows would wait to be laid out until it shows; measuring does it now.
                self.measure = true;
            }
            PipelineMsg::Resized => {
                // The others were measured at the old size: each is measured again before it shows.
                self.layouts
                    .retain(|name, _| Some(name) == self.shown.as_ref());
                self.measure = true;
            }
            // A refusal left up would read as this run failing to start too.
            PipelineMsg::StartRun => {
                self.notice = None;
                let request = Request::post(&format!("/api/start-run/{}", ctx.props().id)).build();
                let notice = ctx.link().callback(PipelineMsg::Notice);
                act(request, "could not start a run", notice);
            }
        }
        true
    }

    fn rendered(&mut self, ctx: &Context<Self>, _first_render: bool) {
        let (Some(grid), Some(name)) = (self.grid.cast::<Element>(), &self.shown) else {
            return;
        };
        let old = self.layouts.get(name);
        if !std::mem::take(&mut self.measure) && old.is_some() {
            return;
        }
        let layout = measure_grid(&grid);
        if moved(old, &layout) {
            ctx.link()
                .send_message(PipelineMsg::Measured(name.clone(), layout));
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let id = &ctx.props().id;
        let lacked = self.lacks(id);
        // A run's results start no run: one started there would not show.
        let mut actions = html! {
            if self.run.is_none() && !lacked {
                <button class="primary" onclick={ctx.link().callback(|_| PipelineMsg::StartRun)}>{ "New Run" }</button>
            }
        };
        let shown = self.shown.as_ref().and_then(|n| self.pipelines.get(n));
        let current = shown.map_or(id, |snapshot| &snapshot.name);
        let tabs = (self.names.as_ref()).map(|names| view::tabs(names, current));
        let mut crumbs = html! {};
        // The grid stays behind a run's results, drawn and scrolled, so going back to it only shows
        // it. Each run's results scroll in a main of their own, which opens at the top.
        let results = shown.and(self.run.as_ref()).map(|id| {
            let results = match self.results() {
                Some((run, before)) => {
                    crumbs = view::run_crumb(run);
                    actions = view::commit(run);
                    let figure = |figure: &serde_json::Value| {
                        html! { <Figure figure={figure.to_string()} /> }
                    };
                    let cancel = cancel_run(ctx.link().callback(PipelineMsg::Notice));
                    let pipeline = self
                        .pipelines
                        .get(self.shown.as_deref().unwrap_or(""))
                        .and_then(|s| s.pipeline.as_deref().ok());
                    view::results(
                        run,
                        before,
                        &cancel,
                        view::views(&self.views, figure),
                        pipeline,
                    )
                }
                None => self
                    .no_run
                    .as_deref()
                    .map_or_else(view::loading, view::notice),
            };
            html! { <main key={id.as_str()}>{ results }</main> }
        });
        // Each pipeline laid out so far keeps its grid, hidden but the one on screen, so going back
        // to its tab only shows it: drawing 50 rows of SQLite's 1,521 tasks again took 0.7 s.
        let grids: Html = match shown {
            None if lacked => {
                html! { <main>{ view::notice(&format!("no pipeline named {id}")) }</main> }
            }
            None => html! { <main>{ view::loading() }</main> },
            Some(on_screen) => {
                let names: std::collections::BTreeSet<&String> =
                    self.layouts.keys().chain([&on_screen.name]).collect();
                (names
                    .into_iter()
                    .filter_map(|name| self.pipelines.get(name)))
                .map(|snapshot| {
                    let shown = snapshot.name == on_screen.name;
                    let node = if shown {
                        self.grid.clone()
                    } else {
                        NodeRef::default()
                    };
                    // Hidden, it still lays out (main[hidden] in style.css): only aria-hidden keeps
                    // it from being a second, empty main to a screen reader.
                    let hidden = !shown || results.is_some();
                    html! {
                        <main key={snapshot.name.as_str()} {hidden} aria-hidden={hidden.then_some("true")} onscroll={self.popup.on(|p| p.hide())}>
                            { self.draw_grid(snapshot, &node) }
                        </main>
                    }
                })
                .collect()
            }
        };
        html! {
            <>
                { top(crumbs, actions, self.notice.as_deref()) }
                { grids }
                // One child, there or not: Yew matches unkeyed children by place, counting from the
                // end, and would take the grid's main for the results' and make it anew.
                { results.unwrap_or_default() }
                { for tabs }
                { self.popup.view() }
            </>
        }
    }
}

impl PipelinePage {
    /// The grid of `snapshot`'s pipeline, its rows once it is measured.
    fn draw_grid(&self, snapshot: &PipelineSnapshot, node: &NodeRef) -> Html {
        let pipeline = match &snapshot.pipeline {
            Ok(pipeline) => pipeline,
            Err(e) => return view::notice(&format!("the pipedef does not parse:\n{e}")),
        };
        let layout = self.layouts.get(&snapshot.name);
        let rows = layout.into_iter().flat_map(|layout| {
            snapshot.runs.iter().map(|run| {
                let packing = view::packing(layout.width, run.tasks.len());
                html! {
                    <RunRow key={run.id.to_string()} run={run.clone()} {packing} popup={self.popup.clone()} />
                }
            })
        });
        view::grid(
            pipeline,
            layout.unwrap_or(&view::GridLayout::default()),
            html! { { for rows } },
            node,
        )
    }

    /// Holds `snapshot` in place of what the page had of its pipeline, and lets go of the
    /// pipelines the boss no longer has.
    fn keep(&mut self, snapshot: PipelineSnapshot) {
        let has = |name: &String| snapshot.pipelines.contains(name);
        self.pipelines.retain(|name, _| has(name));
        self.layouts.retain(|name, _| has(name));
        self.names = Some(snapshot.pipelines.clone());
        let name = snapshot.name.clone();
        let old = self.pipelines.get(&name);
        // Another pipedef lays out another way. The one on screen is measured again as it renders.
        let other = old.is_some_and(|old| old.pipeline != snapshot.pipeline);
        self.measure |= other;
        if other && self.shown.as_ref() != Some(&name) {
            self.layouts.remove(&name);
        }
        // Unchanged, the rows on screen stay as they are rather than render again.
        if old != Some(&snapshot) {
            self.pipelines.insert(name, snapshot);
        }
    }

    /// Shows the pipeline the URL names once it has loaded. Until then the grid that is up stays,
    /// unless the boss has no such pipeline.
    fn settle(&mut self, ctx: &Context<Self>) {
        let id = &ctx.props().id;
        if self.lacks(id) {
            self.shown = None;
            return;
        }
        if self.shown.as_ref() == Some(id) || !self.pipelines.contains_key(id) {
            return;
        }
        self.shown = Some(id.clone());
        self.notice = None;
        self.open_run(ctx);
    }

    /// Whether the boss has said it has no pipeline named `id`.
    fn lacks(&self, id: &str) -> bool {
        (self.names.as_ref()).is_some_and(|names| !names.iter().any(|name| name == id))
    }

    /// Shows the results of the run the URL names, if any, or the grid.
    fn open_run(&mut self, ctx: &Context<Self>) {
        self.run = ctx.props().run.clone();
        // The pointer that clicked a run is no longer over it.
        self.popup.hide();
        self.views.clear();
        self.older.clear();
        self.older_stream = None;
        self.no_run = None;
        self.follow_run(ctx);
        // A run the snapshot lacks has them drawn once it loads.
        if let (Some(run), Some(_)) = (&self.run, self.results()) {
            draw_views(ctx.link(), run);
        }
    }

    /// Follows the run whose results show, and the one before it, while the page is in sight and
    /// the pipeline's snapshot lacks either.
    fn follow_run(&mut self, ctx: &Context<Self>) {
        let snapshot = self.shown.as_ref().and_then(|n| self.pipelines.get(n));
        let lacked = (snapshot.zip(self.run.as_ref()))
            .filter(|(snapshot, id)| ctx.props().shown && lacks(&snapshot.runs, id));
        let Some((snapshot, id)) = lacked else {
            self.older_stream = None;
            return;
        };
        if self.older_stream.is_none() {
            let url = format!("/api/pipeline/{}/run/{id}/events", snapshot.name);
            let missing = Some("There is no such run of this pipeline.");
            let (live, no_run) = (PipelineMsg::Older, PipelineMsg::NoRun);
            self.older_stream = Some(follow(ctx.link(), &url, live, no_run, missing));
        }
    }

    /// The run whose results show and the one to compare it with, once loaded: the snapshot's, or
    /// where it lacks either, those of the run's own stream.
    fn results(&self) -> Option<(&Run, Option<&Run>)> {
        let snapshot = self.pipelines.get(self.shown.as_ref()?)?;
        let id = self.run.as_ref()?;
        match and_before(&snapshot.runs, id) {
            Some((run, Some(before))) => Some((run, Some(before))),
            recent => and_before(&self.older, id).or(recent),
        }
    }
}

/// Whether the grid lays out as `new` rather than as it did, `old` (None: never measured). Only a
/// real change renders again, so measuring settles after one round.
fn moved(old: Option<&view::GridLayout>, new: &view::GridLayout) -> bool {
    old.is_none_or(|old| {
        (new.names.sine - old.names.sine).abs() > 0.001
            || (new.names.height - old.names.height).abs() > 1.0
            || new.width != old.width
    })
}

/// Run `id` of `runs` (newest first), and the newest run older than it that is over, to compare
/// it with. None when `runs` lacks it.
fn and_before<'a>(runs: &'a [Arc<Run>], id: &str) -> Option<(&'a Run, Option<&'a Run>)> {
    let mut runs = runs.iter().skip_while(|run| run.id.to_string() != id);
    let run = runs.next()?;
    let before = runs.find(|run| run.state != RunState::Running);
    Some((run, before.map(|run| &**run)))
}

/// Whether `runs`, a pipeline's newest, lack run `id` or may lack the one before it: fewer than
/// RECENT_RUNS are all there are.
fn lacks(runs: &[Arc<Run>], id: &str) -> bool {
    and_before(runs, id).is_none_or(|(_, before)| before.is_none() && runs.len() == RECENT_RUNS)
}

/// How long live events wait to be drawn, together: a second's worth is one layout of the grid.
const REDRAW_MS: u32 = 1000;

/// How the grid `root` lays out, from its width and its names' sizes. Rotation leaves offset sizes
/// alone, so these are the flat sizes whatever the angle.
fn measure_grid(root: &Element) -> view::GridLayout {
    let ids: f64 = (elements(root, ".head .run").iter())
        .map(|ids| ids.get_bounding_client_rect().width())
        .sum();
    let width = root.get_bounding_client_rect().width() - ids;
    let names = elements(root, ".head .task span");
    let labels: Vec<f64> = (names.iter()).map(|n| n.offset_width().into()).collect();
    let line = names.first().map_or(0.0, |n| n.offset_height().into());
    view::GridLayout {
        names: view::label_layout(width, &labels, line),
        width,
    }
}

/// The elements under `root` that `selector` finds.
fn elements(root: &Element, selector: &str) -> Vec<HtmlElement> {
    let Ok(list) = root.query_selector_all(selector) else {
        return vec![];
    };
    (0..list.length())
        .filter_map(|i| list.item(i)?.dyn_into().ok())
        .collect()
}

/// The tab's stream, when the page is live: the workers, then every pipeline, the page's first.
fn follow_all(ctx: &Context<PipelinePage>) -> Option<crate::Followed> {
    let url = format!("/api/events?first={}", ctx.props().id);
    ctx.props().live.then(|| {
        follow(
            ctx.link(),
            &url,
            PipelineMsg::All,
            PipelineMsg::Notice,
            None,
        )
    })
}

/// Asks the boss to draw the views of run `run`, for its results.
fn draw_views(link: &yew::html::Scope<PipelinePage>, run: &str) {
    let request = Request::get(&format!("/api/run/{run}/views")).build();
    let run = run.to_string();
    let drawn = move |views| PipelineMsg::Views(run, views);
    load(link, request, drawn, |e| {
        PipelineMsg::Notice(format!("no views: {e}"))
    });
}

/// A Plotly figure, drawn by plotly.js into a div of its own.
#[derive(Default)]
struct Figure {
    node: NodeRef,
}

#[derive(Properties, PartialEq)]
struct FigureProps {
    // The figure as JSON: its data and layout.
    figure: String,
}

impl Component for Figure {
    type Message = ();
    type Properties = FigureProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self::default()
    }

    fn view(&self, _ctx: &Context<Self>) -> Html {
        html! { <div class="figure" ref={self.node.clone()}></div> }
    }

    fn rendered(&mut self, ctx: &Context<Self>, _first_render: bool) {
        if let Some(element) = self.node.cast::<Element>() {
            crate::plot(&element, &ctx.props().figure);
        }
    }

    fn destroy(&mut self, _ctx: &Context<Self>) {
        if let Some(element) = self.node.cast::<Element>() {
            crate::purge(&element);
        }
    }
}

/// One run's row of the grid. A live event changes one run, so only its row renders again: with
/// thousands of tasks, rendering every row for every event kept the browser busy. Its cells are
/// HTML that run_row builds, set in one go as the row is made.
struct RunRow;

#[derive(Properties)]
struct RunRowProps {
    run: Arc<Run>,
    packing: view::Packing,
    // The page's one popup, which a right click on a packed run opens.
    popup: Rc<Popup>,
}

impl PartialEq for RunRowProps {
    fn eq(&self, other: &Self) -> bool {
        // The snapshot replaces a run that changes, so the pointer says whether it did.
        // A new tilt alone draws no row again; one packed another way does.
        Arc::ptr_eq(&self.run, &other.run) && self.packing == other.packing
    }
}

impl Component for RunRow {
    type Message = ();
    type Properties = RunRowProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self
    }

    /// Only a changed run renders: the row's cells are this run's now.
    fn view(&self, ctx: &Context<Self>) -> Html {
        let props = ctx.props();
        let (run, packing, popup) = (props.run.clone(), props.packing, props.popup.clone());
        let pointed = Rc::new(move |event: &MouseEvent, opens: bool| {
            point(&popup, event, &run, packing, opens)
        });
        // Over the run the popup shows, its tasks follow the pointer; it opens nowhere else.
        let at = pointed.clone();
        let moved = Callback::from(move |event: PointerEvent| {
            at(&event, false);
        });
        // A right click on a packed run opens its popup, in place of the browser's menu.
        let menu = Callback::from(move |event: MouseEvent| {
            if pointed(&event, true) {
                event.prevent_default();
            }
        });
        html! {
            <div role="row" onpointermove={moved} oncontextmenu={menu}>
                { Html::from_html_unchecked(view::run_row(&props.run, props.packing).into()) }
            </div>
        }
    }
}

/// The page's one popup over packed runs: the tasks of the one a right click opened it on, side by
/// side across the window, each a link to its task. It stands flush against the run's row, above or
/// below it, so the pointer goes straight from anywhere on the row into it. Moving along the row
/// glides its tasks along under the pointer; in it, they hold still to be clicked, and the wheel
/// moves them along. It stays until a press elsewhere, Escape, a scroll or a right click on another
/// packed run, which moves it there.
#[derive(Default)]
pub struct Popup {
    node: NodeRef,
    scrub: RefCell<Scrub>,
    // The wheel over the popup, made the first time it opens: Yew's own listener would sit on the
    // page's root, where a listener that may stop scrolling holds up every scroll of the page.
    wheel: RefCell<Option<EventListener>>,
}

/// What the popup shows and where its tasks are.
#[derive(Default)]
struct Scrub {
    shows: Option<Shows>,
    // Where the left edge of the track of tasks is, in px from the window's: as drawn, and where
    // the pointer or the wheel asks for it.
    shown: f64,
    target: f64,
    // Where the pointer is across the window, and how far through the tasks (view::scrub).
    x: f64,
    at: f64,
    // The tasks in the popup now.
    drawn: Range<usize>,
    // The longest name of the run drawn so far, in px.
    longest: f64,
    // The next frame of a glide, and the time of the last.
    frame: Option<AnimationFrame>,
    last: Option<f64>,
}

/// The packed run the popup shows, laid out how.
struct Shows {
    run: Arc<Run>,
    packing: view::Packing,
    wide: f64,
}

impl Shows {
    /// How many tasks the run has.
    fn tasks(&self) -> usize {
        self.run.tasks.len()
    }

    /// How wide each task is.
    fn width(&self) -> f64 {
        view::chip_width(self.wide, self.tasks())
    }

    /// How much wider the last task is than the others: where they all fit, the rest of the window.
    fn tail(&self) -> f64 {
        (self.wide - self.tasks() as f64 * self.width()).max(0.0)
    }

    /// The furthest left the track of tasks goes: its end at the window's right edge, or 0 where
    /// they all fit.
    fn least(&self) -> f64 {
        let length = self.tasks() as f64 * self.width() + self.tail();
        (self.wide - length).min(0.0)
    }
}

/// `MouseEvent::button` of a right press.
const RIGHT_BUTTON: i16 = 2;

impl Popup {
    fn view(self: &Rc<Self>) -> Html {
        html! {
            <div class="popup" ref={self.node.clone()} hidden=true onpointerenter={self.on(|p| p.hold())} onclick={self.on(|p| p.hide())}></div>
        }
    }

    /// A callback that does `act` to the popup, whatever the event.
    fn on<E>(self: &Rc<Self>, act: fn(&Popup)) -> Callback<E> {
        let popup = self.clone();
        Callback::from(move |_| act(&popup))
    }

    /// Hides the popup at once.
    fn hide(&self) {
        *self.scrub.borrow_mut() = Scrub::default();
        if let Some(element) = self.node.cast::<HtmlElement>() {
            element.set_hidden(true);
        }
    }

    /// The pointer is in the popup: its tasks stop where they are, so the one the pointer went for
    /// does not move away from it.
    fn hold(&self) {
        let mut scrub = self.scrub.borrow_mut();
        scrub.frame = None;
        scrub.last = None;
        scrub.target = scrub.shown;
    }

    /// A press anywhere but in the popup closes it: on its run too, which then opens the run's
    /// results. A right press on a packed run leaves it to the right click, which moves the popup
    /// there, or keeps it where it is.
    fn pressed(&self, event: &web_sys::Event) {
        if self.scrub.borrow().shows.is_none() {
            return;
        }
        let Some(target) = event.target().and_then(|t| t.dyn_into::<Node>().ok()) else {
            return;
        };
        let right = event
            .dyn_ref::<PointerEvent>()
            .is_some_and(|e| e.button() == RIGHT_BUTTON);
        let on_bar = (target.dyn_ref::<Element>())
            .and_then(|e| e.closest("a.bar").ok().flatten())
            .is_some();
        let inside = (self.node.get()).is_some_and(|popup| popup.contains(Some(&target)));
        if !inside && !(right && on_bar) {
            self.hide();
        }
    }

    /// A key pressed anywhere: Escape closes the popup.
    fn key(&self, event: &web_sys::Event) {
        let escape = event
            .dyn_ref::<KeyboardEvent>()
            .is_some_and(|e| e.key() == "Escape");
        if escape && self.scrub.borrow().shows.is_some() {
            self.hide();
        }
    }
}

/// The wheel over the popup moves its tasks along, down or right to later ones, as far as they
/// reach, rather than scroll the page.
fn wheel(popup: &Rc<Popup>, event: &WheelEvent) {
    event.prevent_default();
    let Some(element) = popup.node.cast::<HtmlElement>() else {
        return;
    };
    let mut scrub = popup.scrub.borrow_mut();
    let Some(shows) = &scrub.shows else {
        return;
    };
    let forward = view::wheel(
        event.delta_x(),
        event.delta_y(),
        event.delta_mode(),
        shows.wide,
    );
    scrub.target = view::wheeled(scrub.target, forward, shows.least());
    go(popup, &mut scrub, &element, 0.0);
}

/// Follows the pointer over packed run `run`, if it is on it: a right click (`opens`) shows the popup
/// over it, and moving along the run the popup shows glides its tasks to where the pointer is.
/// Returns whether the popup shows that run.
fn point(
    popup: &Rc<Popup>,
    event: &MouseEvent,
    run: &Arc<Run>,
    packing: view::Packing,
    opens: bool,
) -> bool {
    let Some(element) = popup.node.cast::<HtmlElement>() else {
        return false;
    };
    let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
    let bar = target.and_then(|t| t.closest("a.bar").ok().flatten());
    let Some(bar) = bar else {
        return false;
    };
    let mut scrub = popup.scrub.borrow_mut();
    // Hovering opens nothing, and leaves a popup open on another run where it is. A run that
    // changed while its popup was open keeps it, over the row as drawn now.
    let showing = (scrub.shows.as_ref()).is_some_and(|shows| shows.run.id == run.id);
    if !opens && !showing {
        return false;
    }
    let wide = document()
        .document_element()
        .map_or(0.0, |root| f64::from(root.client_width()));
    let high = (window().inner_height().ok())
        .and_then(|h| h.as_f64())
        .unwrap_or_default();
    let new = scrub.shows.as_ref().is_none_or(|shows| {
        !Arc::ptr_eq(&shows.run, run) || shows.packing != packing || shows.wide != wide
    });
    if new {
        *scrub = Scrub {
            shows: Some(Shows {
                run: run.clone(),
                packing,
                wide,
            }),
            ..Scrub::default()
        };
        // Flush against the row, on the side with more room, and no taller than that room.
        let over = bar.get_bounding_client_rect();
        let style = element.style();
        let (edge, room) = match view::side(over.top(), over.bottom(), high) {
            view::Side::Below => {
                let _ = style.set_property("top", &view::px(over.bottom()));
                let _ = style.remove_property("bottom");
                ("below", high - over.bottom())
            }
            view::Side::Above => {
                let _ = style.set_property("bottom", &view::px(high - over.top()));
                let _ = style.remove_property("top");
                ("above", over.top())
            }
        };
        let _ = style.set_property("max-height", &view::px(room.max(0.0)));
        element.set_class_name(&format!("popup {edge}"));
        element.set_hidden(false);
        let mut listener = popup.wheel.borrow_mut();
        if listener.is_none() {
            // Weak: the popup holds its listener, which would otherwise hold the popup.
            let weak = Rc::downgrade(popup);
            let options = EventListenerOptions::enable_prevent_default();
            *listener = Some(EventListener::new_with_options(
                &element,
                "wheel",
                options,
                move |e| {
                    let (Some(popup), Some(e)) = (weak.upgrade(), e.dyn_ref::<WheelEvent>()) else {
                        return;
                    };
                    wheel(&popup, e);
                },
            ));
        }
    }
    // Across what it draws, past the gap before it.
    let drawn = bar.first_element_child().unwrap_or_else(|| bar.clone());
    let area = drawn.get_bounding_client_rect();
    // A pointer's position has fractions of a pixel, which web_sys's MouseEvent rounds away: in a
    // run of thousands, a pixel is a task or more, and the popup would move in steps.
    let x = js_sys::Reflect::get(event, &"clientX".into())
        .ok()
        .and_then(|x| x.as_f64())
        .unwrap_or_else(|| f64::from(event.client_x()));
    let across = (x - area.left()) / area.width().max(1.0);
    scrub.x = x;
    scrub.at = view::scrub(across, run.tasks.len(), packing);
    aim(&mut scrub);
    if new {
        scrub.shown = scrub.target;
    }
    go(popup, &mut scrub, &element, 0.0);
    true
}

/// Moves the popup's tasks toward where `scrub` has them go, as far as `ms` of a glide takes them
/// (0: only as far as a gap too small to glide), and glides on over the frames after until they
/// are there.
fn go(popup: &Rc<Popup>, scrub: &mut Scrub, element: &HtmlElement, ms: f64) {
    scrub.shown = view::glide(scrub.shown, scrub.target, ms, reduced_motion());
    make(scrub, element);
    slide(scrub, element);
    if scrub.shown == scrub.target {
        scrub.frame = None;
        scrub.last = None;
    } else if scrub.frame.is_none() {
        let next = popup.clone();
        scrub.frame = Some(request_animation_frame(move |now| glide(&next, now)));
    }
}

/// A frame of a glide: the popup's tasks move as far as the time since the last frame takes them.
fn glide(popup: &Rc<Popup>, now: f64) {
    let Some(element) = popup.node.cast::<HtmlElement>() else {
        return;
    };
    let mut scrub = popup.scrub.borrow_mut();
    let ms = scrub.last.map_or(16.0, |last| now - last);
    scrub.last = Some(now);
    // This frame is over: go asks for the next.
    scrub.frame = None;
    go(popup, &mut scrub, &element, ms);
}

/// Where the track of tasks goes for where the pointer is: the task it is over right under it, as
/// far as the tasks reach, so they always cover the window. A glide starts at most a window away,
/// so the tasks it passes stay few.
fn aim(scrub: &mut Scrub) {
    let Some(shows) = &scrub.shows else {
        return;
    };
    let (width, wide) = (shows.width(), shows.wide);
    scrub.target = (scrub.x - scrub.at * width).clamp(shows.least(), 0.0);
    scrub.shown = scrub.shown.clamp(scrub.target - wide, scrub.target + wide);
}

/// Makes the popup's tasks anew when the ones between where `scrub` has them and where they go are not
/// all there (with half a window more either side, so a glide makes them anew seldom), and measures
/// their names, for how tall the popup is.
fn make(scrub: &mut Scrub, element: &HtmlElement) {
    let Some(shows) = &scrub.shows else {
        return;
    };
    let (width, wide) = (shows.width(), shows.wide);
    let tasks = shows.tasks();
    let (left, right) = (scrub.shown.min(scrub.target), scrub.shown.max(scrub.target));
    let index = |px: f64| ((px / width).max(0.0) as usize).min(tasks);
    let needed = index(-right)..(index(wide - left) + 1).min(tasks);
    if scrub.drawn.start <= needed.start && needed.end <= scrub.drawn.end {
        return;
    }
    let half = index(wide / 2.0);
    let shown = needed.start.saturating_sub(half)..(needed.end + half).min(tasks);
    let in_order = view::popup_tasks(&shows.run, shows.packing);
    element.set_inner_html(&view::popup(&in_order, shows.width(), shown.clone()));
    // Rotation leaves offset sizes alone: these are the names' lengths.
    let names = elements(element, ".strip span");
    let longest = (names.iter())
        .map(|name| f64::from(name.offset_width()))
        .fold(scrub.longest, f64::max);
    let style = element.style();
    let _ = style.set_property("--tail", &view::px(shows.tail()));
    let _ = style.set_property("--longest", &view::px(longest));
    scrub.drawn = shown;
    scrub.longest = longest;
}

/// Slides the popup's track to where `scrub` has it, and marks the task the pointer is over.
fn slide(scrub: &Scrub, element: &HtmlElement) {
    let Some(tasks) = scrub.shows.as_ref().map(Shows::tasks) else {
        return;
    };
    let track = element.query_selector(".track").ok().flatten();
    let Some(track) = track.and_then(|t| t.dyn_into::<HtmlElement>().ok()) else {
        return;
    };
    let translate = format!("translateX({})", view::px(scrub.shown));
    let _ = track.style().set_property("transform", &translate);
    let pointed = (scrub.at as usize).min(tasks.saturating_sub(1));
    if let Ok(Some(old)) = track.query_selector(".at") {
        let _ = old.class_list().remove_1("at");
    }
    let place = pointed.checked_sub(scrub.drawn.start);
    let chip = place.and_then(|p| track.children().item(p as u32));
    if let Some(chip) = chip {
        let _ = chip.class_list().add_1("at");
    }
}

/// Whether the reader asked for less motion, so the popup's tasks go where they go at once.
fn reduced_motion() -> bool {
    window()
        .match_media("(prefers-reduced-motion: reduce)")
        .ok()
        .flatten()
        .is_some_and(|query| query.matches())
}

#[cfg(test)]
#[path = "../../test/pages/pipeline.rs"]
mod tests;
