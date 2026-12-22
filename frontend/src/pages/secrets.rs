// The secrets page: the values tasks get by naming them, for an admin to set and remove. It
// never shows a value: the boss hands them only to the tasks that declare them.

use crate::{change, emptying, load, send, submit, value, view};
use gloo_net::http::Request;
use serde_json::json;
use yew::prelude::*;

#[derive(Default)]
pub struct SecretsPage {
    // None until they arrive.
    names: Option<Vec<String>>,
    // Only the newest load's names show.
    loads: crate::Loads,
    notice: Option<String>,
    // A change sent and not yet answered: another press would send it again, and a second remove
    // be refused, the secret being gone.
    sending: bool,
    new_name: NodeRef,
    new_value: NodeRef,
}

pub enum SecretsMsg {
    Load,
    // The load's number, and what it read.
    Loaded(u32, Vec<String>),
    Notice(String),
    // A name new or not: setting one that is there gives it the new value.
    Set,
    Remove(String),
}

impl SecretsPage {
    /// Sends a change, then reloads the names, or shows why it was refused.
    fn change(
        &mut self,
        ctx: &Context<Self>,
        sent: impl Future<Output = Result<String, String>> + 'static,
    ) {
        self.notice = None;
        self.sending = true;
        change(ctx.link(), sent, SecretsMsg::Notice, SecretsMsg::Load);
    }
}

impl Component for SecretsPage {
    type Message = SecretsMsg;
    type Properties = ();

    // Read as the tab opens and after each change, like the users. Only an admin gets
    // them, logged out too while logged out is admin; anyone else hears why not as the boss says it.
    fn create(ctx: &Context<Self>) -> Self {
        Self {
            notice: crate::admin_only(ctx.link(), SecretsMsg::Load),
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            SecretsMsg::Set | SecretsMsg::Remove(_) if self.sending => return false,
            // A change is answered by the load after it.
            SecretsMsg::Load => {
                self.sending = false;
                let n = self.loads.ask();
                let request = Request::get("/api/secrets").build();
                let loaded = move |names| SecretsMsg::Loaded(n, names);
                load(ctx.link(), request, loaded, SecretsMsg::Notice);
                return false;
            }
            SecretsMsg::Loaded(n, names) => {
                if !self.loads.newest(n) {
                    return false;
                }
                self.names = Some(names);
            }
            SecretsMsg::Notice(text) => {
                self.sending = false;
                self.notice = Some(text);
            }
            SecretsMsg::Set => {
                let body =
                    json!({ "name": value(&self.new_name), "value": value(&self.new_value) });
                let sent = send(Request::post("/api/set-secret").json(&body));
                let typed = vec![self.new_name.clone(), self.new_value.clone()];
                self.change(ctx, emptying(sent, typed));
            }
            SecretsMsg::Remove(name) => {
                let body = json!({ "name": name });
                self.change(ctx, send(Request::post("/api/remove-secret").json(&body)));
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
            None => crate::not_loaded(self.notice.is_some(), "/secrets"),
        };
        crate::plain(self.notice.as_deref(), body)
    }
}
