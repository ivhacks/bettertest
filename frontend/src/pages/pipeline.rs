// The pipeline page: the run grid, newest run on top, with New Run and the pipeline tabs. With
// ?run=<id>, what the tasks of that run came to instead of the grid, under the pipedef's views.
// One page stays mounted across pipelines and holds them all, live, from the tab's one stream (the
// URL's first), so a tab paints from memory. A grid shows its header, is measured, then gets its
// rows, before the browser paints (not_browser_env).

use crate::{act, cancel_run, follow, load, top, view};
use bettertest_shared::*;
use gloo::{events::EventListener, timers::callback::Timeout, utils::window};
use gloo_net::http::Request;
use std::{collections::HashMap, sync::Arc};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement};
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
    notice: Option<String>,
    // The views of the run whose results show, once the boss has drawn them.
    views: Vec<view::View>,
    // A new size, font, pipeline or pipedef may move a column; nothing else does.
    measure: bool,
    grid: NodeRef,
    // The run whose results show instead of the grid.
    run: Option<String>,
    _resize: EventListener,
    _fonts: EventListener,
    all: Option<crate::Followed>,
    // Set for a second after live events are drawn, while later ones wait (see Redraw).
    redraw: Option<Timeout>,
    stale: bool,
}

pub enum PipelineMsg {
    All(Live<Part>),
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
        let fonts = gloo::utils::document().fonts();
        Self {
            pipelines: HashMap::new(),
            layouts: HashMap::new(),
            shown: None,
            notice: None,
            views: vec![],
            measure: true,
            grid: NodeRef::default(),
            run: ctx.props().run.clone(),
            _resize: EventListener::new(&window(), "resize", move |_| resized.emit(())),
            _fonts: EventListener::new(&fonts, "loadingdone", move |_| fonts_loaded.emit(())),
            all: follow_all(ctx),
            redraw: None,
            stale: false,
        }
    }

    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        if ctx.props().live != old.live {
            self.all = follow_all(ctx);
        }
        if ctx.props().id != old.id {
            self.settle(ctx);
            return true;
        }
        if ctx.props().run != old.run {
            self.open_run(ctx);
            return true;
        }
        // Drawn and measured while hidden, the page shows as it is.
        false
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            PipelineMsg::All(Live::Snapshot(Part::Pipeline(snapshot))) => {
                self.keep(snapshot);
                self.settle(ctx);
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
                // Views drawn while the run ran showed it unfinished.
                if shown
                    && let (bettertest_shared::Event::RunFinished { run, .. }, Some(id)) =
                        (&event, &self.run)
                    && run.to_string() == *id
                {
                    draw_views(ctx, id);
                }
                self.stale |= shown;
                // The first change shows at once (a new run, a click of Cancel Run); the rest wait.
                if shown && self.redraw.is_none() {
                    return Component::update(self, ctx, PipelineMsg::Redraw);
                }
                return false;
            }
            PipelineMsg::Redraw => {
                self.redraw = None;
                if !std::mem::take(&mut self.stale) {
                    return false;
                }
                let redraw = ctx.link().callback(|()| PipelineMsg::Redraw);
                self.redraw = Some(Timeout::new(REDRAW_MS, move || redraw.emit(())));
                return true;
            }
            PipelineMsg::Notice(text) => self.notice = Some(text),
            PipelineMsg::Views(run, views) => {
                if self.run.as_ref() != Some(&run) {
                    return false;
                }
                self.views = views;
            }
            PipelineMsg::Measured(name, layout) => {
                self.layouts.insert(name, layout);
                // Measured again once its rows are in. Hidden (see style.css), they would wait to be
                // laid out until the grid shows; measuring lays them out now.
                self.measure = true;
            }
            PipelineMsg::Resized => {
                // The others were measured at the old size: each is measured again before it shows.
                self.layouts
                    .retain(|name, _| Some(name) == self.shown.as_ref());
                self.measure = true;
            }
            PipelineMsg::StartRun => {
                let request = Request::post(&format!("/api/start-run/{}", ctx.props().id)).build();
                let notice = ctx.link().callback(PipelineMsg::Notice);
                act(request, "could not start a run", notice);
                return false;
            }
        }
        true
    }

    fn rendered(&mut self, ctx: &Context<Self>, _first_render: bool) {
        let Some(grid) = self.grid.cast::<Element>() else {
            return;
        };
        let (Some(name), true) = (&self.shown, std::mem::take(&mut self.measure)) else {
            return;
        };
        let Some(Ok(pipeline)) = self.pipelines.get(name).map(|shown| &shown.pipeline) else {
            return;
        };
        let layout = measure_grid(&grid, pipeline);
        // Only a real change renders again, so this settles after one round.
        let moved = |a: view::Tilt, b: view::Tilt| {
            (a.sine - b.sine).abs() > 0.001 || (a.height - b.height).abs() > 1.0
        };
        let moved = self.layouts.get(name).is_none_or(|old| {
            moved(layout.stages, old.stages)
                || moved(layout.tasks, old.tasks)
                || layout.dense != old.dense
        });
        if moved {
            ctx.link()
                .send_message(PipelineMsg::Measured(name.clone(), layout));
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        // A run's results start no run: one started there would not show.
        let mut actions = html! {
            if self.run.is_none() {
                <button class="primary" onclick={ctx.link().callback(|_| PipelineMsg::StartRun)}>{ "New Run" }</button>
            }
        };
        let shown = self.shown.as_ref().and_then(|n| self.pipelines.get(n));
        let tabs = shown.map(|snapshot| view::tabs(&snapshot.pipelines, &snapshot.name));
        let mut crumbs = html! {};
        // The grid stays behind a run's results, drawn and scrolled, so going back to it only shows
        // it. Each run's results scroll in a main of their own, which opens at the top.
        let results = shown.zip(self.run.as_ref()).map(|(snapshot, id)| {
            let mut runs = snapshot
                .runs
                .iter()
                .skip_while(|run| run.id.to_string() != *id);
            let results = match runs.next() {
                Some(run) => {
                    // The newest run older than this one that is over, to compare it with.
                    let before = runs
                        .map(|run| &**run)
                        .find(|run| run.state != RunState::Running);
                    crumbs = view::run_crumb(run);
                    actions = view::commit(run);
                    let figure = |figure: &serde_json::Value| {
                        html! { <Figure figure={figure.to_string()} /> }
                    };
                    let cancel = cancel_run(ctx.link().callback(PipelineMsg::Notice));
                    view::results(run, before, &cancel, view::views(&self.views, figure))
                }
                None => view::notice(&format!("run {id} is not one of the {RECENT_RUNS} newest")),
            };
            html! { <main key={id.as_str()}>{ results }</main> }
        });
        // Each pipeline laid out so far keeps its grid, hidden but the one on screen, so going back
        // to its tab only shows it: drawing 50 rows of SQLite's 1,521 tasks again took 0.7 s.
        let grids: Html = match shown {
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
                    html! {
                        <main key={snapshot.name.as_str()} hidden={!shown || results.is_some()}>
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
        let measured = layout.map(|_| &snapshot.runs);
        let rows = measured.into_iter().flatten().map(|run| {
            html! {
                <RunRow key={run.id.to_string()} pipeline={pipeline.clone()} run={run.clone()} />
            }
        });
        view::grid(
            pipeline,
            layout.unwrap_or(&view::GridLayout::default()),
            html! { { for rows } },
            node,
        )
    }

    /// Holds `snapshot` in place of what the page had of its pipeline.
    fn keep(&mut self, snapshot: PipelineSnapshot) {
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

    /// Shows the pipeline the URL names once it has loaded. Until then the grid that is up stays.
    fn settle(&mut self, ctx: &Context<Self>) {
        let id = &ctx.props().id;
        if self.shown.as_ref() == Some(id) || !self.pipelines.contains_key(id) {
            return;
        }
        // A grid kept from before was measured at this size: only a new one needs measuring.
        self.measure = !self.layouts.contains_key(id);
        self.shown = Some(id.clone());
        self.notice = None;
        self.open_run(ctx);
    }

    /// Shows the results of the run the URL names, if any, or the grid.
    fn open_run(&mut self, ctx: &Context<Self>) {
        self.run = ctx.props().run.clone();
        self.views.clear();
        if let Some(run) = &self.run {
            draw_views(ctx, run);
        }
    }
}

/// How long live events wait to be drawn, together: a second's worth is one layout of the grid.
const REDRAW_MS: u32 = 1000;

/// How the grid `root` lays its names out. Rotation leaves offset sizes alone, so these are the
/// flat sizes whatever the angle.
fn measure_grid(root: &Element, pipeline: &Pipeline) -> view::GridLayout {
    let sizes = |selector: &str, size: &dyn Fn(&HtmlElement) -> f64| -> Vec<f64> {
        let Ok(list) = root.query_selector_all(selector) else {
            return vec![];
        };
        (0..list.length())
            .filter_map(|i| list.item(i)?.dyn_into::<HtmlElement>().ok())
            .map(|e| size(&e))
            .collect()
    };
    // From `from` across each column to the grid's right edge, where a phone's lines of stages end.
    let edge = root.get_bounding_client_rect().right();
    let rooms = |selector, from: f64| {
        sizes(selector, &|e| {
            let r = e.get_bounding_client_rect();
            edge - r.left() - r.width() * from
        })
    };
    let columns = sizes(".task", &|e| e.get_bounding_client_rect().width());
    let labels = sizes(".task span", &|e| e.offset_width().into());
    // Stage names are as tall as task names, which a phone hides.
    let line = sizes(".head span", &|e| e.offset_height().into());
    let line = line.into_iter().fold(0.0, f64::max);
    // A stage whose columns are narrower than a line cannot show its tasks' names, even
    // upright: its tasks run together and leave their names to the tooltips.
    let mut dense = vec![];
    let mut shown = vec![];
    let mut at = 0;
    for stage in &pipeline.stages {
        let packed = columns.get(at).is_some_and(|width| *width < line);
        dense.push(packed);
        let names = labels.iter().skip(at).take(stage.tasks.len());
        shown.extend(names.map(|&label| if packed { 0.0 } else { label }));
        at += stage.tasks.len();
    }
    view::GridLayout {
        // A stage's name rises from where the stage starts.
        stages: view::label_layout(
            &sizes(".stage", &|e| e.get_bounding_client_rect().width()),
            &rooms(".stage", 0.0),
            &sizes(".stage span", &|e| e.offset_width().into()),
            line,
        ),
        tasks: view::label_layout(&columns, &rooms(".task", 0.5), &shown, line),
        dense,
    }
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
fn draw_views(ctx: &Context<PipelinePage>, run: &str) {
    let request = Request::get(&format!("/api/run/{run}/views")).build();
    let run = run.to_string();
    let drawn = move |views| PipelineMsg::Views(run, views);
    load(ctx.link(), request, drawn, |e| {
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
    pipeline: Arc<Pipeline>,
    run: Arc<Run>,
}

impl PartialEq for RunRowProps {
    fn eq(&self, other: &Self) -> bool {
        // The snapshot replaces a run that changes, so the pointer says whether it did.
        Arc::ptr_eq(&self.pipeline, &other.pipeline) && Arc::ptr_eq(&self.run, &other.run)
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
        let (pipeline, run) = (props.pipeline.clone(), props.run.clone());
        let point = Callback::from(move |event: PointerEvent| point(&event, &pipeline, &run));
        html! {
            <div role="row" onpointermove={point.clone()} onpointerdown={point}>
                { Html::from_html_unchecked(view::run_row(&props.pipeline, &props.run).into()) }
            </div>
        }
    }
}

/// Points the stage's link under the pointer at the task under it: the link opens that task,
/// names it, and lights up its cell (`--at`). A failure takes the pointer as far either side of
/// its middle as it is drawn, or a finger's reach, so one among thousands of columns a pixel or
/// less wide can be hit. On a phone the link is one column (style.css), and stands for its stage's
/// task most in need of a look.
fn point(event: &PointerEvent, pipeline: &Pipeline, run: &Run) {
    let Some(link) = event
        .target()
        .and_then(|t| t.dyn_into::<HtmlElement>().ok())
    else {
        return;
    };
    let stage = link
        .get_attribute("data-stage")
        .and_then(|s| s.parse::<usize>().ok());
    let Some(stage) = stage.and_then(|s| pipeline.stages.get(s)) else {
        return;
    };
    let columns = window().get_computed_style(&link).ok().flatten();
    let columns = columns.and_then(|style| style.get_property_value("--tasks").ok());
    if columns.as_deref().map(str::trim) != Some(&stage.tasks.len().to_string()) {
        return;
    }
    let task_runs = run.stages.iter().find(|s| s.name == stage.name);
    let pointed = |t: usize| {
        let task = stage.tasks.get(t)?;
        Some((task, task_runs?.tasks.iter().find(|r| r.name == task.name)?))
    };
    let half = view::FAILED_HALF;
    let width = f64::from(link.client_width());
    let column = width / stage.tasks.len() as f64;
    // The browser's offset in whole pixels, cut down: the middle of the pixel is nearer.
    let x = f64::from(event.offset_x()) + 0.5;
    let reach = if event.pointer_type() == "touch" {
        22.0
    } else {
        half
    };
    // A failure is drawn inside the link.
    let off = |t: usize| (((t as f64 + 0.5) * column).max(half).min(width - half) - x).abs();
    let near =
        ((x - 2.0 * reach) / column).max(0.0) as usize..=((x + 2.0 * reach) / column) as usize;
    let failed = near
        .filter(|&t| pointed(t).is_some_and(|(_, r)| r.state == TaskState::Fail))
        .filter(|&t| off(t) <= reach.max(column / 2.0))
        .min_by(|&a, &b| off(a).total_cmp(&off(b)));
    let t = failed.unwrap_or((x / column) as usize);
    let style = link.style();
    let _ = style.set_property("--at", &t.to_string());
    let _ = style.set_property(
        "--half",
        &format!("{}px", if failed.is_some() { half } else { 0.0 }),
    );
    match pointed(t).and_then(|(task, task_run)| view::cell_link(task, task_run)) {
        Some((href, title)) => {
            let _ = link.set_attribute("href", &href);
            link.set_title(&title);
        }
        None => {
            let _ = link.remove_attribute("href");
            let _ = link.remove_attribute("title");
        }
    }
}
