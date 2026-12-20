// Tests of passkey.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;

#[test]
fn user_ids_round_trip_through_handles() {
    for id in [1, 2, i64::MAX] {
        assert_eq!(user(handle(id)), id);
    }
}

#[test]
fn webauthn_is_for_the_host_the_browser_reached() {
    assert!(webauthn("http://localhost:7357").is_ok());
    assert!(webauthn("https://").is_err());
}

/// Every user id has its own handle, the logged-out user (0) and any negative id an older db might
/// hold included, and nothing is lost going there and back.
#[test]
fn every_user_id_has_its_own_handle() {
    let ids = [i64::MIN, -1, 0, 1, i64::MAX];
    let handles: std::collections::HashSet<Uuid> = ids.iter().map(|&id| handle(id)).collect();
    assert_eq!(handles.len(), ids.len());
    for id in ids {
        assert_eq!(user(handle(id)), id);
    }
}

/// Passkeys are bound to the host name the browser reached, whatever port or path it came by; an
/// origin with no host, or that is no url, makes no WebAuthn.
#[test]
fn webauthn_needs_a_host_name() {
    for origin in [
        "https://ci.example",
        "https://ci.example:7357",
        "http://localhost:7357",
    ] {
        assert!(webauthn(origin).is_ok(), "{origin}");
    }
    assert_eq!(
        webauthn("not a url").err().as_deref(),
        Some("relative URL without a base")
    );
    assert!(webauthn("data:text/plain,hi").is_err());
}

/// What a browser is asked to make a passkey for: this boss by the host name it reached, without
/// its port or scheme, under the name bettertest, for the user whose handle it keeps.
#[test]
fn a_passkey_is_made_for_the_host_and_the_user_handle() {
    let webauthn = webauthn("https://CI.Example:7357/somewhere").unwrap();
    let (options, _) = webauthn
        .start_passkey_registration(handle(42), "iv", "Iv", None)
        .unwrap();
    let options = serde_json::to_value(options.public_key).unwrap();
    assert_eq!(
        options["rp"],
        serde_json::json!({"id": "ci.example", "name": "bettertest"})
    );
    // Fifteen zero bytes, then 42, in base64url.
    assert_eq!(options["user"]["id"], "AAAAAAAAAAAAAAAAAAAAKg");
    assert_eq!(options["user"]["name"], "iv");
    let (login, _) = webauthn.start_discoverable_authentication().unwrap();
    let login = serde_json::to_value(login.public_key).unwrap();
    assert_eq!(login["rpId"], "ci.example");
}

/// Each ceremony has a challenge of its own, so what a browser signed for one does not log in
/// through another.
#[test]
fn every_ceremony_has_its_own_challenge() {
    let webauthn = webauthn("http://localhost:7357").unwrap();
    let challenge = || {
        let (login, _) = webauthn.start_discoverable_authentication().unwrap();
        serde_json::to_value(login.public_key).unwrap()["challenge"].clone()
    };
    let (one, two) = (challenge(), challenge());
    assert!(one.as_str().is_some_and(|c| c.len() >= 43), "{one}");
    assert_ne!(one, two);
}

/// A host is all a passkey is bound to, so the url's path, query and credentials say nothing.
#[test]
fn only_the_host_binds_a_passkey() {
    let rp = |origin: &str| {
        let (options, _) = webauthn(origin)
            .unwrap()
            .start_passkey_registration(handle(1), "a", "a", None)
            .unwrap();
        serde_json::to_value(options.public_key).unwrap()["rp"]["id"].clone()
    };
    assert_eq!(rp("https://ci.example"), "ci.example");
    assert_eq!(rp("https://ci.example:8443/x?y=1"), "ci.example");
    assert_eq!(rp("http://localhost:7357"), "localhost");
}
