mod font;
mod graph;
mod pages;
mod passkey;
mod view;
mod wires;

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
use gloo_net::{
    eventsource::futures::EventSource,
    http::{Method, Request},
};
use serde::de::DeserializeOwned;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, js_sys, spawn_local};
use web_sys::{Element, Event, HtmlAnchorElement, MouseEvent};
use yew::prelude::*;

thread_local! {
    // What the boss wrote into the document for the app to start from.
    static BOOT: RefCell<Option<Boot>> = const { RefCell::new(None) };
    // Where the pipeline page's stream sends the workers.
    static WORKERS: RefCell<Option<Callback<Live<WorkersSnapshot>>>> = const { RefCell::new(None) };
    // The task or history page, to draw again once a worker is called something else.
    static RENAMED: RefCell<Option<Callback<()>>> = const { RefCell::new(None) };
    // Set once the app is up, so a page can move to another without a reload.
    static APP: RefCell<Option<yew::html::Scope<App>>> = const { RefCell::new(None) };
}

fn main() {
    fade_released_buttons();
    let boot = document()
        .get_element_by_id("boot")
        .and_then(|e| serde_json::from_str(&e.text_content()?).ok());
    BOOT.with(|cell| *cell.borrow_mut() = boot);
    // The document already painted this route's frame. Once a press on it is over (`pressed`),
    // mark the app up, then drop the frame and draw in the same turn, so the header is not blank
    // between the two. The watchdog stands down once data-started is set.
    spawn_local(async {
        pressed().await;
        if let Some(body) = document().body() {
            let _ = body.set_attribute("data-started", "");
            body.set_text_content(None);
            yew::Renderer::<App>::with_root(body.into()).render();
        }
    });
}

// The JS the app calls: functions the document defines (index.html), so they cost no request.
#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(catch)]
    async fn passkey(options: String, create: bool) -> Result<JsValue, JsValue>;
    fn plot(element: &Element, figure: &str);
    fn purge(element: &Element);
    #[wasm_bindgen(js_name = openTerminal)]
    fn open_terminal(element: &Element, url: &str);
    #[wasm_bindgen(js_name = closeTerminal)]
    fn close_terminal(element: &Element);
    async fn pressed();
}

/// Hands the workers page what the tab's stream says of the workers, once what each is called is
/// learned from it. Whether any is called something else now.
fn to_workers(live: Live<WorkersSnapshot>) -> bool {
    let renamed = view::learn_workers(&live);
    if let Some(workers) = WORKERS.with(|cell| cell.borrow().clone()) {
        workers.emit(live);
    }
    if renamed && let Some(page) = RENAMED.with(|cell| cell.borrow().clone()) {
        page.emit(());
    }
    renamed
}

/// Moves to `url` (a path, and a query if it has one) inside the running shell.
pub fn navigate(url: &str) {
    to_app(AppMsg::Go(url.to_string()));
}

/// Once the browser has painted what is drawn now: its next frame, then a turn after it.
async fn painted() {
    let frame = js_sys::Promise::new(&mut |paint, _| {
        let _ = window().request_animation_frame(&paint);
    });
    let _ = JsFuture::from(frame).await;
    TimeoutFuture::new(0).await;
}

fn to_app(msg: AppMsg) {
    if let Some(app) = APP.with(|cell| cell.borrow().clone()) {
        app.send_message(msg);
    }
}

/// The page at `url`, on screen or kept behind it (see `App::pages`). One pipeline page covers
/// every pipeline and its results, so switching tabs keeps the grid up until the snapshot it
/// switched to can replace it. A task page is one task's: another task's is a new page.
fn page(url: &str, shown: bool, live: bool) -> Option<Html> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    Some(match segments.as_slice() {
        [""] => view::notice("no pipelines"),
        ["pipeline", name] => {
            // `?run=<id>`: the results to show instead of the grid.
            let url = url.split('#').next().unwrap_or(url);
            let run = url.split_once("?run=").map(|(_, run)| run.to_string());
            html! { <pages::pipeline::PipelinePage id={name.to_string()} {run} {shown} {live} /> }
        }
        ["pipeline", pipeline, "task_history", task] => {
            // `?before=<task run>`: the runs older than that one.
            let before = url.split_once("?before=").map(|(_, task)| task.to_string());
            html! {
                <pages::history::HistoryPage key={url} pipeline={pipeline.to_string()} task={task.to_string()} {before} {shown} />
            }
        }
        ["task", id] => html! { <pages::task::TaskPage key={*id} id={id.to_string()} {shown} /> },
        ["workers"] => html! { <pages::workers::WorkersPage {shown} /> },
        ["settings"] => html! { <pages::settings::SettingsPage /> },
        ["users"] => html! { <pages::users::UsersPage /> },
        ["secrets"] => html! { <pages::secrets::SecretsPage /> },
        ["login"] => html! { <pages::login::LoginPage /> },
        _ => return None,
    })
}

/// What kind of page `url` is: the first part of its path, or `task_history`, a page of its own
/// under a pipeline's.
fn kind(url: &str) -> &str {
    let path = url.trim_start_matches('/');
    let mut parts = path.split(['?', '#']).next().unwrap_or(path).split('/');
    let first = parts.next().unwrap_or_default();
    match parts.nth(1) {
        Some(history @ "task_history") => history,
        _ => first,
    }
}

/// The path, query and fragment in the address bar.
fn here() -> String {
    let location = window().location();
    location.pathname().unwrap_or_default()
        + &location.search().unwrap_or_default()
        + &location.hash().unwrap_or_default()
}

/// Where the artifacts of `task` are: the boss's host, at the port that serves them in an origin of
/// their own.
fn artifacts_of(task: &TaskRun) -> String {
    format!("{}/{}", artifacts_origin(), task.ran())
}

/// The origin the boss serves artifacts from: its own host, another port.
fn artifacts_origin() -> String {
    let location = window().location();
    let protocol = location.protocol().unwrap_or_default();
    let host = location.hostname().unwrap_or_default();
    let port = boot(|boot| boot.artifact_port).unwrap_or_default();
    format!("{protocol}//{host}:{port}")
}

/// What `read` reads of what the boss wrote into the document, if it wrote it.
fn boot<T>(read: impl FnOnce(&Boot) -> T) -> Option<T> {
    BOOT.with(|cell| cell.borrow().as_ref().map(read))
}

/// Who this browser is.
fn me() -> Option<Me> {
    boot(|boot| boot.me.clone())
}

/// The first pipeline, which `/` shows.
fn first() -> Option<String> {
    boot(|boot| boot.first.clone())?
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
    let element = event.target()?.dyn_into::<Element>().ok()?;
    let anchor: HtmlAnchorElement = element.closest("a[href]").ok()??.dyn_into().ok()?;
    if mouse.button() != 0
        || modified
        || anchor.has_attribute("download")
        || !matches!(anchor.target().as_str(), "" | "_self")
        || anchor.origin() != window().location().origin().ok()?
        // A page the shell draws itself. Anything else (an artifact, the API) is a real navigation.
        || page(&anchor.pathname(), true, false).is_none()
    {
        return None;
    }
    mouse.prevent_default();
    Some(anchor.pathname() + &anchor.search() + &anchor.hash())
}

struct App {
    // The page's path and query.
    url: String,
    // The url of every page in the document, one of each kind: the one on screen, and the kept
    // ones, hidden, holding their data, so showing one paints at once.
    pages: Vec<String>,
    _listeners: Vec<EventListener>,
}

/// How showing a page goes into the browser's history.
enum Entry {
    // A new entry, which going back leaves.
    Push,
    // In place of the one there: the page the address bar names already, or one redirected from.
    Replace,
}

enum AppMsg {
    Go(String),
    Pop,
    Warm,
}

/// The pages worth keeping (`/` is a pipeline's). A browser that may read nothing only ever shows
/// the login page (see `redirect`).
fn kept(url: &str) -> bool {
    matches!(
        kind(url),
        "" | "pipeline" | "workers" | "settings" | "users" | "secrets"
    )
}

impl Component for App {
    type Message = AppMsg;
    type Properties = ();

    fn create(ctx: &Context<Self>) -> Self {
        let link = ctx.link();
        APP.with(|cell| *cell.borrow_mut() = Some(link.clone()));
        // A tab out of sight shows no page, so it holds no stream (see follow).
        let pop = link.callback(|()| AppMsg::Pop);
        let visibility = pop.clone();
        // The default listener is passive, and a passive listener cannot cancel the click, so the
        // browser would load the document anyway. Capture runs before anything else stops it.
        let mut options = EventListenerOptions::enable_prevent_default();
        options.phase = EventListenerPhase::Capture;
        let click = EventListener::new_with_options(&document(), "click", options, |event| {
            if let Some(url) = app_link(event) {
                navigate(&url);
            }
        });
        let listeners = vec![
            click,
            EventListener::new(&window(), "popstate", move |_| pop.emit(())),
            EventListener::new(&document(), "visibilitychange", move |_| {
                visibility.emit(())
            }),
        ];
        let mut app = Self {
            url: here(),
            pages: vec![],
            _listeners: listeners,
        };
        // Without fetching the shell a second time: it is already running.
        app.go(here(), Entry::Replace);
        app
    }

    fn update(&mut self, _ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            AppMsg::Go(url) => self.go(url, Entry::Push),
            AppMsg::Pop => self.go(here(), Entry::Replace),
            // Once every page is up, the next snapshot changes none of them.
            AppMsg::Warm => return self.keep_all(),
        }
        true
    }

    fn view(&self, _ctx: &Context<Self>) -> Html {
        // A list of its own: among unkeyed siblings, Yew would match pages by place, not by key,
        // and make each new again whenever one is added.
        // Whatever page shows, so moving between them never opens it again.
        let live = !document().hidden();
        let pages: Html = (self.pages.iter())
            .map(|url| {
                let shown = *url == self.url && live;
                let page = page(url, shown, live).unwrap_or_else(|| view::notice("Not found"));
                html! { <div class="page" key={kind(url)} hidden={!shown}>{ page }</div> }
            })
            .collect();
        html! {
            <>
                { pages }
                { menu() }
            </>
        }
    }
}

impl App {
    /// Every kept page, and whether any was not there yet. The pipeline page, which holds the tab's
    /// stream, is there even with no pipelines.
    fn keep_all(&mut self) -> bool {
        let grid = format!("/pipeline/{}", first().unwrap_or_default());
        // Kept for anyone, as the users page is: only an admin's asks the boss for anything.
        let urls = [grid.as_str(), "/workers", "/settings", "/users", "/secrets"];
        let kept = self.pages.len();
        for url in urls.map(String::from) {
            if !self.pages.iter().any(|page| kind(page) == kind(&url)) {
                self.pages.push(url);
            }
        }
        self.pages.len() > kept
    }

    /// Shows `url`, or the login page to a browser that has to log in first. `/` is the grid of
    /// the pipeline shown last, or of the first.
    fn go(&mut self, url: String, entry: Entry) {
        // In the place of the page redirected from: going back would only redirect again.
        let (mut url, entry) = redirect(&url).map_or((url, entry), |to| (to, Entry::Replace));
        if let (Some(first), "") = (first(), kind(&url)) {
            let grid = self.pages.iter().find(|page| kind(page) == "pipeline");
            let grid = grid.and_then(|page| page.split(['?', '#']).next());
            url = grid.map_or(format!("/pipeline/{first}"), String::from);
        }
        self.show(url, entry);
        // After the page shown; a task page's once painted (see follow). Logging in loads anew.
        if kept(&self.url) {
            self.keep_all();
        }
    }

    /// Puts the page at `url` on screen, in the place of the page of its kind; pages that are not
    /// kept go once left.
    fn show(&mut self, url: String, entry: Entry) {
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
            if let Ok(history) = window().history() {
                let _ = match entry {
                    Entry::Replace => {
                        history.replace_state_with_url(&JsValue::NULL, "", Some(&url))
                    }
                    Entry::Push => history.push_state_with_url(&JsValue::NULL, "", Some(&url)),
                };
            }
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
fn top(crumbs: Html, actions: Html, notice: Option<&str>) -> Html {
    let account = me().map(|me| view::account(&me)).unwrap_or_default();
    html! { <>{ view::header(crumbs, actions, account) }{ for notice.map(view::notice) }</> }
}

/// A page with nothing in its header but the icons: its top, then `body` as its main.
fn plain(notice: Option<&str>, body: Html) -> Html {
    html! { <>{ top(html! {}, html! {}, notice) }<main>{ body }</main></> }
}

/// What a page shows without its data: Loading, or under why there is none (there is no such thing, or
/// no boss), the way on.
fn no_data(notice: Option<&str>) -> Html {
    let body = match notice {
        Some(_) => html! { <a href="/">{ "Back to Pipelines" }</a> },
        None => view::loading(),
    };
    plain(notice, body)
}

/// For a page only an admin gets the data of: why anyone else does not, as the boss would say it,
/// or None for an admin, for whom `load` is sent at once.
fn admin_only<C: Component>(link: &yew::html::Scope<C>, load: C::Message) -> Option<String> {
    let refused = me()
        .filter(|me| me.role < Role::Admin)
        .map(|me| me.refused(Role::Admin));
    if refused.is_none() {
        link.send_message(load);
    }
    refused
}

/// What such a page shows until its data arrives: Loading, or once `refused`, under why not, the
/// way to log in back to `page`, where logging in could help.
fn not_loaded(refused: bool, page: &str) -> Html {
    match refused {
        false => view::loading(),
        true => html! {
            if me().is_some_and(|me| !me.logged_in) {
                <a href={format!("/login?next={page}")}>{ "Log In" }</a>
            }
        },
    }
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
            // A new document: nothing the app holds was loaded for someone else.
            let _ = window().location().set_href("/login");
        });
    });
    // A passkey for the user logged in, made by this browser's authenticator.
    let passkey = Callback::from(|_: MouseEvent| {
        spawn_local(async {
            let said = match passkey::add(None).await {
                Ok(label) => format!("Added passkey {label}."),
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
        let button = target.and_then(|e| {
            e.closest("button, .icon, a.cell, a.bar, a.task-row, a.task-cell-link, .group-bar, .history a")
                .ok()
                .flatten()
        });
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
    // Whether to follow the tab's stream: while the tab is in sight.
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
/// silent (half open after a network change, or never answered). Once the boss has no such thing,
/// the notice is `missing`, if given, and it stops.
fn follow<C: Component, S: DeserializeOwned + 'static>(
    link: &yew::html::Scope<C>,
    url: &str,
    live: impl Fn(Live<S>) -> C::Message + 'static,
    notice: fn(String) -> C::Message,
    missing: Option<&'static str>,
) -> Followed {
    let on_live = link.callback(live);
    // The one part that depends on what the stream carries: the rest is built once for all.
    let read = Callback::from(move |data: String| {
        let live: Live<S> = serde_json::from_str(&data).map_err(|e| e.to_string())?;
        let snapshot = matches!(live, Live::Snapshot(_));
        on_live.emit(live);
        Ok(snapshot)
    });
    follow_data(url.to_string(), read, link.callback(notice), missing)
}

/// `follow` for any stream: `on_data` reads each message, and says whether it was a snapshot.
fn follow_data(
    url: String,
    on_data: Callback<String, Result<bool, String>>,
    on_notice: Callback<String>,
    missing: Option<&'static str>,
) -> Followed {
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
                        // A boss deployed anew under the page: this app may not read it right.
                        let build = message.last_event_id();
                        if boot(|boot| !build.is_empty() && build != boot.build) == Some(true) {
                            let _ = window().location().reload();
                            return;
                        }
                        if event == "ping" {
                            continue;
                        }
                        match on_data.emit(message.data().as_string().unwrap_or_default()) {
                            // Painted before the next part, and the pages kept behind it.
                            Ok(true) => {
                                painted().await;
                                to_app(AppMsg::Warm);
                            }
                            Ok(false) => {}
                            Err(e) => on_notice
                                .emit(format!("could not read a message from the boss: {e}")),
                        }
                    }
                }
                Err(e) => on_notice.emit(format!("could not follow {url}: {e}")),
            }
            // The browser does not say why a stream failed; the boss does, when asked again.
            let ask = || Request::get(&url).method(Method::HEAD).send();
            if let Some(missing) = missing
                && ask().await.is_ok_and(|r| matches!(r.status(), 400 | 404))
            {
                on_notice.emit(missing.into());
                return;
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

/// The boss's clock as it read at a moment on the browser's monotonic clock, `then`: a page's
/// times count up from there, whatever the browser's wall clock says.
#[derive(Default)]
struct BossClock {
    boss: u64,
    then: f64,
}

impl BossClock {
    /// The boss's clock, which reads `boss` now.
    fn new(boss: u64) -> Self {
        let then = monotonic();
        Self { boss, then }
    }

    /// What the boss's clock reads now. Whole milliseconds are plenty, and a clock that ran
    /// backwards counts as standing still.
    fn now(&self) -> u64 {
        self.boss + (monotonic() - self.then).max(0.0) as u64
    }
}

/// Live changes drawn at most once a window: the first at once (a new run, a click of Cancel Run),
/// those that come in the window after it together at its end. `T` is the window's timer, which
/// ends it when dropped, so a page that goes takes its window with it.
struct Throttle<T> {
    window: Option<T>,
    open: Box<dyn Fn() -> T>,
    // Whether a change came in the window, and waits to be drawn at its end.
    stale: bool,
}

impl<T> Throttle<T> {
    fn new(open: impl Fn() -> T + 'static) -> Self {
        let open = Box::new(open);
        Self {
            window: None,
            open,
            stale: false,
        }
    }

    /// A change came: whether to draw it now, as the first in a while, or one that cannot wait
    /// (`now`), which draws what waited with it.
    fn change(&mut self, now: bool) -> bool {
        if self.window.is_none() {
            self.window = Some((self.open)());
        } else if !now {
            self.stale = true;
            return false;
        }
        self.stale = false;
        true
    }

    /// The window is over: whether changes waited in it, to draw now, in a window of their own.
    fn over(&mut self) -> bool {
        self.window = None;
        std::mem::take(&mut self.stale) && self.change(true)
    }

    /// Forgets the window and what waited in it, for a page that draws anyway.
    fn cancel(&mut self) {
        self.window = None;
        self.stale = false;
    }
}

impl Throttle<gloo::timers::callback::Timeout> {
    /// Windows of `ms`, at whose end the page gets `over`.
    fn every<C: Component>(link: &yew::html::Scope<C>, ms: u32, over: fn() -> C::Message) -> Self {
        let over = link.callback(move |()| over());
        Self::new(move || {
            let over = over.clone();
            gloo::timers::callback::Timeout::new(ms, move || over.emit(()))
        })
    }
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
    match response.ok() {
        true => Ok(body),
        false => Err(refusal(response.status(), &response.status_text(), body)),
    }
}

/// Why the boss refused a request: what it said, or with nothing said (a proxy before it, say),
/// its status, so a notice is never blank.
fn refusal(status: u16, text: &str, body: String) -> String {
    match body.trim().is_empty() {
        true => format!("{status} {text}").trim_end().to_string(),
        false => body,
    }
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
        let reply = send(request).await;
        let json = reply.and_then(|body| serde_json::from_str(&body).map_err(|e| e.to_string()));
        link.send_message(json.map_or_else(refused, then));
    });
}

/// Counts the loads a page has asked for, so only the newest one's reply shows: a page that changes
/// something loads again after each change, and replies can come in any order. An older one coming
/// last would show what is no longer so.
#[derive(Default)]
struct Loads(u32);

impl Loads {
    /// One more load: its number, which its reply comes back with.
    fn ask(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(1);
        self.0
    }

    /// Whether `n`'s reply is the newest load's.
    fn newest(&self, n: u32) -> bool {
        n == self.0
    }
}

/// Waits for `sent`, a change the boss may refuse, then sends `link`'s component `reload`, having
/// first told it through `refused` why the boss refused, if it did. The page may show
/// a choice the boss refused: it then shows what really is.
fn change<C: Component>(
    link: &yew::html::Scope<C>,
    sent: impl Future<Output = Result<String, String>> + 'static,
    refused: fn(String) -> C::Message,
    reload: C::Message,
) {
    let link = link.clone();
    spawn_local(async move {
        if let Err(e) = sent.await {
            link.send_message(refused(e));
        }
        link.send_message(reload);
    });
}

fn value(input: &NodeRef) -> String {
    (input.cast::<web_sys::HtmlInputElement>()).map_or_else(String::new, |i| i.value())
}

/// `sent`, a change typed into `inputs`, which empty for the next once the boss takes it. One it
/// refuses keeps what was typed, to fix and send again.
async fn emptying(
    sent: impl Future<Output = Result<String, String>>,
    inputs: Vec<NodeRef>,
) -> Result<String, String> {
    let reply = sent.await;
    if reply.is_ok() {
        for input in inputs
            .iter()
            .filter_map(NodeRef::cast::<web_sys::HtmlInputElement>)
        {
            input.set_value("");
        }
    }
    reply
}
