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
    assert_eq!(needed("GET", "/api/events"), Some(Role::Read));
    // A run too old for that stream's snapshot, as the runs in it.
    assert_eq!(
        needed("GET", "/api/pipeline/app/run/1/events"),
        Some(Role::Read)
    );
    assert_eq!(needed("POST", "/api/start-run/app"), Some(Role::Write));
    assert_eq!(needed("PUT", "/api/settings"), Some(Role::Admin));
    assert_eq!(needed("GET", "/api/users"), Some(Role::Admin));
    assert_eq!(needed("POST", "/api/set-role"), Some(Role::Admin));
    assert_eq!(needed("POST", "/api/sweep-worker"), Some(Role::Admin));
    assert_eq!(needed("POST", "/api/update-worker"), Some(Role::Admin));
}

/// HEAD is a GET without the body, so it needs what that GET needs: no more, no less.
#[test]
fn a_head_request_needs_what_its_get_needs() {
    for path in [
        "/api/pipelines",
        "/api/users",
        "/api/run/1/artifact/Build/packages/app.deb",
        "/login",
    ] {
        assert_eq!(needed("HEAD", path), needed("GET", path), "{path}");
    }
    // Anything that changes the settings is an admin's.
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
    // Only the name itself: not one that ends or starts with it, nor a value that holds it.
    assert_eq!(
        session_token("xbettertest_session=no; b=bettertest_session=no"),
        None
    );
    assert_eq!(session_token("bettertest_sessionx=no"), None);
    // Cookies are split on the first '=', and the first one of the name wins.
    assert_eq!(
        session_token("bettertest_session=a=b; bettertest_session=c"),
        Some("a=b")
    );
    assert_eq!(session_token(" bettertest_session=abc "), Some("abc"));
    assert_eq!(session_token(""), None);
}

/// Logging in in any of its ways has to work for someone who may do nothing, while everything about
/// users, credentials, settings and secrets is an admin's, whatever the method.
#[test]
fn logins_are_anyone_s_and_secrets_an_admin_s() {
    for path in [
        "/api/logout",
        "/api/passkey-login-options",
        "/api/passkey-login",
        "/api/new-passkey-options",
        "/api/new-passkey",
    ] {
        assert_eq!(needed("POST", path), None, "{path}");
    }
    for path in [
        "/api/secrets",
        "/api/set-secret",
        "/api/remove-secret",
        "/api/new-token",
        "/api/revoke-tokens",
        "/api/new-certificate",
        "/api/revoke-credential",
        "/api/add-user",
        "/api/remove-user",
        "/api/set-password",
    ] {
        assert_eq!(needed("GET", path), Some(Role::Admin), "{path}");
        assert_eq!(needed("POST", path), Some(Role::Admin), "{path}");
    }
    // Exact paths only: a path under an admin route, or a page named like one, is not.
    assert_eq!(needed("GET", "/api/users/0"), Some(Role::Read));
    assert_eq!(needed("GET", "/users"), None);
    assert_eq!(needed("GET", "/api"), None);
    assert_eq!(needed("DELETE", "/api/run/1"), Some(Role::Write));
}

/// A token is 32 random bytes in hex, kept only as its sha256, which says nothing of it.
#[test]
fn a_token_is_kept_only_as_its_hash() {
    let Token { token, hash } = new_token().unwrap();
    assert_eq!(token.len(), 64);
    assert!(
        token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(hash, token_hash(&token));
    assert_ne!(hash, token);
    assert_ne!(new_token().unwrap().token, token);
    assert_eq!(
        token_hash("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn hex_is_lowercase_two_digits_a_byte() {
    assert_eq!(hex(&[0x0b, 0xff, 0xfe]), "0bfffe");
}
