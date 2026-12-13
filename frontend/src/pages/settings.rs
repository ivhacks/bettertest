// The settings page: retention, and whether the boss speaks HTTPS.

use crate::{boot, load, submit, top, value, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use yew::prelude::*;

#[derive(Default)]
pub struct SettingsPage {
    settings: Option<Settings>,
    // What saving did, or what went wrong.
    saved: Option<String>,
    notice: Option<String>,
    artifacts: NodeRef,
    logs: NodeRef,
}

pub enum SettingsMsg {
    Notice(String),
    Save,
    Saved(Settings, Swept),
}

impl Component for SettingsPage {
    type Message = SettingsMsg;
    type Properties = crate::PageProps;

    // Settings change rarely and mostly here: as the document says them.
    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            settings: boot().and_then(|boot| boot.settings),
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            SettingsMsg::Notice(text) => {
                self.notice = Some(text);
                self.saved = None;
            }
            SettingsMsg::Save => {
                let days = |input: &NodeRef| value(input).trim().parse::<u32>().ok();
                let settings = Settings {
                    artifact_days: days(&self.artifacts),
                    log_days: days(&self.logs),
                };
                let request = Request::put("/api/settings").json(&settings);
                let saved = move |swept| SettingsMsg::Saved(settings, swept);
                load(ctx.link(), request, saved, SettingsMsg::Notice);
                return false;
            }
            SettingsMsg::Saved(settings, swept) => {
                self.settings = Some(settings);
                self.notice = None;
                self.saved = Some(format!(
                    "Saved. Deleted the logs of {} tasks and the artifacts of {}.",
                    swept.logs, swept.artifacts
                ));
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let onsubmit = submit(ctx.link(), || SettingsMsg::Save);
        let form = match &self.settings {
            Some(settings) => view::settings(settings, &self.artifacts, &self.logs, onsubmit),
            None if self.notice.is_none() => view::loading(),
            None => html! {},
        };
        html! {
            <>
                { top(html! {}, html! {}, &self.notice) }
                <main>{ form }if let Some(text) = &self.saved { <p class="saved">{ text }</p> }{ view::https(&boot().and_then(|boot| boot.https)) }</main>
            </>
        }
    }
}
