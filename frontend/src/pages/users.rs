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
    // Bumped by every load, to rebuild the table: a dropdown the boss refused a change for must
    // show what really is, though the data did not change.
    loads: u32,
    notice: Option<String>,
    // The user the set-password window is open for.
    password_for: Option<i64>,
    // A new API token, and whose it is.
    new_token: Option<(String, NewToken)>,
    new_certificate: Option<NewCertificate>,
    new_name: NodeRef,
    new_role: NodeRef,
    new_password: NodeRef,
    password: NodeRef,
}

pub enum UsersMsg {
    Load,
    Loaded(Vec<User>),
    Notice(String),
    Role(i64, Role),
    AskPassword(i64),
    NewToken(i64),
    TokenMade(String, NewToken),
    NewCertificate(i64),
    CertificateMade(NewCertificate),
    NewPasskey(i64),
    Revoke(i64),
    Cancel,
    SetPassword,
    Remove(i64),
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

    /// Posts `body` to `url`, as a change.
    fn post(&mut self, ctx: &Context<Self>, url: &str, body: serde_json::Value) {
        self.change(ctx, send(Request::post(url).json(&body)));
    }

    /// The name of user `id`.
    fn name(&self, id: i64) -> &str {
        (self.users.iter().find(|u| u.id == id)).map_or("", |u| u.name.as_str())
    }
}

impl Component for UsersPage {
    type Message = UsersMsg;
    type Properties = crate::PageProps;

    // Users change rarely and mostly here, so the page reads them when it opens, when it changes
    // them and when it comes back on screen, not live. What it read before stays up meanwhile.
    fn create(ctx: &Context<Self>) -> Self {
        ctx.link().send_message(UsersMsg::Load);
        Self::default()
    }

    fn changed(&mut self, ctx: &Context<Self>, _old: &Self::Properties) -> bool {
        if ctx.props().shown {
            ctx.link().send_message(UsersMsg::Load);
        }
        true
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
            UsersMsg::Role(id, role) => {
                self.post(ctx, "/api/set-role", json!({ "id": id, "role": role }));
            }
            UsersMsg::AskPassword(id) => self.password_for = Some(id),
            UsersMsg::Cancel => {
                self.password_for = None;
                self.new_token = None;
                self.new_certificate = None;
            }
            UsersMsg::NewCertificate(id) => {
                self.notice = None;
                let request = Request::post("/api/new-certificate").json(&json!({ "id": id }));
                let made = UsersMsg::CertificateMade;
                load(ctx.link(), request, made, UsersMsg::Notice);
                return false;
            }
            UsersMsg::CertificateMade(made) => {
                self.new_certificate = Some(made);
                ctx.link().send_message(UsersMsg::Load);
            }
            UsersMsg::NewPasskey(id) => {
                self.change(ctx, passkey::ceremony(true, json!({ "id": id })));
                return false;
            }
            UsersMsg::Revoke(id) => self.post(ctx, "/api/revoke-credential", json!({ "id": id })),
            UsersMsg::NewToken(id) => {
                let name = self.name(id).to_string();
                let request = Request::post("/api/new-token").json(&json!({ "id": id }));
                let made = move |token| UsersMsg::TokenMade(name, token);
                load(ctx.link(), request, made, UsersMsg::Notice);
                return false;
            }
            UsersMsg::TokenMade(name, token) => {
                self.new_token = Some((name, token));
                ctx.link().send_message(UsersMsg::Load);
            }
            UsersMsg::SetPassword => {
                if let Some(id) = self.password_for.take() {
                    let body = json!({ "id": id, "password": value(&self.password) });
                    self.post(ctx, "/api/set-password", body);
                }
            }
            UsersMsg::Remove(id) => self.post(ctx, "/api/remove-user", json!({ "id": id })),
            UsersMsg::Add => {
                let role = self.new_role.cast::<web_sys::HtmlSelectElement>();
                let role = role.map(|s| s.value()).unwrap_or_default();
                let body = json!({ "name": value(&self.new_name), "role": role, "password": value(&self.new_password) });
                for input in [&self.new_name, &self.new_password] {
                    if let Some(input) = input.cast::<HtmlInputElement>() {
                        input.set_value("");
                    }
                }
                self.post(ctx, "/api/add-user", body);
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
        // A secret the boss hands over this once.
        let once = |title: String, about: Html, secret: &str| {
            html! {
                <div class="backdrop">
                    <div class="window" role="dialog">
                        <h2>{ title }</h2>
                        <p>{ about }</p>
                        <pre class="token">{ secret }</pre>
                        <div class="buttons"><button class="primary" onclick={link.callback(|_| UsersMsg::Cancel)}>{ "Done" }</button></div>
                    </div>
                </div>
            }
        };
        let token_window = self.new_token.as_ref().map(|(name, NewToken { token })| {
            let about = html! { "Shown this once: copy it now. Scripts and curl send it as" };
            once(
                format!("A token for {name}"),
                about,
                &format!("Authorization: Bearer {token}"),
            )
        });
        let certificate_window = self.new_certificate.as_ref().map(|NewCertificate { label, p12, password }| {
            let about = html! {
                <>
                    <a href={format!("data:application/x-pkcs12;base64,{p12}")} download={format!("{label}.p12")}>
                        { format!("Download {label}.p12") }
                    </a>
                    { ", then import it into the browser (Settings, Certificates, Import) with this password. Both are shown this once." }
                </>
            };
            once(format!("Certificate {label}"), about, password)
        });
        let actions = view::UserActions {
            change: link.callback(|(id, role)| UsersMsg::Role(id, role)),
            password: link.callback(UsersMsg::AskPassword),
            token: link.callback(UsersMsg::NewToken),
            certificate: link.callback(UsersMsg::NewCertificate),
            passkey: link.callback(UsersMsg::NewPasskey),
            revoke: link.callback(UsersMsg::Revoke),
            remove: link.callback(UsersMsg::Remove),
        };
        // Only an admin gets the users, logged out among them: no one else gets the form.
        let body = match self.users.is_empty() {
            false => html! {
                <>
                    { add }
                    <div key={self.loads.to_string()}>{ view::users(&self.users, &actions) }</div>
                    <p class="hint">{ "To lock the boss down: add an admin with a password, then lower logged out." }</p>
                </>
            },
            true if self.notice.is_none() => view::loading(),
            // Under why not, the way on where logging in could help.
            true => html! {
                if crate::me().is_some_and(|me| !me.logged_in) {
                    <div class="add"><button class="primary" onclick={Callback::from(|_| crate::navigate("/login?next=/users"))}>{ "Log In" }</button></div>
                }
            },
        };
        html! {
            <>
                { top(html! {}, html! {}, &self.notice) }
                <main>{ body }</main>
                { for window }
                { for token_window }
                { for certificate_window }
            </>
        }
    }
}
