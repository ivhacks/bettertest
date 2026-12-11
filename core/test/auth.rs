// Tests of auth.rs, a child module of it (see the #[path] at its end), so they
// reach what it keeps private.

use super::*;
use bettertest_shared::{Certificate, Passkey};

fn user(name: &str, role: Role, id: i64, passwords: u32) -> User {
    User {
        id,
        name: name.into(),
        role,
        passwords,
        tokens: 0,
        certs: vec![],
        keys: vec![],
    }
}

#[test]
fn passwords_check_out_only_when_right() {
    let stored = hash_password("correct horse").unwrap();
    assert!(stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(check_password("correct horse", &stored));
    assert!(!check_password("correct hors", &stored));
    assert!(!check_password("correct horse", "plain text"));
    // Each hash has its own salt.
    assert_ne!(stored, hash_password("correct horse").unwrap());
}

#[test]
fn what_each_route_needs() {
    assert_eq!(needed("GET", "/pipeline/app"), None);
    // The homepage's curl|sh, including on a boss locked down to none.
    assert_eq!(needed("GET", "/install.sh"), None);
    assert_eq!(needed("GET", "/dl/bettertest-x86_64"), None);
    assert_eq!(needed("GET", "/bettertest-frontend-1a2b.wasm"), None);
    assert_eq!(needed("POST", "/api/login"), None);
    // A browser that cannot start the ui has not logged in, and still gets to say why.
    assert_eq!(needed("POST", "/api/startup-error"), None);
    assert_eq!(needed("GET", "/api/pipeline/app/events"), Some(Role::Read));
    assert_eq!(needed("GET", "/artifact/debian.qcow2"), Some(Role::Read));
    assert_eq!(needed("POST", "/api/start-run/app"), Some(Role::Write));
    assert_eq!(needed("PUT", "/artifact/debian.qcow2"), Some(Role::Write));
    assert_eq!(needed("GET", "/api/settings"), Some(Role::Read));
    assert_eq!(needed("PUT", "/api/settings"), Some(Role::Admin));
    assert_eq!(needed("GET", "/api/users"), Some(Role::Admin));
    assert_eq!(needed("POST", "/api/set-role"), Some(Role::Admin));
}

/// HEAD is a GET without the body, so it needs what that GET needs: no more, no less.
#[test]
fn a_head_request_needs_what_its_get_needs() {
    for path in [
        "/api/settings",
        "/api/pipelines",
        "/api/users",
        "/artifact/app.deb",
        "/login",
    ] {
        assert_eq!(needed("HEAD", path), needed("GET", path), "{path}");
    }
    assert_eq!(needed("HEAD", "/api/settings"), Some(Role::Read));
    // Anything else that changes the settings is an admin's.
    assert_eq!(needed("POST", "/api/settings"), Some(Role::Admin));
}

#[test]
fn nobody_can_lock_everyone_out() {
    let open = user("logged out", Role::Admin, 0, 0);
    let closed = user("logged out", Role::None, 0, 0);
    let iv = user("iv", Role::Admin, 1, 1);
    let no_password = user("intern", Role::Admin, 2, 0);
    let writer = user("ci", Role::Write, 3, 1);
    // Open to everyone: nothing to lock out.
    assert!(!locks_out(&[open, writer.clone()]));
    // Closed, with an admin who can log in: fine.
    assert!(!locks_out(&[closed.clone(), iv]));
    // Closed, with only an admin who cannot log in, or none at all: refused.
    assert!(locks_out(&[closed.clone(), no_password.clone()]));
    assert!(locks_out(&[closed.clone(), writer]));
    // A certificate or a passkey logs an admin in as well as a password does.
    let mut certificate = no_password.clone();
    certificate.certs.push(Certificate {
        id: 1,
        label: "intern 1".into(),
        expires: "2028-01-01".into(),
    });
    assert!(!locks_out(&[closed.clone(), certificate]));
    let mut passkey = no_password;
    passkey.keys.push(Passkey {
        id: 2,
        label: "intern 1".into(),
    });
    assert!(!locks_out(&[closed, passkey]));
}

#[test]
fn the_session_cookie_among_others() {
    assert_eq!(
        session_token("a=1; bettertest_session=abc; b=2"),
        Some("abc")
    );
    assert_eq!(session_token("a=1"), None);
}

#[test]
fn hex_is_lowercase_two_digits_a_byte() {
    assert_eq!(hex(&[0x0b, 0xff, 0xfe]), "0bfffe");
}
