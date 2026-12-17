// The secrets page: the values tasks get by naming them, for a logged-in admin to add, change and
// remove. It never shows a value: the boss hands them only to the tasks that declare them.

use crate::{load, send, submit, top, value, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use serde_json::json;
use wasm_bindgen_futures::spawn_local;
use web_sys::HtmlInputElement;
use yew::prelude::*;

#[derive(Default)]
pub struct SecretsPage {
    // None until they arrive.
    names: Option<Vec<String>>,
    notice: Option<String>,
    // The secret the set-value window is open for.
    setting: Option<String>,
    new_name: NodeRef,
    new_value: NodeRef,
    value: NodeRef,
}

pub enum SecretsMsg {
    Load,
    Loaded(Vec<String>),
    Notice(String),
    // A change: its url, and the json it sends.
    Post(&'static str, serde_json::Value),
    AskValue(String),
    Cancel,
    SetValue,
    Add,
}

impl SecretsPage {
    /// Sends a change, then reloads the names, or shows why it was refused.
    fn change(&mut self, ctx: &Context<Self>, url: &'static str, body: serde_json::Value) {
        self.notice = None;
        let link = ctx.link().clone();
        spawn_local(async move {
            if let Err(e) = send(Request::post(url).json(&body)).await {
                link.send_message(SecretsMsg::Notice(e));
            }
            link.send_message(SecretsMsg::Load);
        });
    }
}

impl Component for SecretsPage {
    type Message = SecretsMsg;
    type Properties = ();

    // Read as the tab opens and after each change, like the users. Only a logged-in admin gets
    // them; anyone else hears why not as the boss would say it.
    fn create(ctx: &Context<Self>) -> Self {
        let me = crate::me().filter(|me| !me.logged_in || me.role < Role::Admin);
        let refused = me.map(|me| match me.logged_in {
            false => "log in to do this: it needs admin access".to_string(),
            true => me.refused(Role::Admin),
        });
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
            SecretsMsg::Post(url, body) => self.change(ctx, url, body),
            SecretsMsg::AskValue(name) => self.setting = Some(name),
            SecretsMsg::Cancel => self.setting = None,
            SecretsMsg::SetValue => {
                if let Some(name) = self.setting.take() {
                    let body = json!({ "name": name, "value": value(&self.value) });
                    self.change(ctx, "/api/set-secret", body);
                }
            }
            SecretsMsg::Add => {
                let body =
                    json!({ "name": value(&self.new_name), "value": value(&self.new_value) });
                for input in [&self.new_name, &self.new_value] {
                    if let Some(input) = input.cast::<HtmlInputElement>() {
                        input.set_value("");
                    }
                }
                self.change(ctx, "/api/set-secret", body);
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let link = ctx.link();
        // A value is typed like a password, so it does not show on a shared screen.
        let add = html! {
            <form class="add" onsubmit={submit(link, || SecretsMsg::Add)}>
                <input ref={self.new_name.clone()} type="text" placeholder="NAME" pattern="[A-Za-z_][A-Za-z0-9_]*" autocomplete="off" required=true />
                <input ref={self.new_value.clone()} type="password" placeholder="value" autocomplete="off" />
                <button class="primary" type="submit">{ "Add Secret" }</button>
            </form>
        };
        let window = self.setting.as_ref().map(|name| {
            let form = html! {
                <form onsubmit={submit(link, || SecretsMsg::SetValue)}>
                    <p><input ref={self.value.clone()} type="password" placeholder="new value" autocomplete="off" /></p>
                    <div class="buttons">
                        <button type="button" onclick={link.callback(|_| SecretsMsg::Cancel)}>{ "Cancel" }</button>
                        <button class="primary" type="submit">{ "Set Value" }</button>
                    </div>
                </form>
            };
            view::window(&format!("Value of {name}"), form)
        });
        let set = link.callback(SecretsMsg::AskValue);
        let remove =
            link.callback(|name| SecretsMsg::Post("/api/remove-secret", json!({ "name": name })));
        let body = match &self.names {
            Some(names) => html! {
                <>
                    { add }
                    { view::secrets(names, &set, &remove) }
                    <p class="hint">{ "A task gets the secrets it names, @task(secrets=[\"NAME\"]), in the file BETTERTEST_SECRETS names." }</p>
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
                { for window }
            </>
        }
    }
}
