// The login page: a name and password, or a passkey.

use crate::{passkey, send, submit, value};
use bettertest_shared::Role;
use gloo_net::http::Request;
use wasm_bindgen_futures::spawn_local;
use yew::prelude::*;

#[derive(Default)]
pub struct LoginPage {
    notice: Option<String>,
    name: NodeRef,
    password: NodeRef,
}

pub enum LoginMsg {
    Submit,
    Passkey,
    Refused(String),
}

/// Logs in through `how`, then goes back to where the browser came from, or says why not.
fn log_in(
    link: &yew::html::Scope<LoginPage>,
    how: impl Future<Output = Result<String, String>> + 'static,
) {
    let link = link.clone();
    spawn_local(async move {
        match how.await {
            // Logged in, the login page loaded again sends the browser on (see `redirect`).
            Ok(_) => _ = gloo::utils::window().location().reload(),
            Err(e) => link.send_message(LoginMsg::Refused(e)),
        }
    });
}

impl Component for LoginPage {
    type Message = LoginMsg;
    type Properties = ();

    // Someone logged in is sent on from here (see `redirect`), unless they may read nothing:
    // without a word, the form would read as their login having failed.
    fn create(_: &Context<Self>) -> Self {
        let me = crate::me().filter(|me| me.logged_in);
        Self {
            notice: me.map(|me| me.refused(Role::Read)),
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            LoginMsg::Refused(why) => {
                self.notice = Some(why);
                return true;
            }
            LoginMsg::Submit => {
                let body = serde_json::json!({ "name": value(&self.name), "password": value(&self.password) });
                log_in(ctx.link(), send(Request::post("/api/login").json(&body)));
            }
            LoginMsg::Passkey => log_in(ctx.link(), passkey::log_in()),
        }
        false
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let onsubmit = submit(ctx.link(), || LoginMsg::Submit);
        let form = html! {
            <form class="login" {onsubmit}>
                <input ref={self.name.clone()} type="text" placeholder="name" autocomplete="username" required=true />
                <input ref={self.password.clone()} type="password" placeholder="password" autocomplete="current-password" required=true />
                <button class="primary" type="submit">{ "Log In" }</button>
                <button type="button" onclick={ctx.link().callback(|_| LoginMsg::Passkey)}>{ "Log In With Passkey" }</button>
            </form>
        };
        crate::plain(self.notice.as_deref(), form)
    }
}
