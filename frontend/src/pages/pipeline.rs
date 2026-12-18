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
use wasm_bindgen_futures::js_sys;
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
    // The stage of the run's results to open and scroll to once they are drawn.
    reveal: Option<String>,
    // Over a packed stage the pointer is on: its tasks, side by side (see RunRow).
    popup: NodeRef,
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
            reveal: ctx.props().stage.clone(),
            popup: NodeRef::default(),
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
        if ctx.props().stage != old.stage {
            self.reveal = ctx.props().stage.clone();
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
        self.show_stage();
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
                || layout.packings != old.packings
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
                    let popup = self.popup.clone();
                    html! {
                        <main key={snapshot.name.as_str()} hidden={!shown || results.is_some()} onscroll={move |_| hide(&popup)}>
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
                <div class="popup" ref={self.popup.clone()} hidden=true aria-hidden="true"></div>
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
                html! {
                    <RunRow key={run.id.to_string()} pipeline={pipeline.clone()} run={run.clone()} packings={layout.packings.clone()} popup={self.popup.clone()} />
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
        self.reveal = ctx.props().stage.clone();
        // The pointer that clicked a stage is no longer over it.
        hide(&self.popup);
        self.views.clear();
        if let Some(run) = &self.run {
            draw_views(ctx, run);
        }
    }
}

impl PipelinePage {
    /// Opens the stage of the run's results the URL names, and scrolls to it, once it is drawn.
    fn show_stage(&mut self) {
        let Some(stage) = self.run.as_ref().and(self.reveal.as_ref()) else {
            return;
        };
        let anchor = view::stage_anchor(stage);
        let Some(section) = gloo::utils::document().get_element_by_id(&anchor) else {
            return;
        };
        let _ = section.set_attribute("open", "");
        section.scroll_into_view();
        self.reveal = None;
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
    let widths = sizes(".stage", &|e| e.get_bounding_client_rect().width());
    // Stage names are as tall as task names, which a phone hides.
    let line = sizes(".head span", &|e| e.offset_height().into());
    let line = line.into_iter().fold(0.0, f64::max);
    // A stage too narrow for a cell a task 24px wide is one link, and cannot show its tasks'
    // names, even upright: the popup over it names them.
    let mut packings = vec![];
    let mut shown = vec![];
    let mut at = 0;
    for (s, stage) in pipeline.stages.iter().enumerate() {
        let packing = view::packing(widths.get(s).copied().unwrap_or(0.0), stage.tasks.len());
        packings.push(packing);
        let names = labels.iter().skip(at).take(stage.tasks.len());
        let packed = packing != view::Packing::Cells;
        shown.extend(names.map(|&label| if packed { 0.0 } else { label }));
        at += stage.tasks.len();
    }
    view::GridLayout {
        // A stage's name rises from where the stage starts.
        stages: view::label_layout(
            &widths,
            &rooms(".stage", 0.0),
            &sizes(".stage span", &|e| e.offset_width().into()),
            line,
        ),
        tasks: view::label_layout(&columns, &rooms(".task", 0.5), &shown, line),
        packings,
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
    // By stage: how its tasks show (see view::packing).
    packings: Vec<view::Packing>,
    // The page's one popup, which the pointer over a packed stage fills.
    popup: NodeRef,
}

impl PartialEq for RunRowProps {
    fn eq(&self, other: &Self) -> bool {
        // The snapshot replaces a run that changes, so the pointer says whether it did.
        // A new tilt alone draws no row again; a stage packed another way does.
        Arc::ptr_eq(&self.pipeline, &other.pipeline)
            && Arc::ptr_eq(&self.run, &other.run)
            && self.packings == other.packings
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
        let (packings, popup) = (props.packings.clone(), props.popup.clone());
        let point = Callback::from(move |event: PointerEvent| {
            point(&event, &pipeline, &run, &packings, &popup)
        });
        let popup = props.popup.clone();
        let leave = Callback::from(move |_: PointerEvent| hide(&popup));
        html! {
            <div role="row" onpointermove={point} onpointerleave={leave.clone()} onpointerdown={leave}>
                { Html::from_html_unchecked(view::run_row(&props.pipeline, &props.run, &props.packings).into()) }
            </div>
        }
    }
}

/// Fills `popup` with the tasks of the packed stage under the pointer, the one under it in the
/// middle, and puts it over the stage, beside the pointer and inside the window. Elsewhere it hides.
fn point(
    event: &PointerEvent,
    pipeline: &Pipeline,
    run: &Run,
    packings: &[view::Packing],
    popup: &NodeRef,
) {
    let Some(element) = popup.cast::<HtmlElement>() else {
        return;
    };
    let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
    let bar = target.and_then(|t| t.closest("a.bar").ok().flatten());
    let stage = bar.as_ref().and_then(|bar| bar.get_attribute("data-stage"));
    let s = stage.and_then(|s| s.parse::<usize>().ok());
    let (Some(bar), Some(stage), Some(packing)) = (
        bar,
        s.and_then(|s| pipeline.stages.get(s)),
        s.and_then(|s| packings.get(s)),
    ) else {
        hide(popup);
        return;
    };
    // Across what it draws, past the gap before the stage.
    let drawn = bar.first_element_child().unwrap_or_else(|| bar.clone());
    let area = drawn.get_bounding_client_rect();
    // A pointer's position has fractions of a pixel, which web_sys's MouseEvent rounds away: in a
    // stage of thousands, a pixel is a task or more, and the popup would move in steps.
    let x = js_sys::Reflect::get(event, &"clientX".into())
        .ok()
        .and_then(|x| x.as_f64())
        .unwrap_or_else(|| f64::from(event.client_x()));
    let across = (x - area.left()) / area.width().max(1.0);
    element.set_inner_html(&view::popup(stage, run, *packing, across));
    element.set_hidden(false);
    let window = gloo::utils::window();
    let size = |value: Result<wasm_bindgen::JsValue, _>| {
        value.ok().and_then(|v| v.as_f64()).unwrap_or_default()
    };
    let (wide, high) = (size(window.inner_width()), size(window.inner_height()));
    let (width, height) = (
        f64::from(element.offset_width()),
        f64::from(element.offset_height()),
    );
    let left = (x - width / 2.0).min(wide - width - 8.0).max(8.0);
    let over = bar.get_bounding_client_rect();
    // Above the stage, or under it where the window has no room above.
    let top = match over.top() - height - 6.0 {
        above if above >= 8.0 => above,
        _ => (over.bottom() + 6.0).min(high - height - 8.0).max(0.0),
    };
    let style = element.style();
    let _ = style.set_property("left", &format!("{}px", left.round() as i64));
    let _ = style.set_property("top", &format!("{}px", top.round() as i64));
}

/// Hides the popup over packed stages.
fn hide(popup: &NodeRef) {
    if let Some(element) = popup.cast::<HtmlElement>() {
        element.set_hidden(true);
    }
}
