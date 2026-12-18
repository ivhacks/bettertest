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
