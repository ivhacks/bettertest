// The settings page: retention, and whether the boss speaks HTTPS.

use crate::{boot, load, submit, value, view};
use bettertest_shared::*;
use gloo_net::http::Request;
use yew::prelude::*;

#[derive(Default)]
pub struct SettingsPage {
    settings: Option<Settings>,
    // What saving did, or what went wrong.
    saved: Option<String>,
    notice: Option<String>,
    // A save sent and not yet answered: another would find nothing left to delete, and say so over
    // what this one deleted.
    saving: bool,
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
    type Properties = ();

    // Settings change rarely and mostly here: as the document says them.
    fn create(_ctx: &Context<Self>) -> Self {
        Self {
            settings: boot(|boot| boot.settings.clone()).flatten(),
            ..Self::default()
        }
    }

    fn update(&mut self, ctx: &Context<Self>, msg: Self::Message) -> bool {
        match msg {
            SettingsMsg::Save if self.saving => return false,
            SettingsMsg::Notice(text) => {
                self.saving = false;
                self.notice = Some(text);
                self.saved = None;
            }
            SettingsMsg::Save => {
                self.saving = true;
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
                self.saving = false;
                self.settings = Some(settings);
                self.notice = None;
                self.saved = Some(match (swept.logs, swept.artifacts) {
                    (0, 0) => "Saved.".to_string(),
                    (logs, artifacts) => format!(
                        "Saved. Deleted the logs of {logs} tasks and the artifacts of {artifacts}."
                    ),
                });
            }
        }
        true
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let onsubmit = submit(ctx.link(), || SettingsMsg::Save);
        let form = (self.settings.as_ref())
            .map(|settings| view::settings(settings, &self.artifacts, &self.logs, onsubmit));
        let https = boot(|boot| boot.https.clone()).flatten();
        let body = html! {
            <>
                { for form }
                if let Some(text) = &self.saved {
                    <p class="saved">{ text }</p>
                }
                { view::https(https.as_ref()) }
            </>
        };
        crate::plain(self.notice.as_deref(), body)
    }
}
