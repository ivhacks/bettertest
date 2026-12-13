mod pages;
mod passkey;
mod view;

use bettertest_shared::*;
use futures::{
    StreamExt,
    future::{AbortHandle, Either, abortable, select},
};
use gloo::timers::future::TimeoutFuture;
use gloo::{
    events::{EventListener, EventListenerOptions, EventListenerPhase},
    utils::{document, window},
};
use gloo_net::{eventsource::futures::EventSource, http::Request};
use serde::de::DeserializeOwned;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, Event, HtmlAnchorElement, MouseEvent};
use yew::prelude::*;

// Who this browser is. The header reads it on every page.
thread_local! {
    static ME: RefCell<Option<Me>> = const { RefCell::new(None) };
    // The boss's certificate, for the settings page. None: plain HTTP.
    static HTTPS: RefCell<Option<Https>> = const { RefCell::new(None) };
    // Where the pipeline page's stream sends the workers.
    static WORKERS: RefCell<Option<Callback<Live<WorkersSnapshot>>>> = const { RefCell::new(None) };
    // Set once the app is up, so a page can move to another without a reload.
    static GO: RefCell<Option<Callback<String>>> = const { RefCell::new(None) };
}

fn main() {
    fade_released_buttons();
    // What the boss wrote into the document for the app to start from.
    let boot = document()
        .get_element_by_id("boot")
        .and_then(|e| e.text_content());
    let boot = boot.and_then(|json| serde_json::from_str::<Boot>(&json).ok());
    let first = boot.as_ref().and_then(|boot| boot.first.clone());
    if let Some(boot) = boot {
        ME.with(|cell| *cell.borrow_mut() = Some(boot.me));
        HTTPS.with(|cell| *cell.borrow_mut() = boot.https);
    }
    // `/` is the first pipeline's page.
    if let (Some(first), "/") = (&first, pathname().as_str()) {
        write_history(&format!("/pipeline/{first}"), true);
    }
    // Without fetching the shell a second time: it is already running.
    if let Some(url) = redirect(&here()) {
        write_history(&url, true);
    }
    // The document already painted this route's frame. Mark the app up, then drop the frame and
    // draw in the same turn, so the header is not blank between the two. The watchdog stands down
    // once data-started is set.
    if let Some(body) = document().body() {
        let _ = body.set_attribute("data-started", "");
        body.set_text_content(None);
        yew::Renderer::<App>::with_root_and_props(body.into(), AppProps { first }).render();
    }
}

// The JS the app calls: functions the document defines (index.html), so they cost no request.
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn passkey(options: String, create: bool) -> Result<JsValue, JsValue>;
    fn plot(element: &Element, figure: &str);
    fn purge(element: &Element);
}

/// Hands the workers page what the tab's stream says of the workers.
fn to_workers(live: Live<WorkersSnapshot>) {
    if let Some(workers) = WORKERS.with(|cell| cell.borrow().clone()) {
        workers.emit(live);
    }
}

/// Asks the boss who this browser is and remembers the answer for the header.
pub async fn load_me() {
    let me = fetch::<Me>(Request::get("/api/me").build()).await.ok();
    ME.with(|cell| *cell.borrow_mut() = me);
}

/// Moves to `url` (a path, and a query if it has one) inside the running shell.
pub fn navigate(url: &str) {
    if let Some(go) = GO.with(|cell| cell.borrow().clone()) {
        go.emit(url.to_string());
    }
}

/// The page at `url`, on screen or kept behind it (see `App::pages`). One pipeline page covers
/// every pipeline and its results, so switching tabs keeps the grid up until the snapshot it
/// switched to can replace it. A task page is one task's: another task's is a new page.
fn page(url: &str, shown: bool, live: bool) -> Option<Html> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    Some(match segments.as_slice() {
        [""] => html! {},
        ["pipeline", name] => {
            // `?run=<id>`: the results to show instead of the grid.
            let run = url.split_once("?run=").map(|(_, run)| run.to_string());
            html! { <pages::pipeline::PipelinePage id={name.to_string()} {run} {shown} {live} /> }
        }
        ["task", id] => {
            html! { <pages::task::TaskPage key={*id} id={id.to_string()} {shown} /> }
        }
        ["workers"] => html! { <pages::workers::WorkersPage {shown} /> },
        ["settings"] => html! { <pages::settings::SettingsPage {shown} /> },
        ["users"] => html! { <pages::users::UsersPage {shown} /> },
        ["login"] => html! { <pages::login::LoginPage /> },
        _ => return None,
    })
}

/// What kind of page `url` is: the first part of its path.
fn kind(url: &str) -> &str {
    let path = url.trim_start_matches('/');
    path.split(['/', '?', '#']).next().unwrap_or_default()
}

fn pathname() -> String {
    (window().location().pathname()).unwrap_or_else(|_| "/".to_string())
}

/// The path and query in the address bar.
fn here() -> String {
    pathname() + &window().location().search().unwrap_or_default()
}

fn write_history(url: &str, replace: bool) {
    let Ok(history) = window().history() else {
        return;
    };
    let _ = match replace {
        true => history.replace_state_with_url(&JsValue::NULL, "", Some(url)),
        false => history.push_state_with_url(&JsValue::NULL, "", Some(url)),
    };
}

/// Who this browser is, as the boss last said.
fn me() -> Option<Me> {
    ME.with(|cell| cell.borrow().clone())
}

/// Where the app sends a browser opening `url` instead: to log in first, if the boss lets nobody in
/// without; on from the login page once logged in.
fn redirect(url: &str) -> Option<String> {
    let locked_out = me().is_some_and(|me| me.role == Role::None);
    if kind(url) != "login" {
        return locked_out.then(|| format!("/login?next={url}"));
    }
    me().filter(|me| me.logged_in && !locked_out)?;
    let next = url.strip_prefix("/login?next=").unwrap_or_default();
    let app = page(next, true, false).is_some() && kind(next) != "login";
    Some(if app { next } else { "/" }.to_string())
}

/// The link a click would open, when it is one of ours and this click would have loaded it as a
/// new document. Modified clicks keep the browser's own behavior, so a new tab still works.
fn app_link(event: &Event) -> Option<String> {
    let mouse = event.dyn_ref::<MouseEvent>()?;
    let modified = mouse.meta_key() || mouse.ctrl_key() || mouse.shift_key() || mouse.alt_key();
    if mouse.button() != 0 || modified {
        return None;
    }
    let element = event.target()?.dyn_into::<Element>().ok()?;
    let anchor: HtmlAnchorElement = element.closest("a[href]").ok()??.dyn_into().ok()?;
    if anchor.has_attribute("download")
        || !matches!(anchor.target().as_str(), "" | "_self")
        || anchor.origin() != window().location().origin().ok()?
        // A page the shell draws itself. Anything else (an artifact, the API) is a real navigation.
        || page(&anchor.pathname(), true, false).is_none()
    {
        return None;
    }
    mouse.prevent_default();
    Some(anchor.pathname() + &anchor.search())
}

struct App {
    // The page's path and query.
    url: String,
    // The url of every page in the document, one of each kind: the one on screen, and the kept
    // ones, hidden, holding their data from the start, so showing one paints at once.
    pages: Vec<String>,
    notice: Option<String>,
    _pop: EventListener,
    // A tab out of sight shows no page, so it holds no stream (see follow).
    _visibility: EventListener,
    _click: EventListener,
}

enum AppMsg {
    Go(String),
    Pop,
    Visibility,
}

/// The first pipeline, which `/` shows.
#[derive(Properties, PartialEq)]
struct AppProps {
    first: Option<String>,
}

/// The pages that hold data worth painting at once, kept up from the start.
fn kept(url: &str) -> bool {
    matches!(kind(url), "pipeline" | "workers" | "settings" | "users")
}

impl Component for App {
    type Message = AppMsg;
    type Properties = AppProps;

    fn create(ctx: &Context<Self>) -> Self {
        GO.with(|cell| *cell.borrow_mut() = Some(ctx.link().callback(AppMsg::Go)));
        let pop = ctx.link().callback(|()| AppMsg::Pop);
        let visibility = ctx.link().callback(|()| AppMsg::Visibility);
        // The default listener is passive, and a passive listener cannot cancel the click, so the
        // browser would load the document anyway. Capture runs before anything else stops it.
        let mut options = EventListenerOptions::enable_prevent_default();
        options.phase = EventListenerPhase::Capture;
        let click = EventListener::new_with_options(&document(), "click", options, |event| {
            if let Some(url) = app_link(event) {
                navigate(&url);
            }
        });
        if pathname() == "/" {
            ctx.link().send_message(AppMsg::Go("/".to_string()));
        }
        let mut app = Self {
            url: here(),
            pages: vec![here()],
            notice: None,
            _pop: EventListener::new(&window(), "popstate", move |_| pop.emit(())),
            _click: click,
            _visibility: EventListener::new(&document(), "visibilitychange", move |_| {
                visibility.emit(())
            }),
        };
        app.keep_all(ctx);
        app
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            AppMsg::Go(url) => {
                self.keep_all(ctx);
                self.go(ctx, url, false);
                true
            }
            AppMsg::Pop => {
                self.url = here();
                self.go(ctx, self.url.clone(), true);
                true
            }
            AppMsg::Visibility => true,
        }
    }

    fn view(&self, _ctx: &Context<Self>) -> Html {
        // A list of its own: among unkeyed siblings, Yew would match pages by place, not by key,
        // and make each new again whenever one is added.
        let live = kept(&self.url) && !document().hidden();
        let pages: Html = (self.pages.iter())
            .map(|url| {
                let shown = *url == self.url && !document().hidden();
                let page = page(url, shown, live)
                    .unwrap_or_else(|| view::notice(&Some("Not found".into())));
                html! { <div class="page" key={kind(url)} hidden={!shown}>{ page }</div> }
            })
            .collect();
        html! {
            <>
                { view::notice(&self.notice) }
                { pages }
                { menu() }
            </>
        }
    }
}

impl App {
    /// Every kept page, once the browser may read. The pipeline page, which holds the tab's
    /// stream, is there even with no pipelines.
    fn keep_all(&mut self, ctx: &Context<Self>) {
        if me().is_none_or(|me| me.role == Role::None) {
            return;
        }
        let grid = format!(
            "/pipeline/{}",
            ctx.props().first.clone().unwrap_or_default()
        );
        for url in [grid.as_str(), "/workers", "/settings", "/users"].map(String::from) {
            if !self.pages.iter().any(|page| kind(page) == kind(&url)) {
                self.pages.push(url);
            }
        }
    }

    /// Shows `url`, or the login page to a browser that has to log in first. `/` is the grid of
    /// the pipeline shown last, or of the first.
    fn go(&mut self, ctx: &Context<Self>, url: String, replace: bool) {
        self.notice = None;
        // In the place of the page redirected from: going back would only redirect again.
        let (url, replace) = redirect(&url).map_or((url, replace), |to| (to, true));
        if kind(&url).is_empty() {
            let grid = self.pages.iter().find(|page| kind(page) == "pipeline");
            let grid = grid
                .and_then(|page| page.split('?').next())
                .map(String::from);
            // Replacing the login page that sent the browser on.
            let replace = replace || kind(&self.url) == "login";
            match grid.filter(|_| ctx.props().first.is_some()) {
                Some(grid) => self.show(grid, replace),
                None => self.notice = Some("no pipelines".into()),
            }
            return;
        }
        self.show(url, replace);
    }

    /// Puts the page at `url` on screen, in the place of the page of its kind; pages that are not
    /// kept go once left.
    fn show(&mut self, url: String, replace: bool) {
        let to = kind(&url);
        // The released mark comes off every button. The page left keeps its buttons, hidden, and
        // showing it again would play the fade of the one pressed to leave it. The list is live:
        // a button leaves it as it loses the mark, so it is walked from the end.
        if to != kind(&self.url) {
            let marked = document().get_elements_by_class_name("released");
            for button in (0..marked.length()).rev().filter_map(|i| marked.item(i)) {
                let _ = button.class_list().remove_1("released");
            }
        }
        if url != self.url {
            write_history(&url, replace);
            self.url = url.clone();
        }
        self.pages.retain(|page| kept(page) || kind(page) == to);
        match self.pages.iter_mut().find(|page| kind(page) == to) {
            Some(page) => *page = url,
            None => self.pages.push(url),
        }
    }
}

/// Cancels the run it is given the id of, all of it. What happens to its tasks arrives through the
/// live stream like any other change; `notice` hears why the boss refused.
fn cancel_run(notice: Callback<String>) -> Callback<String> {
    Callback::from(move |run| {
        let request = Request::post(&format!("/api/cancel-run/{run}")).build();
        act(request, "could not cancel the run", notice.clone());
    })
}

/// The top of every page: its header, ending in who is logged in or a way to log in, then what went
/// wrong.
fn top(crumbs: Html, actions: Html, notice: &Option<String>) -> Html {
    let account = me().map(|me| view::account(&me)).unwrap_or_default();
    html! { <>{ view::header(crumbs, actions, account) }{ view::notice(notice) }</> }
}

/// A form's submit, which stays on the page and sends `msg` instead.
fn submit<C: Component>(
    link: &yew::html::Scope<C>,
    msg: fn() -> C::Message,
) -> Callback<SubmitEvent> {
    link.callback(move |e: SubmitEvent| {
        e.prevent_default();
        msg()
    })
}

fn menu() -> Html {
    let logout = Callback::from(|_: MouseEvent| {
        spawn_local(async {
            let _ = Request::post("/api/logout").send().await;
            load_me().await;
            // A page drawn new, its header saying who is logged in now. The page this was on
            // keeps its header until it shows again.
            navigate("/login");
        });
    });
    // A passkey for the user logged in, made by this browser's authenticator.
    let passkey = Callback::from(|_: MouseEvent| {
        spawn_local(async {
            let said = match passkey::ceremony(true, serde_json::json!({ "id": null })).await {
                Ok(reply) => {
                    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap_or_default();
                    let label = reply["label"].as_str().unwrap_or_default();
                    format!("Added passkey {label}.")
                }
                Err(e) => format!("No passkey added: {e}"),
            };
            gloo::dialogs::alert(&said);
        });
    });
    me().map(|me| view::menu(&me, logout, passkey))
        .unwrap_or_default()
}

/// A pressed button, or grid cell, fades back from white once released (`@keyframes released` in
/// style.css). CSS cannot tell a release from a hover, so this marks the button the pointer went
/// down on as released when it comes up again, wherever that is. Taking the mark off at the next
/// press lets the fade start over.
fn fade_released_buttons() {
    let document = document();
    let pressed: Rc<RefCell<Option<Element>>> = Rc::default();
    let down = pressed.clone();
    EventListener::new(&document, "pointerdown", move |event| {
        let target = event.target().and_then(|t| t.dyn_into::<Element>().ok());
        let button = target.and_then(|e| e.closest("button, .icon, .cell a").ok().flatten());
        if let Some(button) = &button {
            let _ = button.class_list().remove_1("released");
        }
        *down.borrow_mut() = button;
    })
    .forget();
    EventListener::new(&document, "pointerup", move |_| {
        if let Some(button) = pressed.borrow_mut().take() {
            let _ = button.class_list().add_1("released");
        }
    })
    .forget();
}

/// What the URL names (a pipeline or task, and `?run=`), and whether the page is in sight.
#[derive(Properties, PartialEq)]
pub struct PageProps {
    #[prop_or_default]
    pub id: String,
    #[prop_or_default]
    pub run: Option<String>,
    pub shown: bool,
    // Whether to follow the tab's stream: a kept page shows.
    #[prop_or_default]
    pub live: bool,
}

/// How long the page may hear nothing from the boss before it says so. The boss pings every 15
/// seconds; a restart, a laptop waking up or a wifi blip is over well within this, and the browser
/// reconnects by itself, so a notice for each would teach people to ignore it.
const SILENCE_MS: u32 = 60_000;

/// Stops the live stream when dropped. A page holds one, so leaving the page, including by an
/// in-app navigation, hangs up instead of following a page nobody is looking at.
#[must_use = "dropping this stops the live stream"]
pub struct Followed(AbortHandle);

impl Drop for Followed {
    fn drop(&mut self) {
        // Drops what follows the stream, and with it the EventSource, which closes it.
        self.0.abort();
    }
}

/// Follows a live stream from the boss: a snapshot first, then events, until `Followed` is
/// dropped. Hearing nothing for `SILENCE_MS`, not even a ping, shows a notice until the next
/// snapshot clears it, and opens the stream again: the browser would wait forever on one that
/// silent (half open after a network change, or never answered).
fn follow<C: Component, S: DeserializeOwned + 'static>(
    link: &yew::html::Scope<C>,
    url: &str,
    live: impl Fn(Live<S>) -> C::Message + 'static,
    notice: fn(String) -> C::Message,
) -> Followed {
    let (on_live, on_notice) = (link.callback(live), link.callback(notice));
    let url = url.to_string();
    let read = async move {
        let mut heard = monotonic();
        loop {
            let subscribed = EventSource::new(&url).and_then(|mut source| {
                let messages = source.subscribe("message")?;
                let pings = source.subscribe("ping")?;
                Ok((source, futures::stream::select(messages, pings)))
            });
            match subscribed {
                // Dropping the EventSource closes it, so it lives while its messages are read.
                Ok((_source, mut messages)) => {
                    // Until an error, say from a restarting boss, or a silence.
                    while let Either::Left((Some(Ok((event, message))), _)) =
                        select(messages.next(), TimeoutFuture::new(SILENCE_MS)).await
                    {
                        heard = monotonic();
                        if event == "ping" {
                            continue;
                        }
                        let data = message.data().as_string().unwrap_or_default();
                        match serde_json::from_str(&data) {
                            Ok(live) => on_live.emit(live),
                            Err(e) => on_notice
                                .emit(format!("could not read a message from the boss: {e}")),
                        }
                    }
                }
                Err(e) => on_notice.emit(format!("could not follow {url}: {e}")),
            }
            if monotonic() - heard > f64::from(SILENCE_MS) {
                on_notice
                    .emit("the boss has not been heard from for a minute. reconnecting…".into());
                // Once a minute, not at every try.
                heard = monotonic();
            }
            // So a boss answering with errors is not asked as fast as the browser can ask.
            TimeoutFuture::new(2_000).await;
        }
    };
    let (following, stop) = abortable(read);
    spawn_local(async move {
        let _ = following.await;
    });
    Followed(stop)
}

/// Milliseconds on the browser's monotonic clock.
fn monotonic() -> f64 {
    window().performance().map_or(0.0, |p| p.now())
}

/// The boss's clock now, from what it was at `then` on the browser's. Whole milliseconds are
/// plenty, and a clock that ran backwards counts as standing still.
fn boss_now((boss, then): (u64, f64)) -> u64 {
    boss + (monotonic() - then).max(0.0) as u64
}

#[cfg(test)]
#[path = "../test/shell_nav.rs"]
mod shell_nav;

/// Sends `request` to the boss and returns its reply. Err says why not, for a notice: what the boss
/// said refusing it, or what went wrong on the way.
async fn send(request: Result<Request, gloo_net::Error>) -> Result<String, String> {
    let response = request.map_err(|e| e.to_string())?.send().await;
    let response = response.map_err(|e| e.to_string())?;
    let body = response.text().await.map_err(|e| e.to_string())?;
    if response.ok() { Ok(body) } else { Err(body) }
}

async fn fetch<T: DeserializeOwned>(
    request: Result<Request, gloo_net::Error>,
) -> Result<T, String> {
    serde_json::from_str(&send(request).await?).map_err(|e| e.to_string())
}

/// Sends `request`, whose effect arrives through the live stream; `notice` hears `failed` and why
/// the boss refused it.
fn act(request: Result<Request, gloo_net::Error>, failed: &'static str, notice: Callback<String>) {
    spawn_local(async move {
        if let Err(e) = send(request).await {
            notice.emit(format!("{failed}: {e}"));
        }
    });
}

/// Sends `request` for `link`'s component, which then hears the boss's json reply through `then`,
/// or why there is none through `refused`.
fn load<C: Component, T: DeserializeOwned + 'static>(
    link: &yew::html::Scope<C>,
    request: Result<Request, gloo_net::Error>,
    then: impl FnOnce(T) -> C::Message + 'static,
    refused: impl FnOnce(String) -> C::Message + 'static,
) {
    let link = link.clone();
    spawn_local(async move {
        link.send_message(fetch(request).await.map_or_else(refused, then));
    });
}

fn value(input: &NodeRef) -> String {
    (input.cast::<web_sys::HtmlInputElement>()).map_or_else(String::new, |i| i.value())
}
