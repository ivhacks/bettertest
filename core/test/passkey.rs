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
