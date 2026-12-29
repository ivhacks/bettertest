// The pipeline page: the run grid, newest run on top, with New Run and the pipeline tabs. With
// ?run=<id>, what the tasks of that run came to instead of the grid, under the pipedef's views.
// One page stays mounted across pipelines and holds them all, live, from the tab's one stream (the
// URL's first), so a tab paints from memory. A grid shows its header, is measured, then gets its
// rows, before the browser paints (not_browser_env).

use crate::{Throttle, act, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::{
    events::EventListener,
    timers::callback::Timeout,
    utils::{document, window},
};
use gloo_net::http::Request;
use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent, Node};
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
    // The run graph's task the pointer is on, watched on the whole page: hovering one draws the graph
    // again, and WebKit does not say that the pointer left an element that went from under it.
    _over: EventListener,
    _resize: EventListener,
    _fonts: EventListener,
    all: Option<crate::Followed>,
    // Live events drawn at most once a second (see Redraw).
    redraw: Throttle<Timeout>,
    // Current canvas size and pointer mode for deterministic run graph layout.
    viewport: crate::graph::GraphViewport,
    // Currently hovered task index in the run graph (for task-level subgraph highlight).
    hovered_task: Option<usize>,
    // The run graph as last laid out, which neither a hover nor a live change does again.
    graph: crate::graph::LayoutCache,
    // The run whose results show the timeline instead of the graph.
    flame: Option<String>,
    // The workers, whose hostnames the timeline names its rows by.
    workers: Option<WorkersSnapshot>,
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
    HoverTask(Option<usize>),
    // Show the timeline (true) or the graph (false) of the run on screen.
    ShowFlame(bool),
    GraphViewport(crate::graph::GraphViewport),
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
        let over = link.callback(PipelineMsg::HoverTask);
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
            _over: EventListener::new(&document(), "mouseover", move |e| over.emit(graph_task(e))),
            _resize: EventListener::new(&window(), "resize", move |_| resized.emit(())),
            _fonts: EventListener::new(&fonts, "loadingdone", move |_| fonts_loaded.emit(())),
            all: follow_all(ctx),
            redraw: Throttle::every(link, REDRAW_MS, || PipelineMsg::Redraw),
            viewport: measure_graph_viewport(),
            hovered_task: None,
            graph: Default::default(),
            flame: None,
            workers: None,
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
                let named = self.learn_workers(|known| *known = Some(workers.clone()));
                crate::to_workers(Live::Snapshot(workers));
                return named;
            }
            PipelineMsg::All(Live::Event(event)) => {
                let Some((name, _)) = event.run() else {
                    let named = self.learn_workers(|known| {
                        if let Some(known) = known {
                            known.apply(event.clone());
                        }
                    });
                    crate::to_workers(Live::Event(event));
                    return named;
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
                self.viewport = measure_graph_viewport_dom().unwrap_or_else(measure_graph_viewport);
            }
            PipelineMsg::GraphViewport(vp) => {
                if self.viewport == vp {
                    return false;
                }
                self.viewport = vp;
            }
            PipelineMsg::ShowFlame(flame) => {
                let flame = flame.then(|| self.run.clone()).flatten();
                if self.flame == flame {
                    return false;
                }
                self.flame = flame;
            }
            PipelineMsg::HoverTask(task) => {
                if self.hovered_task == task {
                    return false;
                }
                self.hovered_task = task;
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
        if self.run.is_some()
            && let Some(vp) = measure_graph_viewport_dom()
            && ((vp.width - self.viewport.width).abs() > 1.0
                || (vp.height - self.viewport.height).abs() > 1.0
                || vp.touch != self.viewport.touch)
        {
            ctx.link().send_message(PipelineMsg::GraphViewport(vp));
        }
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
            let (results, open) = match self.results() {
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
                        .and_then(|s| s.pipeline.as_ref().ok())
                        .filter(|pipeline| !pipeline.groups.is_empty());
                    let laid_out = pipeline
                        .map(|pipeline| (pipeline.clone(), self.graph.get(pipeline, self.viewport)));
                    let flame = self.flame.is_some() && self.flame == self.run;
                    let graph = if flame {
                        view::timeline(
                            run,
                            self.workers.as_ref().map_or(&[], |w| &w.workers),
                        )
                    } else {
                        laid_out
                            .as_ref()
                            .map(|(pipeline, layout)| {
                                view::graph_view_for(layout, pipeline, run, self.hovered_task)
                            })
                            .unwrap_or_default()
                    };
                    let open = open_group(&self.popup, laid_out, run);
                    let views = view::views(&self.views, figure);
                    let r = view::results_for(
                        run,
                        before,
                        &cancel,
                        graph,
                        views,
                        flame,
                        &ctx.link().callback(PipelineMsg::ShowFlame),
                    );
                    (r, Some(open))
                }
                None => (
                    self.no_run
                        .as_deref()
                        .map_or_else(view::loading, view::notice),
                    None,
                ),
            };
            let on_leave = ctx.link().callback(|_: MouseEvent| PipelineMsg::HoverTask(None));
            let onclick = (open.clone()).map(|open| open.reform(|e: MouseEvent| on_element(&e)));
            let onkeydown = open.map(|open| open.reform(|e: KeyboardEvent| pressed_group(&e)));
            html! {
                <main key={id.as_str()} {onclick} {onkeydown} onmouseleave={on_leave} onscroll={self.popup.on(|p| p.hide())}>
                    { results }
                </main>
            }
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
    /// Takes in news of the workers. Whether the timeline on screen has to be drawn again for it:
    /// only when a hostname changed, not for every task a worker starts.
    fn learn_workers(&mut self, news: impl FnOnce(&mut Option<WorkersSnapshot>)) -> bool {
        let names = |known: &Option<WorkersSnapshot>| -> Vec<(String, String)> {
            (known.iter().flat_map(|k| &k.workers))
                .map(|w| (w.url.clone(), view::worker_name(w).to_string()))
                .collect()
        };
        let before = self.flame.is_some().then(|| names(&self.workers));
        news(&mut self.workers);
        before.is_some_and(|before| before != names(&self.workers))
    }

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
        self.hovered_task = None;
        self.flame = None;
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
    popup: Rc<Popup>,
}

impl PartialEq for RunRowProps {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.run, &other.run) && self.packing == other.packing
    }
}

impl Component for RunRow {
    type Message = ();
    type Properties = RunRowProps;

    fn create(_ctx: &Context<Self>) -> Self {
        Self
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let props = ctx.props();
        if props.packing == view::Packing::Cells {
            return html! {
                <div role="row">
                    { Html::from_html_unchecked(view::run_row(&props.run, props.packing).into()) }
                </div>
            };
        }
        let popup = props.popup.clone();
        let run = props.run.clone();
        let packing = props.packing;
        let menu = Callback::from(move |event: MouseEvent| {
            let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
            let bar = target.and_then(|t| t.closest("a.bar").ok().flatten());
            if let Some(bar) = bar {
                event.prevent_default();
                let tasks = view::popup_tasks(&run, packing);
                let html = view::popup(&tasks);
                popup.open(&html, &bar);
            }
        });
        html! {
            <div role="row" oncontextmenu={menu}>
                { Html::from_html_unchecked(view::run_row(&props.run, props.packing).into()) }
            </div>
        }
    }
}

/// The page's one popup: tasks of a packed run (right-click on the grid) or a graph group
/// (click on a group bar in the run results), stacked vertically in a scrollable list.
/// It stays until a press outside, Escape, a scroll, or opening another.
#[derive(Default)]
pub struct Popup {
    node: NodeRef,
    open: RefCell<bool>,
}

/// `MouseEvent::button` of a right press.
const RIGHT_BUTTON: i16 = 2;

impl Popup {
    fn view(self: &Rc<Self>) -> Html {
        html! {
            <div class="popup" ref={self.node.clone()} hidden=true onclick={self.on(|p| p.hide())}></div>
        }
    }

    fn on<E>(self: &Rc<Self>, act: fn(&Popup)) -> Callback<E> {
        let popup = self.clone();
        Callback::from(move |_| act(&popup))
    }

    fn hide(&self) {
        *self.open.borrow_mut() = false;
        if let Some(element) = self.node.cast::<HtmlElement>() {
            element.set_hidden(true);
        }
    }

    /// Opens the popup with the given HTML, flush against `target` on the side with more room.
    pub fn open(&self, html: &str, target: &Element) {
        let Some(element) = self.node.cast::<HtmlElement>() else {
            return;
        };
        // Right-clicked again on the run it already shows, the same tasks stay, as they are.
        if !*self.open.borrow() || element.inner_html() != html {
            element.set_inner_html(html);
        }
        let high = (window().inner_height().ok())
            .and_then(|h| h.as_f64())
            .unwrap_or_default();
        let over = target.get_bounding_client_rect();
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
        // As wide as its longest task name, anchored to the target's left and kept on screen.
        let wide = window()
            .inner_width()
            .ok()
            .and_then(|v| v.as_f64())
            .unwrap_or(1280.0);
        let popup_w = element.offset_width() as f64;
        let margin = 12.0;
        let mut left = over.left();
        if left + popup_w > wide - margin {
            left = wide - margin - popup_w;
        }
        left = left.max(margin);
        let _ = style.set_property("left", &view::px(left));
        let _ = style.set_property("right", "auto");
        *self.open.borrow_mut() = true;
    }

    fn pressed(&self, event: &web_sys::Event) {
        if !*self.open.borrow() {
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
        let on_group_bar = (target.dyn_ref::<Element>())
            .and_then(|e| e.closest(".group-bar").ok().flatten())
            .is_some();
        let inside = (self.node.get()).is_some_and(|popup| popup.contains(Some(&target)));
        if !inside && !(right && on_bar) && !on_group_bar {
            self.hide();
        }
    }

    fn key(&self, event: &web_sys::Event) {
        let escape = event
            .dyn_ref::<KeyboardEvent>()
            .is_some_and(|e| e.key() == "Escape");
        if escape && *self.open.borrow() {
            self.hide();
        }
    }
}

/// What the run graph has on screen: main's width inside its padding, and from the graph's top to
/// just above main's bottom, with main scrolled to its top wherever it is now.
fn measure_graph_viewport_dom() -> Option<crate::graph::GraphViewport> {
    let doc = document();
    let graph = doc.query_selector(".graph-view").ok().flatten()?;
    let main = graph.closest("main").ok().flatten()?;
    let main_rect = main.get_bounding_client_rect();
    let graph_rect = graph.get_bounding_client_rect();
    let top = graph_rect.top() + f64::from(main.scroll_top());
    let height = (main_rect.bottom() - top - 8.0).floor();
    let width = (main.client_width() as f64 - 32.0).max(200.0);
    if height < 80.0 || width < 80.0 {
        return None;
    }
    let win = window();
    let iw = win
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let coarse = win
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    Some(crate::graph::GraphViewport {
        width,
        height,
        touch: coarse || iw <= 640.0,
    })
}

/// Measure the available canvas size and pointer mode for the run graph view.
fn measure_graph_viewport() -> crate::graph::GraphViewport {
    let win = window();
    let iw = win
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(1280.0);
    let ih = win
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(800.0);
    let coarse = win
        .match_media("(pointer: coarse)")
        .ok()
        .flatten()
        .is_some_and(|m| m.matches());
    let touch = coarse || iw <= 640.0;
    let width = if touch {
        (iw - 32.0).max(280.0)
    } else {
        (iw - 48.0).max(320.0)
    };
    let height = if touch {
        (ih - 180.0).max(300.0)
    } else {
        (ih - 170.0).max(260.0)
    };
    crate::graph::GraphViewport {
        width,
        height,
        touch,
    }
}

/// Opens the popup over the group of the run graph an element is in, if it is in one.
fn open_group(
    popup: &Rc<Popup>,
    graph: Option<(Arc<Pipeline>, Rc<crate::graph::GraphLayout>)>,
    run: &Run,
) -> Callback<Option<Element>> {
    let popup = popup.clone();
    let run = run.clone();
    Callback::from(move |on: Option<Element>| {
        let bar = on.and_then(|e| e.closest(".group-bar[data-group]").ok().flatten());
        let index = (bar.as_ref())
            .and_then(|bar| bar.get_attribute("data-group"))
            .and_then(|index| index.parse::<usize>().ok());
        if let (Some(bar), Some(index), Some((pipeline, layout))) = (&bar, index, &graph)
            && let Some(group) = layout.groups.get(index)
        {
            let tasks = view::group_tasks(pipeline, &run, &group.tasks);
            popup.open(&view::popup(&tasks), bar);
        }
    })
}

/// The element an event is on.
fn on_element(event: &web_sys::Event) -> Option<Element> {
    event.target().and_then(|t| t.dyn_into::<Element>().ok())
}

/// The run graph's task an event is on, if it is on one.
fn graph_task(event: &web_sys::Event) -> Option<usize> {
    let on = on_element(event)?.closest(".graph-view [data-task-idx]");
    on.ok()??.get_attribute("data-task-idx")?.parse().ok()
}

/// Enter and Space press a focused group of the run graph, as they do a button. Its tasks' links
/// answer Enter by themselves.
fn pressed_group(event: &KeyboardEvent) -> Option<Element> {
    let bar = on_element(event).filter(|e| e.matches(".group-bar[data-group]").unwrap_or(false))?;
    if !matches!(event.key().as_str(), "Enter" | " ") {
        return None;
    }
    // Space would scroll the page.
    event.prevent_default();
    Some(bar)
}

#[cfg(test)]
#[path = "../../test/pages/pipeline.rs"]
mod tests;
