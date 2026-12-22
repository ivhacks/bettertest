// The users page: who may do what, and how each logs in.

use crate::{emptying, load, passkey, send, submit, value, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use serde_json::json;
use yew::prelude::*;

#[derive(Default)]
pub struct UsersPage {
    users: Vec<User>,
    // Only the newest load's users show. Its number also rebuilds the role dropdowns: one the boss
    // refused a change for must show what really is, though the data did not change. Not the
    // buttons: one rebuilt under a press gets no click.
    loads: crate::Loads,
    notice: Option<String>,
    // A change sent and not yet answered: another press would send it again, and the boss refuse it
    // (a user added twice) or make another (a second token, never shown).
    sending: bool,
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
    // The load's number, and what it read.
    Loaded(u32, Vec<User>),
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
        self.sending = true;
        crate::change(ctx.link(), sent, UsersMsg::Notice, UsersMsg::Load);
    }

    /// Asks the boss at `url` to make user `id` something it hands over this once, which `made`
    /// shows.
    fn make<T: serde::de::DeserializeOwned + 'static>(
        &mut self,
        ctx: &Context<Self>,
        url: &str,
        id: i64,
        made: impl FnOnce(T) -> UsersMsg + 'static,
    ) {
        self.notice = None;
        self.sending = true;
        let request = Request::post(url).json(&json!({ "id": id }));
        load(ctx.link(), request, made, UsersMsg::Notice);
    }

    fn name(&self, id: i64) -> &str {
        (self.users.iter().find(|u| u.id == id)).map_or("", |u| u.name.as_str())
    }
}

impl Component for UsersPage {
    type Message = UsersMsg;
    type Properties = ();

    // Users change rarely and mostly here: read as the tab opens and after each change. The boss
    // lists them for an admin alone, so anyone else hears why not as the boss would say it.
    fn create(ctx: &Context<Self>) -> Self {
        Self {
            notice: crate::admin_only(ctx.link(), UsersMsg::Load),
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            UsersMsg::Post(..)
            | UsersMsg::NewToken(_)
            | UsersMsg::NewCertificate(_)
            | UsersMsg::NewPasskey(_)
            | UsersMsg::SetPassword
            | UsersMsg::Add
                if self.sending =>
            {
                return false;
            }
            // A change is answered by the load after it, or by why there is none.
            UsersMsg::Load => {
                self.sending = false;
                let n = self.loads.ask();
                let request = Request::get("/api/users").build();
                let loaded = move |users| UsersMsg::Loaded(n, users);
                load(ctx.link(), request, loaded, UsersMsg::Notice);
                return false;
            }
            UsersMsg::Loaded(n, users) => {
                if !self.loads.newest(n) {
                    return false;
                }
                self.users = users;
            }
            UsersMsg::Notice(text) => {
                self.sending = false;
                self.notice = Some(text);
            }
            UsersMsg::Post(url, body) => self.change(ctx, send(Request::post(url).json(&body))),
            UsersMsg::AskPassword(id) => self.password_for = Some(id),
            UsersMsg::Cancel => {
                self.password_for = None;
                self.secret = None;
            }
            UsersMsg::NewCertificate(id) => {
                let made = |made: NewCertificate| {
                    let label = made.label;
                    let about = html! {
                        <>
                            <a href={format!("data:application/x-pkcs12;base64,{}", made.p12)} download={format!("{label}.p12")}>
                                { format!("Download {label}.p12") }
                            </a>
                            { ", then import it into the browser (Settings, Certificates, Import) with this password. Both are shown this once." }
                        </>
                    };
                    UsersMsg::Secret(format!("Certificate {label}"), about, made.password)
                };
                self.make(ctx, "/api/new-certificate", id, made);
                return false;
            }
            UsersMsg::NewPasskey(id) => {
                self.change(ctx, passkey::add(Some(id)));
                return false;
            }
            UsersMsg::NewToken(id) => {
                let name = self.name(id).to_string();
                let made = move |NewToken { token }| {
                    let about =
                        html! { "Shown this once: copy it now. Scripts and curl send it as" };
                    let header = format!("Authorization: Bearer {token}");
                    UsersMsg::Secret(format!("A token for {name}"), about, header)
                };
                self.make(ctx, "/api/new-token", id, made);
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
                let sent = send(Request::post("/api/add-user").json(&body));
                let typed = vec![self.new_name.clone(), self.new_password.clone()];
                self.change(ctx, emptying(sent, typed));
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
                <input ref={self.new_password.clone()} type="password" placeholder="password, 8 or more" autocomplete="new-password" minlength="8" required=true />
                <button class="primary" type="submit">{ "Add User" }</button>
            </form>
        };
        let window = self.password_for.map(|id| {
            let name = self.name(id);
            let form = html! {
                <form onsubmit={submit(link, || UsersMsg::SetPassword)}>
                    <p><input ref={self.password.clone()} type="password" placeholder="8 or more characters" autocomplete="new-password" minlength="8" required=true /></p>
                    <div class="buttons">
                        <button type="button" onclick={link.callback(|_| UsersMsg::Cancel)}>{ "Cancel" }</button>
                        <button class="primary" type="submit">{ "Set Password" }</button>
                    </div>
                </form>
            };
            view::window(&format!("Password for {name}"), form)
        });
        let secret_window = self.secret.as_ref().map(|(title, about, secret)| {
            let body = html! {
                <>
                    <p>{ about.clone() }</p>
                    <pre class="token">{ secret }</pre>
                    <div class="buttons"><button class="primary" onclick={link.callback(|_| UsersMsg::Cancel)}>{ "Done" }</button></div>
                </>
            };
            view::window(title, body)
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
                    { view::users(&self.users, self.loads.0, &actions) }
                    <p class="hint">{ "To lock the boss down: add an admin with a password, then lower logged out." }</p>
                </>
            },
            true => crate::not_loaded(self.notice.is_some(), "/users"),
        };
        html! {
            <>
                { crate::plain(self.notice.as_deref(), body) }
                { for window }
                { for secret_window }
            </>
        }
    }
}
