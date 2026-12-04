// The browser's half of passkeys. The boss hands out WebAuthn options as JSON and takes back what the
// authenticator made as JSON; the browser turns one into the other (parse...FromJSON, toJSON), so
// this side only carries JSON.

use gloo_net::http::Request;

/// Asks the boss for options (POSTing `body`), has the browser's authenticator answer them, and
/// POSTs that answer back with the ceremony's id: `create` makes a passkey, otherwise one logs in.
/// Returns the boss's reply, or why it failed.
pub async fn ceremony(create: bool, body: serde_json::Value) -> Result<String, String> {
    let (options_url, url) = match create {
        true => ("/api/new-passkey-options", "/api/new-passkey"),
        false => ("/api/passkey-login-options", "/api/passkey-login"),
    };
    let options: serde_json::Value = crate::fetch(Request::post(options_url).json(&body)).await?;
    let public_key = options["publicKey"].to_string();
    let answer = crate::passkey(public_key, create).await;
    let answer = answer.map_err(|e| e.as_string().unwrap_or_else(|| "passkey failed".into()))?;
    let credential: serde_json::Value =
        serde_json::from_str(&answer.as_string().unwrap_or_default()).map_err(|e| e.to_string())?;
    let finish = serde_json::json!({ "ceremony": options["ceremony"], "credential": credential });
    crate::send(Request::post(url).json(&finish)).await
}
