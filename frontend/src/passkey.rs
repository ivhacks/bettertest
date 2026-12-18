// The browser's half of passkeys. The boss hands out WebAuthn options as JSON and takes back what the
// authenticator made as JSON; the browser turns one into the other (parse...FromJSON, toJSON), so
// this side only carries JSON.

use gloo_net::http::Request;

/// Adds a passkey, made by this browser's authenticator, to user `id`, or with None to the user
/// logged in. Ok is the label the boss gave it.
pub async fn add(id: Option<i64>) -> Result<String, String> {
    let reply = ceremony(true, serde_json::json!({ "id": id })).await?;
    let reply: serde_json::Value = serde_json::from_str(&reply).unwrap_or_default();
    Ok(reply["label"].as_str().unwrap_or_default().into())
}

/// Logs in with one of the passkeys the authenticator holds for this boss.
pub async fn log_in() -> Result<String, String> {
    ceremony(false, serde_json::json!({})).await
}

/// Asks the boss for options (POSTing `body`), has the browser's authenticator answer them, and
/// POSTs that answer back with the ceremony's id: `create` makes a passkey, otherwise one logs in,
/// as the document's passkey() takes it.
async fn ceremony(create: bool, body: serde_json::Value) -> Result<String, String> {
    let (options_url, url) = if create {
        ("/api/new-passkey-options", "/api/new-passkey")
    } else {
        ("/api/passkey-login-options", "/api/passkey-login")
    };
    let options = crate::send(Request::post(options_url).json(&body)).await?;
    let answer = crate::passkey(options, create).await;
    let answer = answer.map_err(|e| e.as_string().unwrap_or_else(|| "passkey failed".into()))?;
    let finish = Request::post(url).header("content-type", "application/json");
    crate::send(finish.body(answer.as_string().unwrap_or_default())).await
}
