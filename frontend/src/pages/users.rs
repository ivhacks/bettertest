// The users page: who may do what, and how each logs in.

use crate::{load, passkey, send, submit, top, value, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use serde_json::json;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

#[derive(Default)]
pub struct UsersPage {
    users: Vec<User>,
    // Bumped by every load, to rebuild the role dropdowns: one the boss refused a change for must
    // show what really is, though the data did not change. Not the buttons: one rebuilt under a
    // press gets no click.
    loads: u32,
    notice: Option<String>,
    // The user the set-password window is open for.
    password_for: Option<i64>,
    // A secret the boss hands over this once (an API token, a certificate's password): the
    // window's title, what it says about it, and the secret.
    secret: Option<(String, Html, String)>,
    new_name: NodeRef,
    new_role: NodeRef,
    new_password: NodeRef,
    password: NodeRef,
}

pub enum UsersMsg {
    Load,
    Loaded(Vec<User>),
    Notice(String),
    // A change: its url, and the json it sends.
    Post(&'static str, serde_json::Value),
    AskPassword(i64),
    NewToken(i64),
    NewCertificate(i64),
    Secret(String, Html, String),
    NewPasskey(i64),
    Cancel,
    SetPassword,
    Add,
}

impl UsersPage {
    /// Sends a change, then reloads the users, or shows why it was refused.
    fn change(
        &mut self,
        ctx: &Context<Self>,
        sent: impl Future<Output = Result<String, String>> + 'static,
    ) {
        self.notice = None;
        let link = ctx.link().clone();
        spawn_local(async move {
            if let Err(e) = sent.await {
                link.send_message(UsersMsg::Notice(e));
            }
            // The page may show a choice the boss refused: show what really is.
            link.send_message(UsersMsg::Load);
        });
    }

    fn name(&self, id: i64) -> &str {
        (self.users.iter().find(|u| u.id == id)).map_or("", |u| u.name.as_str())
    }
}

impl Component for UsersPage {
    type Message = UsersMsg;
    type Properties = crate::PageProps;

    // Users change rarely and mostly here: read as the tab opens and after each change. The boss
    // lists them for an admin alone, so anyone else hears why not as the boss would say it.
    fn create(ctx: &Context<Self>) -> Self {
        let me = crate::me().filter(|me| me.role < Role::Admin);
        let refused = me.map(|me| me.refused(Role::Admin));
        if refused.is_none() {
            ctx.link().send_message(UsersMsg::Load);
        }
        Self {
            notice: refused,
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            UsersMsg::Load => {
                let request = Request::get("/api/users").build();
                load(ctx.link(), request, UsersMsg::Loaded, UsersMsg::Notice);
                return false;
            }
            UsersMsg::Loaded(users) => {
                self.users = users;
                self.loads += 1;
            }
            UsersMsg::Notice(text) => self.notice = Some(text),
            UsersMsg::Post(url, body) => self.change(ctx, send(Request::post(url).json(&body))),
            UsersMsg::AskPassword(id) => self.password_for = Some(id),
            UsersMsg::Cancel => {
                self.password_for = None;
                self.secret = None;
            }
            UsersMsg::NewCertificate(id) => {
                self.notice = None;
                let request = Request::post("/api/new-certificate").json(&json!({ "id": id }));
                let made = |NewCertificate {
                                label,
                                p12,
                                password,
                            }| {
                    let about = html! {
                        <>
                            <a href={format!("data:application/x-pkcs12;base64,{p12}")} download={format!("{label}.p12")}>
                                { format!("Download {label}.p12") }
                            </a>
                            { ", then import it into the browser (Settings, Certificates, Import) with this password. Both are shown this once." }
                        </>
                    };
                    UsersMsg::Secret(format!("Certificate {label}"), about, password)
                };
                load(ctx.link(), request, made, UsersMsg::Notice);
                return false;
            }
            UsersMsg::NewPasskey(id) => {
                self.change(ctx, passkey::ceremony(true, json!({ "id": id })));
                return false;
            }
            UsersMsg::NewToken(id) => {
                let name = self.name(id).to_string();
                let request = Request::post("/api/new-token").json(&json!({ "id": id }));
                let made = move |NewToken { token }| {
                    let about =
                        html! { "Shown this once: copy it now. Scripts and curl send it as" };
                    let header = format!("Authorization: Bearer {token}");
                    UsersMsg::Secret(format!("A token for {name}"), about, header)
                };
                load(ctx.link(), request, made, UsersMsg::Notice);
                return false;
            }
            UsersMsg::Secret(title, about, secret) => {
                self.secret = Some((title, about, secret));
                ctx.link().send_message(UsersMsg::Load);
            }
            UsersMsg::SetPassword => {
                if let Some(id) = self.password_for.take() {
                    let body = json!({ "id": id, "password": value(&self.password) });
                    self.change(ctx, send(Request::post("/api/set-password").json(&body)));
                }
            }
            UsersMsg::Add => {
                let role = self.new_role.cast::<web_sys::HtmlSelectElement>();
                let role = role.map(|s| s.value()).unwrap_or_default();
                let body = json!({ "name": value(&self.new_name), "role": role, "password": value(&self.new_password) });
                for input in [&self.new_name, &self.new_password] {
                    if let Some(input) = input.cast::<HtmlInputElement>() {
                        input.set_value("");
                    }
                }
                self.change(ctx, send(Request::post("/api/add-user").json(&body)));
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        let add = html! {
            <form class="add" onsubmit={submit(link, || UsersMsg::Add)}>
                <input ref={self.new_name.clone()} type="text" placeholder="name" required=true />
                <select ref={self.new_role.clone()}>
                    <option value="read">{ "read" }</option>
                    <option value="write" selected=true>{ "write" }</option>
                    <option value="admin">{ "admin" }</option>
                </select>
                <input ref={self.new_password.clone()} type="password" placeholder="password, 8 or more" autocomplete="new-password" required=true />
                <button class="primary" type="submit">{ "Add User" }</button>
            </form>
        };
        let window = self.password_for.map(|id| {
            let name = self.name(id);
            html! {
                <div class="backdrop">
                    <form class="window" role="dialog" onsubmit={submit(link, || UsersMsg::SetPassword)}>
                        <h2>{ format!("Password for {name}") }</h2>
                        <p><input ref={self.password.clone()} type="password" placeholder="8 or more characters" autocomplete="new-password" required=true /></p>
                        <div class="buttons">
                            <button type="button" onclick={link.callback(|_| UsersMsg::Cancel)}>{ "Cancel" }</button>
                            <button class="primary" type="submit">{ "Set Password" }</button>
                        </div>
                    </form>
                </div>
            }
        });
        let secret_window = self.secret.as_ref().map(|(title, about, secret)| {
            html! {
                <div class="backdrop">
                    <div class="window" role="dialog">
                        <h2>{ title }</h2>
                        <p>{ about.clone() }</p>
                        <pre class="token">{ secret }</pre>
                        <div class="buttons"><button class="primary" onclick={link.callback(|_| UsersMsg::Cancel)}>{ "Done" }</button></div>
                    </div>
                </div>
            }
        });
        let post = |url| link.callback(move |id| UsersMsg::Post(url, json!({ "id": id })));
        let actions = view::UserActions {
            change: link.callback(|(id, role)| {
                UsersMsg::Post("/api/set-role", json!({ "id": id, "role": role }))
            }),
            password: link.callback(UsersMsg::AskPassword),
            token: link.callback(UsersMsg::NewToken),
            certificate: link.callback(UsersMsg::NewCertificate),
            passkey: link.callback(UsersMsg::NewPasskey),
            revoke: post("/api/revoke-credential"),
            remove: post("/api/remove-user"),
        };
        // Only an admin gets the users, logged out among them: no one else gets the form.
        let body = match self.users.is_empty() {
            false => html! {
                <>
                    { add }
                    { view::users(&self.users, self.loads, &actions) }
                    <p class="hint">{ "To lock the boss down: add an admin with a password, then lower logged out." }</p>
                </>
            },
            true if self.notice.is_none() => view::loading(),
            // Under why not, the way on where logging in could help.
            true => html! {
                if crate::me().is_some_and(|me| !me.logged_in) {
                    <a href="/login?next=/users">{ "Log In" }</a>
                }
            },
        };
        html! {
            <>
                { top(html! {}, html! {}, &self.notice) }
                <main>{ body }</main>
                { for window }
                { for secret_window }
            </>
        }
    }
}
