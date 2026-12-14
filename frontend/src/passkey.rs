// The browser's half of passkeys. The boss hands out WebAuthn options as JSON and takes back what the
// authenticator made as JSON; the browser turns one into the other (parse...FromJSON, toJSON), so
// this side only carries JSON.

use gloo_net::http::Request;

/// Asks the boss for options (POSTing `body`), has the browser's authenticator answer them, and
/// POSTs that answer back with the ceremony's id: `create` makes a passkey, otherwise one logs in.
pub async fn ceremony(create: bool, body: serde_json::Value) -> Result<String, String> {
    let (options_url, url) = match create {
        true => ("/api/new-passkey-options", "/api/new-passkey"),
        false => ("/api/passkey-login-options", "/api/passkey-login"),
    };
    let options = crate::send(Request::post(options_url).json(&body)).await?;
    let answer = crate::passkey(options, create).await;
    let answer = answer.map_err(|e| e.as_string().unwrap_or_else(|| "passkey failed".into()))?;
    let finish = Request::post(url).header("content-type", "application/json");
    crate::send(finish.body(answer.as_string().unwrap_or_default())).await
}
