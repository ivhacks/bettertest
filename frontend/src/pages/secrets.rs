// The secrets page: the values tasks get by naming them, for an admin to set and remove. It
// never shows a value: the boss hands them only to the tasks that declare them.

use crate::{change, load, send, submit, taken, top, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use serde_json::json;
use yew::prelude::*;

#[derive(Default)]
pub struct SecretsPage {
    // None until they arrive.
    names: Option<Vec<String>>,
    notice: Option<String>,
    new_name: NodeRef,
    new_value: NodeRef,
}

pub enum SecretsMsg {
    Load,
    Loaded(Vec<String>),
    Notice(String),
    // A name new or not: setting one that is there gives it the new value.
    Set,
    Remove(String),
}

impl SecretsPage {
    /// Sends a change, then reloads the names, or shows why it was refused.
    fn change(&mut self, ctx: &Context<Self>, url: &'static str, body: serde_json::Value) {
        self.notice = None;
        let sent = send(Request::post(url).json(&body));
        change(ctx.link(), sent, SecretsMsg::Notice, || SecretsMsg::Load);
    }
}

impl Component for SecretsPage {
    type Message = SecretsMsg;
    type Properties = ();

    // Read as the tab opens and after each change, like the users. Only an admin gets
    // them, logged out too while logged out is admin; anyone else hears why not as the boss says it.
    fn create(ctx: &Context<Self>) -> Self {
        let me = crate::me().filter(|me| me.role < Role::Admin);
        let refused = me.map(|me| me.refused(Role::Admin));
        if refused.is_none() {
            ctx.link().send_message(SecretsMsg::Load);
        }
        Self {
            notice: refused,
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            SecretsMsg::Load => {
                let request = Request::get("/api/secrets").build();
                load(ctx.link(), request, SecretsMsg::Loaded, SecretsMsg::Notice);
                return false;
            }
            SecretsMsg::Loaded(names) => self.names = Some(names),
            SecretsMsg::Notice(text) => self.notice = Some(text),
            SecretsMsg::Set => {
                let body =
                    json!({ "name": taken(&self.new_name), "value": taken(&self.new_value) });
                self.change(ctx, "/api/set-secret", body);
            }
            SecretsMsg::Remove(name) => {
                self.change(ctx, "/api/remove-secret", json!({ "name": name }));
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        // A value is typed like a password, so it does not show on a shared screen.
        let set = html! {
            <form class="add" onsubmit={submit(link, || SecretsMsg::Set)}>
                <input ref={self.new_name.clone()} type="text" placeholder="NAME" pattern="[A-Za-z_][A-Za-z0-9_]*" autocomplete="off" required=true />
                <input ref={self.new_value.clone()} type="password" placeholder="value" autocomplete="off" />
                <button class="primary" type="submit">{ "Set Secret" }</button>
            </form>
        };
        let body = match &self.names {
            Some(names) => html! {
                <>
                    { set }
                    { view::secrets(names, &link.callback(SecretsMsg::Remove)) }
                    <p class="hint"><code>{ "@task(secrets=[\"NAME\"])" }</code>{ " gives a task the secrets it names, in the file " }<code>{ "$BETTERTEST_SECRETS" }</code>{ "." }</p>
                </>
            },
            None if self.notice.is_none() => view::loading(),
            None => html! {
                if crate::me().is_some_and(|me| !me.logged_in) {
                    <a href="/login?next=/secrets">{ "Log In" }</a>
                }
            },
        };
        html! {
            <>
                { top(html! {}, html! {}, self.notice.as_deref()) }
                <main>{ body }</main>
            </>
        }
    }
}
