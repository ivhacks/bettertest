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
    // A live event moves no column, so only a render after anything else measures again.
    measure: bool,
    main: NodeRef,
    // Made once: a new callback would differ from the old one, and render every row again.
    cancel: Callback<String>,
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
            main: NodeRef::default(),
            cancel: cancel_run(link.callback(PipelineMsg::Notice)),
            run: ctx.props().run.clone(),
            _resize: EventListener::new(&window(), "resize", move |_| resized.emit(())),
            _fonts: EventListener::new(&fonts, "loadingdone", move |_| fonts_loaded.emit(())),
            all: follow_all(ctx),
            redraw: None,
            stale: false,
        }
    }

    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        // Hidden, nothing could be measured: the window may have changed size meanwhile.
        self.measure |= ctx.props().shown != old.shown;
        if ctx.props().live != old.live {
            self.all = follow_all(ctx);
        }
        if ctx.props().id != old.id {
            self.settle(ctx);
            return true;
        }
        if ctx.props().run != old.run {
            self.run = ctx.props().run.clone();
            self.views.clear();
            draw_views(ctx, self.run.as_deref());
            return true;
        }
        ctx.props().shown != old.shown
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
                    draw_views(ctx, Some(id));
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
            }
            PipelineMsg::Resized => {
                // The others were measured at the old size: each is measured again before it shows.
                self.layouts
                    .retain(|name, _| Some(name) == self.shown.as_ref());
            }
            PipelineMsg::StartRun => {
                let request = Request::post(&format!("/api/start-run/{}", ctx.props().id)).build();
                let notice = ctx.link().callback(PipelineMsg::Notice);
                act(request, "could not start a run", notice);
                return false;
            }
        }
        self.measure = true;
        true
    }

    fn rendered(&mut self, ctx: &Context<Self>, _first_render: bool) {
        let Some(name) = &self.shown else { return };
        // Hidden, everything measures 0 wide, so a grid measured before waits to be shown. One
        // never measured is shown for the measuring alone, in a turn the browser paints none of:
        // its rows then go in while it is hidden, and the first switch to it costs no more than
        // the next (the 12/14 measurements: 26 ms against 14, ~60 from a task page).
        let hidden = !ctx.props().shown;
        if self.run.is_some()
            || hidden && self.layouts.contains_key(name)
            || !std::mem::take(&mut self.measure)
        {
            return;
        }
        let (Some(main), Some(Ok(pipeline))) = (
            self.main.cast::<Element>(),
            self.pipelines.get(name).map(|shown| &shown.pipeline),
        ) else {
            return;
        };
        let page = main.parent_element().filter(|_| hidden);
        let hide = |hide| {
            page.as_ref()
                .map(|page| page.toggle_attribute_with_force("hidden", hide))
        };
        hide(false);
        let layout = measure_grid(&main, pipeline);
        hide(true);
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
        let body = match (shown, &self.run) {
            (None, _) => view::loading(),
            (Some(snapshot), Some(id)) => {
                match snapshot.runs.iter().find(|run| run.id.to_string() == *id) {
                    Some(run) => {
                        crumbs = view::run_crumb(run);
                        actions = view::commit(run);
                        let figure = |figure: &serde_json::Value| {
                            html! { <Figure figure={figure.to_string()} /> }
                        };
                        view::results(run, &self.cancel, view::views(&self.views, figure))
                    }
                    None => view::notice(&Some(format!(
                        "run {id} is not one of the {RECENT_RUNS} newest"
                    ))),
                }
            }
            (Some(snapshot), None) => match &snapshot.pipeline {
                Ok(pipeline) => {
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
                    )
                }
                Err(e) => view::notice(&Some(format!("the pipedef does not parse:\n{e}"))),
            },
        };
        html! {
            <>
                { top(crumbs, actions, &self.notice) }
                <main ref={self.main.clone()}>{ body }</main>
                { for tabs }
            </>
        }
    }
}

impl PipelinePage {
    /// Holds `snapshot` in place of what the page had of its pipeline.
    fn keep(&mut self, snapshot: PipelineSnapshot) {
        let name = snapshot.name.clone();
        let old = self.pipelines.get(&name);
        // Another pipedef lays out another way. The one on screen is measured again as it renders.
        if old.is_some_and(|old| old.pipeline != snapshot.pipeline)
            && self.shown.as_ref() != Some(&name)
        {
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
        self.shown = Some(id.clone());
        self.measure = true;
        self.run = ctx.props().run.clone();
        self.notice = None;
        self.views.clear();
        draw_views(ctx, self.run.as_deref());
    }
}

/// How long live events wait to be drawn, together: a second's worth is one layout of the grid.
const REDRAW_MS: u32 = 1000;

/// How the grid in `root` lays its names out. Rotation leaves offset sizes alone, so these are the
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
    let edge = (root.query_selector(".grid").ok().flatten())
        .map_or(0.0, |g| g.get_bounding_client_rect().right());
    let rooms = |selector, from: f64| {
        sizes(selector, &|e| {
            let r = e.get_bounding_client_rect();
            edge - r.left() - r.width() * from
        })
    };
    let columns = sizes(".grid th.task", &|e| e.get_bounding_client_rect().width());
    let labels = sizes(".grid th.task span", &|e| e.offset_width().into());
    // Stage names are as tall as task names, which a phone hides.
    let line = sizes(".grid th span", &|e| e.offset_height().into());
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
            &sizes(".grid th.stage", &|e| e.get_bounding_client_rect().width()),
            &rooms(".grid th.stage", 0.0),
            &sizes(".grid th.stage span", &|e| e.offset_width().into()),
            line,
        ),
        tasks: view::label_layout(&columns, &rooms(".grid th.task", 0.5), &shown, line),
        dense,
    }
}

/// The tab's stream, when the page is live: the workers, then every pipeline, the page's first.
fn follow_all(ctx: &Context<PipelinePage>) -> Option<crate::Followed> {
    let url = format!("/api/events?first={}", ctx.props().id);
    ctx.props()
        .live
        .then(|| follow(ctx.link(), &url, PipelineMsg::All, PipelineMsg::Notice))
}

fn draw_views(ctx: &Context<PipelinePage>, run: Option<&str>) {
    let Some(run) = run else { return };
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
        let Ok(row) = gloo::utils::document().create_element("tr") else {
            return html! {};
        };
        let props = ctx.props();
        row.set_inner_html(&view::run_row(&props.pipeline, &props.run));
        Html::VRef(row.into())
    }
}
