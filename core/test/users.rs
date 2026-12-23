// Tests of boss/users.rs: who a request is, logins, tokens, lockout and passkey ceremonies, through
// the boss's own router and guard over HTTP, as a browser or curl meets them. A child of the boss's
// tests (see the #[path] in test/boss.rs), so it reaches what the boss keeps private.

use super::*;
use serde_json::{Value, json};

/// A boss with an empty db, served through its router and guard as `entry` serves it.
pub(super) async fn served() -> (Shared, String) {
    let boss = boss(BTreeMap::new());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let service = router(boss.clone()).into_make_service_with_connect_info::<tls::Peer>();
    spawn(async move { axum::serve(tls::PlainListener(listener), service).await });
    (boss, url)
}

/// Someone calling the boss: a browser with its session cookie, curl with a token, or neither.
#[derive(Clone)]
pub(super) struct Caller {
    url: String,
    http: reqwest::Client,
    // A whole Cookie or Authorization header.
    credential: Option<(header::HeaderName, String)>,
}

/// What the boss answered: its status, its Set-Cookie header if any, and its body.
#[derive(Debug)]
pub(super) struct Answer {
    pub(super) status: StatusCode,
    cookie: Option<String>,
    pub(super) body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

impl Caller {
    pub(super) fn anyone(url: &str) -> Caller {
        let http = reqwest::Client::new();
        Caller {
            url: url.into(),
            http,
            credential: None,
        }
    }

    fn with_cookie(&self, cookie: &str) -> Caller {
        let credential = Some((header::COOKIE, cookie.to_string()));
        Caller {
            credential,
            ..self.clone()
        }
    }

    pub(super) fn with_token(&self, token: &str) -> Caller {
        let credential = Some((header::AUTHORIZATION, format!("Bearer {token}")));
        Caller {
            credential,
            ..self.clone()
        }
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Answer {
        let mut request = self.http.request(method, format!("{}{path}", self.url));
        // Passkeys are bound to a host name, and WebAuthn takes no IP address for one.
        request = request.header(header::HOST, "localhost:7357");
        if let Some((name, value)) = &self.credential {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        let status = response.status();
        let cookie = response.headers().get(header::SET_COOKIE);
        let cookie = cookie.map(|c| c.to_str().unwrap().to_string());
        let body = response.text().await.unwrap();
        Answer {
            status,
            cookie,
            body,
        }
    }

    pub(super) async fn get(&self, path: &str) -> Answer {
        self.call(reqwest::Method::GET, path, None).await
    }

    /// Who the boss takes this caller for: `me` in the Boot of a page, which sends the session again.
    async fn me(&self) -> Answer {
        let mut page = self.get("/login").await;
        let boot = page
            .body
            .split(r#"type="application/json">"#)
            .nth(1)
            .unwrap();
        let boot: Value = serde_json::from_str(boot.split("</script>").next().unwrap()).unwrap();
        page.body = boot["me"].to_string();
        page
    }

    pub(super) async fn post(&self, path: &str, body: Value) -> Answer {
        self.call(reqwest::Method::POST, path, Some(body)).await
    }

    /// Logs in as `name`, and is that user from then on.
    pub(super) async fn log_in(&self, name: &str, password: &str) -> Caller {
        let answer = self
            .post("/api/login", json!({"name": name, "password": password}))
            .await;
        assert_eq!(answer.status, StatusCode::NO_CONTENT, "{}", answer.body);
        let cookie = answer.cookie.unwrap();
        let pair = cookie.split(';').next().unwrap();
        self.with_cookie(pair)
    }
}

/// The id of user `name`.
fn user_id(boss: &Boss, name: &str) -> i64 {
    let users = boss.db().users().unwrap();
    users.iter().find(|u| u.name == name).unwrap().id
}

pub(super) async fn add_user(caller: &Caller, name: &str, role: &str) -> Answer {
    let user = json!({"name": name, "role": role, "password": "correct horse"});
    caller.post("/api/add-user", user).await
}

#[tokio::test]
async fn logging_in_starts_a_session_and_logging_out_ends_it() {
    let (_, url) = served().await;
    let anyone = Caller::anyone(&url);
    assert_eq!(
        add_user(&anyone, "iv", "admin").await.status,
        StatusCode::CREATED
    );

    // An unknown name gets the same answer as a wrong password: it says nothing of who exists.
    for (name, password) in [("iv", "correct hors"), ("nobody", "correct horse")] {
        let refused = anyone
            .post("/api/login", json!({"name": name, "password": password}))
            .await;
        assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
        assert_eq!(refused.body, "that name and password do not match");
        assert_eq!(refused.cookie, None);
    }

    let login = json!({"name": "iv", "password": "correct horse"});
    let answer = anyone.post("/api/login", login).await;
    assert_eq!(answer.status, StatusCode::NO_CONTENT);
    let cookie = answer.cookie.unwrap();
    let (pair, attributes) = cookie.split_once("; ").unwrap();
    let token = pair.strip_prefix("bettertest_session=").unwrap();
    assert_eq!(token.len(), 64);
    assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(
        attributes,
        "Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"
    );
    let iv = anyone.with_cookie(pair);
    let me = json!({"name": "iv", "role": "admin", "logged_in": true});
    assert_eq!(iv.me().await.json(), me);
    let logged_out = json!({"name": "logged out", "role": "admin", "logged_in": false});
    assert_eq!(anyone.me().await.json(), logged_out);
    // A cookie the boss never handed out is nobody's.
    let forged = anyone.with_cookie(&format!("bettertest_session={}", "0".repeat(64)));
    assert_eq!(forged.me().await.json(), logged_out);

    let out = iv.post("/api/logout", json!({})).await;
    assert_eq!(out.status, StatusCode::NO_CONTENT);
    assert_eq!(
        out.cookie.as_deref(),
        Some("bettertest_session=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0")
    );
    // The session is over on the boss too, not only gone from this browser.
    assert_eq!(iv.me().await.json(), logged_out);
}

/// A session lasts 30 days since it was last used: one in use is pushed out, at most once a day, and
/// one past its time logs nobody in.
#[tokio::test]
async fn a_session_in_use_lasts_and_an_old_one_does_not() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let iv = user_id(&boss, "iv");
    let day = 24 * 60 * 60 * 1000;
    let session = |expires: u64| {
        let auth::Token { token, hash } = auth::new_token().unwrap();
        boss.db().add_session(&hash, iv, expires).unwrap();
        let caller = anyone.with_cookie(&format!("a=1; bettertest_session={token}"));
        (caller, hash)
    };
    let expires = |hash: &str| boss.db().session(hash, 0).unwrap().map(|s| s.3);
    let start = now();

    let (used, hash) = session(start + 2 * day);
    assert_eq!(used.me().await.json()["name"], "iv");
    let pushed = expires(&hash).unwrap();
    assert!(pushed >= start + auth::SESSION_MS, "{pushed}");

    // Used again within the day: not written again.
    let (fresh, hash) = session(start + auth::SESSION_MS - 60 * 60 * 1000);
    assert_eq!(fresh.me().await.json()["name"], "iv");
    assert_eq!(
        expires(&hash),
        Some(start + auth::SESSION_MS - 60 * 60 * 1000)
    );

    let (old, _) = session(start - 1);
    assert_eq!(old.me().await.json()["logged_in"], false);
}

/// A session the boss cannot push out, its disk full, still logs its user in until it expires:
/// every page, settings included, answered 500 to it.
#[tokio::test]
async fn a_session_due_to_be_pushed_out_still_works_on_a_full_disk() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let auth::Token { token, hash } = auth::new_token().unwrap();
    let iv = user_id(&boss, "iv");
    (boss
        .db()
        .add_session(&hash, iv, now() + 2 * 24 * 60 * 60 * 1000))
    .unwrap();
    let caller = anyone.with_cookie(&format!("bettertest_session={token}"));
    db::tests::refuse_writes(&boss.db(), true);
    assert_eq!(caller.get("/settings").await.status, StatusCode::OK);
    assert_eq!(caller.me().await.json()["name"], "iv");
}

#[tokio::test]
async fn locking_down_takes_an_admin_who_can_log_in_and_then_roles_count() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    let lower_logged_out = json!({"id": 0, "role": "none"});
    let refused = anyone.post("/api/set-role", lower_logged_out.clone()).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(
        refused.body,
        "that would leave nobody able to administer bettertest: add an admin who can log in \
         first, or keep logged out at admin"
    );

    add_user(&anyone, "iv", "admin").await;
    add_user(&anyone, "ci", "write").await;
    let done = anyone.post("/api/set-role", lower_logged_out).await;
    assert_eq!(done.status, StatusCode::NO_CONTENT);

    // Logged out may now do nothing but log in.
    let pipelines = anyone.get("/api/pipelines").await;
    assert_eq!(pipelines.status, StatusCode::UNAUTHORIZED);
    assert_eq!(pipelines.body, "log in to do this: it needs read access");
    let me = json!({"name": "logged out", "role": "none", "logged_in": false});
    assert_eq!(anyone.me().await.json(), me);

    let ci = anyone.log_in("ci", "correct horse").await;
    assert_eq!(ci.get("/api/pipelines").await.status, StatusCode::OK);
    let users = ci.get("/api/users").await;
    assert_eq!(users.status, StatusCode::FORBIDDEN);
    assert_eq!(users.body, "ci has write access, and this needs admin");

    let iv = anyone.log_in("iv", "correct horse").await;
    let users = iv.get("/api/users").await.json();
    let names: Vec<&str> = (users.as_array().unwrap().iter())
        .map(|u| u["name"].as_str().unwrap())
        .collect();
    // Logged out first, then by name.
    assert_eq!(names, ["logged out", "ci", "iv"]);
    // The only admin who can log in stays: neither removed nor lowered.
    let iv_id = user_id(&boss, "iv");
    let removed = iv.post("/api/remove-user", json!({"id": iv_id})).await;
    assert_eq!(removed.status, StatusCode::CONFLICT);
    let lowered = iv
        .post("/api/set-role", json!({"id": iv_id, "role": "write"}))
        .await;
    assert_eq!(lowered.status, StatusCode::CONFLICT);

    let ci_id = user_id(&boss, "ci");
    let read = iv
        .post("/api/set-role", json!({"id": ci_id, "role": "read"}))
        .await;
    assert_eq!(read.status, StatusCode::NO_CONTENT);
    let start = ci.post("/api/start-run/app", json!({})).await;
    assert_eq!(start.status, StatusCode::FORBIDDEN);
    assert_eq!(start.body, "ci has read access, and this needs write");

    // A new password is the one that logs in from then on.
    let set = json!({"id": ci_id, "password": "battery staple"});
    let changed = iv.post("/api/set-password", set).await;
    assert_eq!(changed.status, StatusCode::NO_CONTENT);
    let old = json!({"name": "ci", "password": "correct horse"});
    assert_eq!(
        anyone.post("/api/login", old).await.status,
        StatusCode::UNAUTHORIZED
    );
    anyone.log_in("ci", "battery staple").await;

    // A removed user's session logs nobody in.
    let gone = iv.post("/api/remove-user", json!({"id": ci_id})).await;
    assert_eq!(gone.status, StatusCode::NO_CONTENT);
    assert_eq!(
        ci.get("/api/pipelines").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn tokens_act_as_their_user_until_revoked_and_a_task_only_reads() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    add_user(&anyone, "forge", "write").await;
    anyone
        .post("/api/set-role", json!({"id": 0, "role": "none"}))
        .await;
    let iv = anyone.log_in("iv", "correct horse").await;
    let forge_id = user_id(&boss, "forge");

    let made = iv
        .post("/api/new-token", json!({"id": forge_id}))
        .await
        .json();
    let token = made["token"].as_str().unwrap();
    let forge = anyone.with_token(token);
    let me = json!({"name": "forge", "role": "write", "logged_in": true});
    assert_eq!(forge.me().await.json(), me);
    assert_eq!(forge.get("/api/pipelines").await.status, StatusCode::OK);
    let users = boss.db().users().unwrap();
    let counted = users.iter().find(|u| u.id == forge_id).unwrap().tokens;
    assert_eq!(counted, 1);

    // Auth schemes are case-insensitive (RFC 7235): a client that writes `bearer` is the same.
    for scheme in ["bearer", "BEARER"] {
        let credential = Some((header::AUTHORIZATION, format!("{scheme} {token}")));
        let lower = Caller {
            credential,
            ..anyone.clone()
        };
        assert_eq!(lower.me().await.json(), me, "{scheme}");
    }

    // A token that is not one is refused outright, not taken for logged out.
    let wrong = anyone.with_token("not-a-token").get("/api/pipelines").await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.body, "that token is not, or no longer, valid");

    let revoked = iv.post("/api/revoke-tokens", json!({"id": forge_id})).await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let after = forge.get("/api/pipelines").await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    assert_eq!(after.body, "that token is not, or no longer, valid");

    let none = iv.post("/api/new-token", json!({"id": 0})).await;
    assert_eq!(none.status, StatusCode::BAD_REQUEST);
    assert_eq!(none.body, "logged out needs no token");

    // A running task's token reads what its run needs from a boss locked down to none, and
    // nothing more.
    let auth::Token {
        token: task_token,
        hash,
    } = auth::new_token().unwrap();
    lock(&boss.task_tokens).insert(hash);
    let task = anyone.with_token(&task_token);
    assert_eq!(task.get("/api/pipelines").await.status, StatusCode::OK);
    let start = task.post("/api/start-run/app", json!({})).await;
    assert_eq!(start.status, StatusCode::FORBIDDEN);
    assert_eq!(
        start.body,
        "a running task has read access, and this needs write"
    );
}

#[tokio::test]
async fn user_changes_that_make_no_sense_are_refused() {
    let (_, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let refusals = [
        (
            "/api/add-user",
            json!({"name": " ", "role": "read", "password": "correct horse"}),
            StatusCode::BAD_REQUEST,
            "\"\" cannot be a user's name",
        ),
        (
            "/api/add-user",
            json!({"name": "logged out", "role": "read", "password": "correct horse"}),
            StatusCode::BAD_REQUEST,
            "\"logged out\" cannot be a user's name",
        ),
        (
            "/api/add-user",
            json!({"name": "ci", "role": "read", "password": "short"}),
            StatusCode::BAD_REQUEST,
            "a password has at least 8 characters",
        ),
        (
            "/api/add-user",
            json!({"name": "iv", "role": "read", "password": "correct horse"}),
            StatusCode::CONFLICT,
            "there is a user named iv already",
        ),
        (
            "/api/set-password",
            json!({"id": 0, "password": "correct horse"}),
            StatusCode::BAD_REQUEST,
            "logged out has no password",
        ),
        (
            "/api/remove-user",
            json!({"id": 0}),
            StatusCode::BAD_REQUEST,
            "logged out is always there; lower its role instead",
        ),
        (
            "/api/new-certificate",
            json!({"id": 1}),
            StatusCode::CONFLICT,
            "certificate login needs HTTPS: start the boss with --cert and --key",
        ),
    ];
    for (path, body, status, said) in refusals {
        let answer = anyone.post(path, body).await;
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (status, said),
            "{path}"
        );
    }
    // Over plain HTTP, every page tells the settings page so.
    let page = anyone.get("/settings").await;
    assert!(page.body.contains(r#","https":null,"#), "{}", page.body);
}

/// What navigator.credentials.get() hands back, in its JSON form, from an authenticator that
/// signed nothing this boss can check.
fn signed_nothing() -> Value {
    json!({
        "id": "AAAA",
        "rawId": "AAAA",
        "response": {
            "authenticatorData": "AAAA",
            "clientDataJSON": "AAAA",
            "signature": "AAAA",
            "userHandle": null,
        },
        "extensions": {},
        "type": "public-key",
    })
}

#[tokio::test]
async fn passkeys_are_added_by_their_user_or_an_admin_and_a_ceremony_works_once() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    add_user(&anyone, "ci", "write").await;
    let iv_id = user_id(&boss, "iv");

    // Logged out may administer this boss, so it may add one for anyone, but none for "itself".
    let mine = anyone
        .post("/api/new-passkey-options", json!({"id": null}))
        .await;
    assert_eq!(mine.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        mine.body,
        "log in first: a passkey is added for the user logged in"
    );
    anyone
        .post("/api/set-role", json!({"id": 0, "role": "read"}))
        .await;
    let ci = anyone.log_in("ci", "correct horse").await;
    let theirs = ci
        .post("/api/new-passkey-options", json!({"id": iv_id}))
        .await;
    assert_eq!(theirs.status, StatusCode::FORBIDDEN);
    assert_eq!(theirs.body, "ci may add passkeys only for themselves");

    let options = ci
        .post("/api/new-passkey-options", json!({"id": null}))
        .await;
    assert_eq!(options.status, StatusCode::OK, "{}", options.body);
    let options = options.json();
    let public_key = &options["publicKey"];
    assert_eq!(public_key["rp"]["id"], "localhost");
    assert_eq!(public_key["user"]["name"], "ci");
    // Discoverable, so that logging in needs no name.
    assert_eq!(
        public_key["authenticatorSelection"]["residentKey"],
        "required"
    );
    assert_eq!(
        public_key["authenticatorSelection"]["requireResidentKey"],
        true
    );
    let ceremony = options["ceremony"].as_str().unwrap();

    // A ceremony for adding a passkey does not log anyone in, and is over once tried.
    let finish = json!({"ceremony": ceremony, "credential": signed_nothing()});
    let login = anyone.post("/api/passkey-login", finish.clone()).await;
    assert_eq!(login.status, StatusCode::UNAUTHORIZED);
    assert_eq!(login.body, "that ceremony was for adding a passkey");
    let again = anyone.post("/api/passkey-login", finish).await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        again.body,
        "that passkey ceremony is unknown, finished or expired: try again"
    );

    // A login ceremony checks the signature, and finds none here.
    let options = anyone
        .post("/api/passkey-login-options", json!({}))
        .await
        .json();
    assert_eq!(options["publicKey"]["rpId"], "localhost");
    let ceremony = options["ceremony"].as_str().unwrap();
    let finish = json!({"ceremony": ceremony, "credential": signed_nothing()});
    let login = anyone.post("/api/passkey-login", finish).await;
    assert_eq!(login.status, StatusCode::UNAUTHORIZED);
    assert!(
        login
            .body
            .starts_with("the passkey says nothing of whose it is: "),
        "{}",
        login.body
    );
    assert_eq!(login.cookie, None);
}

#[test]
fn passkey_ceremonies_are_bounded_and_expire() {
    let boss = boss(BTreeMap::new());
    let webauthn = passkey::webauthn("http://localhost:7357").unwrap();
    let login = || {
        let (_, state) = webauthn.start_discoverable_authentication().unwrap();
        Ceremony::Login(state)
    };
    let first = boss.begin_ceremony(login()).unwrap();
    for _ in 1..MOST_CEREMONIES {
        boss.begin_ceremony(login()).unwrap();
    }
    let full = boss.begin_ceremony(login()).map(|_| ()).unwrap_err();
    assert_eq!(
        full,
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "too many passkey ceremonies under way: try again in a few minutes".into()
        )
    );
    // One that ran out of time makes room, and cannot be finished.
    lock(&boss.ceremonies).get_mut(&first).unwrap().expires = 0;
    let made = boss.begin_ceremony(login()).unwrap();
    assert!(boss.end_ceremony(&first).is_err());
    assert!(matches!(boss.end_ceremony(&made), Ok(Ceremony::Login(_))));
    assert!(boss.end_ceremony(&made).is_err());
}

/// URL-safe base64 without padding, as WebAuthn's JSON forms carry bytes.
fn b64(bytes: &[u8]) -> String {
    let plain = openssl::base64::encode_block(bytes);
    plain
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

/// A passkey in a software authenticator, as a security key or a phone keeps one: a P-256 key, its
/// credential id and its signature counter. It answers the boss's ceremonies the way a browser
/// hands them over (PublicKeyCredential.toJSON()), so the boss's whole passkey path runs.
struct SoftKey {
    key: openssl::pkey::PKey<openssl::pkey::Private>,
    id: Vec<u8>,
    counter: u32,
    // The user handle the boss gave it, as base64url.
    handle: String,
}

/// The origin the Caller reaches the boss at (its Host header), and the relying party it is for.
const ORIGIN: &str = "http://localhost:7357";

impl SoftKey {
    fn new() -> SoftKey {
        let group = openssl::ec::EcGroup::from_curve_name(openssl::nid::Nid::X9_62_PRIME256V1);
        let key = openssl::ec::EcKey::generate(&group.unwrap()).unwrap();
        let mut id = [0u8; 16];
        openssl::rand::rand_bytes(&mut id).unwrap();
        SoftKey {
            key: openssl::pkey::PKey::from_ec_key(key).unwrap(),
            id: id.to_vec(),
            counter: 0,
            handle: String::new(),
        }
    }

    fn client_data(kind: &str, challenge: &Value) -> String {
        let data =
            json!({"type": kind, "challenge": challenge, "origin": ORIGIN, "crossOrigin": false});
        data.to_string()
    }

    /// The authenticator's data: the relying party's hash, its flags (user present and verified,
    /// and `more` on top), and the counter, now one higher.
    fn authenticator_data(&mut self, more: u8) -> Vec<u8> {
        self.counter += 1;
        let mut data = openssl::sha::sha256(b"localhost").to_vec();
        data.push(0x01 | 0x04 | more);
        data.extend(self.counter.to_be_bytes());
        data
    }

    /// What navigator.credentials.create() makes of the boss's creation options: a new passkey
    /// with no attestation, as the boss asks.
    fn create(&mut self, options: &Value) -> Value {
        let public_key = &options["publicKey"];
        self.handle = public_key["user"]["id"].as_str().unwrap().to_string();
        let client_data = Self::client_data("webauthn.create", &public_key["challenge"]);
        let ec = self.key.ec_key().unwrap();
        let (mut x, mut y) = (
            openssl::bn::BigNum::new().unwrap(),
            openssl::bn::BigNum::new().unwrap(),
        );
        let mut context = openssl::bn::BigNumContext::new().unwrap();
        ec.public_key()
            .affine_coordinates(ec.group(), &mut x, &mut y, &mut context)
            .unwrap();
        // The public key as COSE has it, in CBOR: {kty: EC2, alg: ES256, crv: P-256, x, y}.
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        cose.extend(x.to_vec_padded(32).unwrap());
        cose.extend([0x22, 0x58, 0x20]);
        cose.extend(y.to_vec_padded(32).unwrap());
        // Attested credential data follows: an all-zero AAGUID, the id's length and the id.
        let mut data = self.authenticator_data(0x40);
        data.extend([0; 16]);
        data.extend(u16::try_from(self.id.len()).unwrap().to_be_bytes());
        data.extend(&self.id);
        data.extend(cose);
        // {"fmt": "none", "attStmt": {}, "authData": data}, in CBOR.
        let mut attestation = vec![0xa3, 0x63];
        attestation.extend(b"fmt");
        attestation.push(0x64);
        attestation.extend(b"none");
        attestation.push(0x67);
        attestation.extend(b"attStmt");
        attestation.extend([0xa0, 0x68]);
        attestation.extend(b"authData");
        attestation.push(0x59);
        attestation.extend(u16::try_from(data.len()).unwrap().to_be_bytes());
        attestation.extend(data);
        json!({
            "id": b64(&self.id),
            "rawId": b64(&self.id),
            "response": {
                "attestationObject": b64(&attestation),
                "clientDataJSON": b64(client_data.as_bytes()),
            },
            "extensions": {},
            "type": "public-key",
        })
    }

    /// What navigator.credentials.get() signs for the boss's request options.
    fn get(&mut self, options: &Value) -> Value {
        let client_data = Self::client_data("webauthn.get", &options["publicKey"]["challenge"]);
        let data = self.authenticator_data(0);
        let mut signed = data.clone();
        signed.extend(openssl::sha::sha256(client_data.as_bytes()));
        let digest = openssl::hash::MessageDigest::sha256();
        let mut signer = openssl::sign::Signer::new(digest, &self.key).unwrap();
        let signature = signer.sign_oneshot_to_vec(&signed).unwrap();
        json!({
            "id": b64(&self.id),
            "rawId": b64(&self.id),
            "response": {
                "authenticatorData": b64(&data),
                "clientDataJSON": b64(client_data.as_bytes()),
                "signature": b64(&signature),
                "userHandle": self.handle,
            },
            "extensions": {},
            "type": "public-key",
        })
    }
}

/// Adds `key` as a passkey of whoever `caller` is. What the boss answered.
async fn add_passkey(caller: &Caller, key: &mut SoftKey) -> Answer {
    let options = caller
        .post("/api/new-passkey-options", json!({"id": null}))
        .await;
    assert_eq!(options.status, StatusCode::OK, "{}", options.body);
    let options = options.json();
    let credential = key.create(&options);
    let finish = json!({"ceremony": options["ceremony"], "credential": credential});
    caller.post("/api/new-passkey", finish).await
}

/// Logs in with `key`, asking no name. What the boss answered.
async fn passkey_login(anyone: &Caller, key: &mut SoftKey) -> Answer {
    let options = anyone.post("/api/passkey-login-options", json!({})).await;
    let options = options.json();
    let credential = key.get(&options);
    let finish = json!({"ceremony": options["ceremony"], "credential": credential});
    anyone.post("/api/passkey-login", finish).await
}

/// A passkey from start to end, with an authenticator that really signs: added by its user, logging
/// in with no name, refused once its counter goes back (a copied key) and once revoked, and at most
/// MOST_PASSKEYS a user.
#[tokio::test]
async fn a_passkey_logs_its_user_in_until_copied_or_revoked() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let iv = anyone.log_in("iv", "correct horse").await;
    let mut key = SoftKey::new();
    let added = add_passkey(&iv, &mut key).await;
    assert_eq!(added.status, StatusCode::OK, "{}", added.body);
    assert_eq!(added.json(), json!({"label": "iv 1"}));

    // The same authenticator again: the options name the passkey it has, and webauthn-rs refuses
    // it if it is offered anyway.
    let options = iv
        .post("/api/new-passkey-options", json!({"id": null}))
        .await
        .json();
    let excluded = &options["publicKey"]["excludeCredentials"];
    assert_eq!(excluded[0]["id"], b64(&key.id), "{options}");
    let finish = json!({"ceremony": options["ceremony"], "credential": key.create(&options)});
    let again = iv.post("/api/new-passkey", finish).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "{}", again.body);
    assert!(
        again.body.starts_with("the passkey does not check out: "),
        "{}",
        again.body
    );
    // Nor may another user have it: logging in with it would be either of them.
    add_user(&iv, "ci", "write").await;
    let ci_id = user_id(&boss, "ci");
    let iv_handle = key.handle.clone();
    let options = iv
        .post("/api/new-passkey-options", json!({"id": ci_id}))
        .await
        .json();
    let finish = json!({"ceremony": options["ceremony"], "credential": key.create(&options)});
    let theirs = iv.post("/api/new-passkey", finish).await;
    assert_eq!(
        (theirs.status, theirs.body.as_str()),
        (StatusCode::CONFLICT, "that passkey is added already")
    );
    key.handle = iv_handle;

    // Logging in needs no name: the passkey says whose it is.
    let login = passkey_login(&anyone, &mut key).await;
    assert_eq!(login.status, StatusCode::NO_CONTENT, "{}", login.body);
    let cookie = login.cookie.unwrap();
    let session = anyone.with_cookie(cookie.split(';').next().unwrap());
    let me = session.me().await.json();
    assert_eq!(me["name"], "iv");
    assert_eq!(me["logged_in"], true);

    // A copy of the key, its counter behind the one the boss saw last, logs nobody in.
    let mut copy = SoftKey {
        key: key.key.clone(),
        id: key.id.clone(),
        counter: 0,
        handle: key.handle.clone(),
    };
    let copied = passkey_login(&anyone, &mut copy).await;
    assert_eq!(copied.status, StatusCode::UNAUTHORIZED, "{}", copied.body);
    assert!(
        copied.body.starts_with("the passkey does not check out: "),
        "{}",
        copied.body
    );
    assert_eq!(copied.cookie, None);
    // The real key still does.
    let login = passkey_login(&anyone, &mut key).await;
    assert_eq!(login.status, StatusCode::NO_CONTENT, "{}", login.body);

    // At most MOST_PASSKEYS a user.
    for n in 2..=MOST_PASSKEYS {
        let added = add_passkey(&iv, &mut SoftKey::new()).await;
        assert_eq!(added.json(), json!({"label": format!("iv {n}")}));
    }
    let full = iv
        .post("/api/new-passkey-options", json!({"id": null}))
        .await;
    assert_eq!(
        (full.status, full.body.as_str()),
        (
            StatusCode::CONFLICT,
            "iv has 5 passkeys already: revoke one first"
        )
    );

    // Revoked, it logs nobody in, and makes room for another.
    let iv_id = user_id(&boss, "iv");
    let users = boss.db().users().unwrap();
    let first = users.iter().find(|u| u.id == iv_id).unwrap().keys[0].id;
    let revoked = iv
        .post("/api/revoke-credential", json!({"id": first}))
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT, "{}", revoked.body);
    let login = passkey_login(&anyone, &mut key).await;
    assert_eq!(
        (login.status, login.body.as_str()),
        (
            StatusCode::UNAUTHORIZED,
            "that passkey is not, or no longer, anyone's"
        )
    );
    let added = add_passkey(&iv, &mut SoftKey::new()).await;
    assert_eq!(added.json(), json!({"label": "iv 6"}));
}

/// A ceremony is for what it was started for: one for logging in adds no passkey, and is over once
/// tried, like one for adding a passkey used to log in.
#[tokio::test]
async fn a_login_ceremony_adds_no_passkey() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let iv = anyone.log_in("iv", "correct horse").await;
    let options = anyone
        .post("/api/passkey-login-options", json!({}))
        .await
        .json();
    let mut key = SoftKey::new();
    let made = key.create(&json!({"publicKey": {
        "user": {"id": b64(passkey::handle(user_id(&boss, "iv")).as_bytes())},
        "challenge": options["publicKey"]["challenge"],
    }}));
    let finish = json!({"ceremony": options["ceremony"], "credential": made});
    let added = iv.post("/api/new-passkey", finish.clone()).await;
    assert_eq!(
        (added.status, added.body.as_str()),
        (StatusCode::BAD_REQUEST, "that ceremony was for logging in")
    );
    let again = iv.post("/api/new-passkey", finish).await;
    assert_eq!(
        (again.status, again.body.as_str()),
        (
            StatusCode::UNAUTHORIZED,
            "that passkey ceremony is unknown, finished or expired: try again"
        )
    );
    assert!(boss.db().users().unwrap().iter().all(|u| u.keys.is_empty()));
}

/// A passkey logs in only the user it was added for: one whose user handle names another user,
/// as a tampered authenticator might send, logs nobody in.
#[tokio::test]
async fn a_passkey_logs_in_only_the_user_it_is_for() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    add_user(&anyone, "ci", "write").await;
    let iv = anyone.log_in("iv", "correct horse").await;
    let mut key = SoftKey::new();
    assert_eq!(add_passkey(&iv, &mut key).await.status, StatusCode::OK);
    key.handle = b64(passkey::handle(user_id(&boss, "ci")).as_bytes());
    let login = passkey_login(&anyone, &mut key).await;
    assert_eq!(
        (login.status, login.body.as_str()),
        (
            StatusCode::UNAUTHORIZED,
            "that passkey is not, or no longer, anyone's"
        )
    );
    assert_eq!(login.cookie, None);
}

/// A user removed while their passkey is being made gets none: the ceremony finds nobody to add it
/// to, and the db keeps no passkey of theirs.
#[tokio::test]
async fn a_passkey_is_not_added_for_a_user_removed_meanwhile() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    add_user(&anyone, "ci", "write").await;
    let ci = user_id(&boss, "ci");
    let options = anyone
        .post("/api/new-passkey-options", json!({"id": ci}))
        .await;
    assert_eq!(options.status, StatusCode::OK, "{}", options.body);
    let options = options.json();
    let made = SoftKey::new().create(&options);
    let removed = anyone.post("/api/remove-user", json!({"id": ci})).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    let finish = json!({"ceremony": options["ceremony"], "credential": made});
    let added = anyone.post("/api/new-passkey", finish).await;
    assert_eq!(
        (added.status, added.body),
        (StatusCode::NOT_FOUND, format!("no user {ci}"))
    );
    assert!(boss.db().users().unwrap().iter().all(|u| u.keys.is_empty()));
}

/// A password or an API token for a user who is not there is no such user (404), not the boss's
/// own failure, and writes nothing.
#[tokio::test]
async fn no_password_or_token_for_a_user_who_is_not_there() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    let password = json!({"id": 7, "password": "correct horse"});
    for answer in [
        anyone.post("/api/set-password", password).await,
        anyone.post("/api/new-token", json!({"id": 7})).await,
    ] {
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (StatusCode::NOT_FOUND, "no user 7")
        );
    }
    let users = boss.db().users().unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!((users[0].passwords, users[0].tokens), (0, 0));
}

/// A user added through the API has the one password they were added with, and nothing else: no
/// token, certificate or passkey.
#[tokio::test]
async fn a_new_user_has_their_password_and_nothing_else() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    assert_eq!(
        add_user(&anyone, "  ci  ", "write").await.status,
        StatusCode::CREATED
    );
    let users = boss.db().users().unwrap();
    let ci = users.iter().find(|u| u.name == "ci").unwrap();
    assert_eq!(ci.role, Role::Write);
    assert_eq!((ci.passwords, ci.tokens), (1, 0));
    assert!(ci.certs.is_empty() && ci.keys.is_empty());
    let (_, hash) = boss.db().password("ci").unwrap().unwrap();
    assert!(hash.starts_with("$argon2id$"), "{hash}");
    anyone.log_in("ci", "correct horse").await;
}

/// A ceremony lasts CEREMONY_MS from when it begins, and one past it cannot be ended even before
/// anything sweeps it away.
#[test]
fn a_passkey_ceremony_lasts_five_minutes() {
    let boss = boss(BTreeMap::new());
    let webauthn = passkey::webauthn("http://localhost:7357").unwrap();
    let (_, state) = webauthn.start_discoverable_authentication().unwrap();
    let before = now();
    let id = boss.begin_ceremony(Ceremony::Login(state)).unwrap();
    let expires = lock(&boss.ceremonies).get(&id).unwrap().expires;
    assert!(
        (before + passkey::CEREMONY_MS..=now() + passkey::CEREMONY_MS).contains(&expires),
        "{expires}"
    );
    lock(&boss.ceremonies).get_mut(&id).unwrap().expires = now() - 1;
    assert!(boss.end_ceremony(&id).is_err());
    assert!(lock(&boss.ceremonies).is_empty());
    assert!(boss.end_ceremony("never begun").is_err());
}

/// Statements the boss's db has started since its tracer was installed.
static STATEMENTS: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn count_statement(
    _: std::ffi::c_uint,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
    _: *mut std::ffi::c_void,
) -> std::ffi::c_int {
    STATEMENTS.fetch_add(1, Ordering::SeqCst);
    0
}

/// The guard runs on every checked request, so what it reads must not grow with the users and
/// their credentials: a logged-out request costs the same with one user as with a hundred.
#[tokio::test]
async fn a_checked_request_reads_the_same_with_many_users() {
    let (boss, url) = served().await;
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    // SAFETY: the callback touches only an atomic, and the connection outlives the test.
    unsafe {
        let mask = rusqlite::ffi::SQLITE_TRACE_STMT as std::ffi::c_uint;
        let traced = rusqlite::ffi::sqlite3_trace_v2(
            conn.handle(),
            mask,
            Some(count_statement),
            std::ptr::null_mut(),
        );
        assert_eq!(traced, 0);
    }
    *lock(&boss.db) = db::prepare(conn).unwrap();
    let anyone = Caller::anyone(&url);
    let statements = async || {
        let before = STATEMENTS.load(Ordering::SeqCst);
        assert_eq!(anyone.get("/api/pipelines").await.status, StatusCode::OK);
        STATEMENTS.load(Ordering::SeqCst) - before
    };
    let few = statements().await;
    for i in 0..100 {
        let id = boss
            .db()
            .add_user(&format!("user {i}"), Role::Read, "hash")
            .unwrap();
        boss.db()
            .add_credential(
                id,
                "certificate",
                &json!({ "label": "laptop", "fingerprint": format!("{i:064}"), "expires": "2099-01-01" }),
            )
            .unwrap();
    }
    assert_eq!(statements().await, few);
}

/// The browser keeps the session cookie as long as the boss keeps the session: 30 days since it was
/// last used. A cookie that still said 30 days since logging in would log out a daily user then.
#[tokio::test]
async fn a_session_in_use_keeps_its_cookie_in_the_browser_too() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    add_user(&anyone, "iv", "admin").await;
    let iv = user_id(&boss, "iv");
    let auth::Token { token, hash } = auth::new_token().unwrap();
    // Logged in 29 days ago, and used every day since.
    let day = 24 * 60 * 60 * 1000;
    boss.db().add_session(&hash, iv, now() + day).unwrap();
    let browser = anyone.with_cookie(&format!("bettertest_session={token}"));
    let answer = browser.me().await;
    assert_eq!(answer.json()["name"], "iv");
    assert_eq!(
        answer.cookie,
        Some(format!(
            "bettertest_session={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"
        ))
    );
    // Logged out, or with a session the boss no longer has, nothing is set.
    assert_eq!(anyone.me().await.cookie, None);
    let forged = anyone.with_cookie(&format!("bettertest_session={}", "0".repeat(64)));
    assert_eq!(forged.me().await.cookie, None);
}

/// On a boss that lets logged out read, the router and guard together: HEAD reads what GET reads
/// (curl -I, link checkers), changing the settings still takes an admin, and an admin's route
/// typed with a slash after it is only sent to the route without, which then refuses.
#[tokio::test]
async fn reading_is_reading_whatever_the_method_or_slash() {
    let (boss, url) = served().await;
    boss.db().set_role(0, Role::Read).unwrap();
    let anyone = Caller::anyone(&url);
    let head = anyone
        .call(reqwest::Method::HEAD, "/api/pipelines", None)
        .await;
    assert_eq!((head.status, head.body.as_str()), (StatusCode::OK, ""));
    let get = anyone.get("/api/pipelines").await;
    assert_eq!(get.status, StatusCode::OK, "{}", get.body);
    let put = anyone
        .call(
            reqwest::Method::PUT,
            "/api/settings",
            Some(json!({"artifact_days": 1, "log_days": null})),
        )
        .await;
    assert_eq!(put.status, StatusCode::UNAUTHORIZED, "{}", put.body);
    assert_eq!(boss.db().settings().unwrap(), Settings::default());

    let stay = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let slashed = stay.get(format!("{url}/api/users/")).send().await.unwrap();
    assert_eq!(slashed.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(slashed.headers()[header::LOCATION], "/api/users");
    assert_eq!(slashed.text().await.unwrap(), "");
    let users = anyone.get("/api/users").await;
    let why = "log in to do this: it needs admin access";
    assert_eq!(
        (users.status, users.body.as_str()),
        (StatusCode::UNAUTHORIZED, why)
    );
}

/// A boss that speaks HTTPS, with a self-signed certificate for localhost.
fn boss_with_https() -> Shared {
    use openssl::{asn1::Asn1Time, ec, hash::MessageDigest, nid::Nid, pkey::PKey, x509};
    let group = ec::EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap();
    let key = PKey::from_ec_key(ec::EcKey::generate(&group).unwrap()).unwrap();
    let mut name = x509::X509NameBuilder::new().unwrap();
    name.append_entry_by_nid(Nid::COMMONNAME, "localhost")
        .unwrap();
    let name = name.build();
    let mut cert = x509::X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
        .unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    let dir = std::env::temp_dir().join(format!("bettertest-users-tls-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let (cert_path, key_path) = (dir.join("boss.crt"), dir.join("boss.key"));
    std::fs::write(&cert_path, cert.build().to_pem().unwrap()).unwrap();
    std::fs::write(&key_path, key.private_key_to_pem_pkcs8().unwrap()).unwrap();
    let tls = tls::load(&cert_path, &key_path).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let mut boss = boss(BTreeMap::new());
    Arc::get_mut(&mut boss).unwrap().tls = Some(tls);
    boss
}

/// Over HTTPS, a user gets certificates numbered on, at most MOST_CERTIFICATES of them. Nobody gets
/// one for logged out or for a user who is not there.
#[tokio::test]
async fn a_user_gets_at_most_five_certificates_and_only_a_user_who_is_there() {
    let boss = boss_with_https();
    let iv = boss.db().add_user("iv", Role::Admin, "hash").unwrap();
    let make = |id: i64| {
        let id = serde_json::from_value(json!({ "id": id })).unwrap();
        new_certificate(State(boss.clone()), Json(id))
    };
    for n in 1..=MOST_CERTIFICATES {
        let made = make(iv).await.unwrap().0;
        assert_eq!(made.label, format!("iv {n}"));
    }
    let full = make(iv).await.err().unwrap();
    let why = "iv has 5 certificates already: revoke one first";
    assert_eq!(full, (StatusCode::CONFLICT, why.to_string()));
    for nobody in [0, iv + 1] {
        let refused = make(nobody).await.err().unwrap();
        assert_eq!(
            refused,
            (StatusCode::NOT_FOUND, format!("no user {nobody}"))
        );
    }
}

/// A user whose name is longer than a certificate's CN holds (64 characters) still gets one, as
/// any user does: it was a 500, OpenSSL's "string too long".
#[tokio::test]
async fn a_user_with_a_long_name_gets_a_certificate() {
    let boss = boss_with_https();
    let name = "an intern on two hours of sleep, with a name longer than x509 holds";
    assert!(name.len() > 64);
    let user = boss.db().add_user(name, Role::Read, "hash").unwrap();
    let id = serde_json::from_value(json!({ "id": user })).unwrap();
    let made = new_certificate(State(boss.clone()), Json(id))
        .await
        .unwrap()
        .0;
    assert_eq!(made.label, format!("{name} 1"));
    let users = boss.db().users().unwrap();
    let certs = users.iter().find(|u| u.id == user).map(|u| u.certs.len());
    assert_eq!(certs, Some(1));
}

/// Nobody gets a passkey for logged out or for a user who is not there, from an admin either.
#[tokio::test]
async fn no_passkey_for_logged_out_or_a_user_who_is_not_there() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    for nobody in [0, 7] {
        let answer = anyone
            .post("/api/new-passkey-options", json!({"id": nobody}))
            .await;
        assert_eq!(
            (answer.status, answer.body),
            (StatusCode::NOT_FOUND, format!("no user {nobody}"))
        );
    }
    assert!(boss.db().users().unwrap().iter().all(|u| u.keys.is_empty()));
}

/// A page of another origin on the same site, like an artifact's, gets the session cookie with
/// what it sends: the boss takes no change from it, nor from another site. Its own pages, and curl
/// or a forge, which send no Sec-Fetch-Site, change things as before; reads stay open, but for a
/// terminal's stream, which starts a shell.
#[tokio::test]
async fn only_the_boss_s_own_pages_change_anything() {
    let (_, url) = served().await;
    let fetched_from = |site: &str| Caller {
        credential: Some((
            header::HeaderName::from_static("sec-fetch-site"),
            site.into(),
        )),
        ..Caller::anyone(&url)
    };
    let worker = json!({"url": "http://worker-host:7358", "key": "k3y"});
    const TERMINAL: &str = "/api/worker-terminal/stream?url=http://nowhere:7358&cols=80&rows=24";
    for site in ["same-site", "cross-site"] {
        let refused = fetched_from(site)
            .post("/api/add-worker", worker.clone())
            .await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{site}");
        assert_eq!(
            refused.body,
            "only the boss's own pages may change anything"
        );
        assert_eq!(
            fetched_from(site).get("/api/workers").await.status,
            StatusCode::OK
        );
        // A GET, but it starts a shell on the worker.
        let refused = fetched_from(site).get(TERMINAL).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{site}");
    }
    let opened = fetched_from("same-origin").get(TERMINAL).await;
    assert_eq!(
        (opened.status, opened.body),
        (
            StatusCode::NOT_FOUND,
            "no worker http://nowhere:7358".into()
        )
    );
    let added = fetched_from("same-origin")
        .post("/api/add-worker", worker.clone())
        .await;
    assert_eq!(added.status, StatusCode::NO_CONTENT, "{}", added.body);
    let added = Caller::anyone(&url).post("/api/add-worker", worker).await;
    assert_eq!(added.status, StatusCode::NO_CONTENT, "{}", added.body);
}

/// The cookie goes out again only when the request came with one, never for an API token or a
/// client certificate. For one the boss found no user for, see
/// a_session_in_use_keeps_its_cookie_in_the_browser_too.
#[test]
fn only_a_session_in_use_is_sent_again() {
    let mut headers = HeaderMap::new();
    assert_eq!(kept_session(&headers), None);
    headers.insert(
        header::COOKIE,
        "a=1; bettertest_session=abc".parse().unwrap(),
    );
    let [(name, cookie)] = kept_session(&headers).unwrap();
    assert_eq!(name, header::SET_COOKIE);
    assert_eq!(
        cookie,
        "bettertest_session=abc; Path=/; HttpOnly; SameSite=Lax; Max-Age=2592000"
    );
}

/// Certificates made for one user at once (two admins, or a double click) still get labels of
/// their own, and no more than MOST_CERTIFICATES of them: each is checked again once it is made.
#[tokio::test]
async fn certificates_made_at_once_never_share_a_label_or_pass_the_limit() {
    let boss = boss_with_https();
    let iv = boss.db().add_user("iv", Role::Admin, "hash").unwrap();
    let mut making = tokio::task::JoinSet::new();
    for _ in 0..2 * MOST_CERTIFICATES {
        let id = serde_json::from_value(json!({ "id": iv })).unwrap();
        making.spawn(new_certificate(State(boss.clone()), Json(id)));
    }
    let made = making.join_all().await;
    let made: Vec<String> = made
        .into_iter()
        .filter_map(|m| Some(m.ok()?.0.label))
        .collect();
    let users = boss.db().users().unwrap();
    let user = users.iter().find(|u| u.id == iv).unwrap();
    let mut labels: Vec<&str> = user.certs.iter().map(|c| c.label.as_str()).collect();
    labels.sort_unstable();
    labels.dedup();
    assert_eq!(labels.len(), user.certs.len(), "{labels:?}");
    assert_eq!(made.len(), user.certs.len());
    assert!((1..=MOST_CERTIFICATES).contains(&made.len()), "{made:?}");
}

/// A role or a revoke aimed at nothing says so, as a password set for nobody does, rather than
/// answer as if it had been done: a password is no certificate or passkey to revoke.
#[tokio::test]
async fn a_change_to_nobody_is_not_found() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    let nobody = anyone
        .post("/api/set-role", json!({"id": 42, "role": "read"}))
        .await;
    assert_eq!(
        (nobody.status, nobody.body.as_str()),
        (StatusCode::NOT_FOUND, "no user 42")
    );
    add_user(&anyone, "iv", "admin").await;
    // The db is new: iv's password is its first credential.
    let password = 1;
    let revoked = anyone
        .post("/api/revoke-credential", json!({"id": password}))
        .await;
    assert_eq!(
        (revoked.status, revoked.body),
        (
            StatusCode::NOT_FOUND,
            format!("no certificate or passkey {password}")
        )
    );
    let iv = user_id(&boss, "iv");
    let users = boss.db().users().unwrap();
    assert_eq!(users.iter().find(|u| u.id == iv).unwrap().passwords, 1);
}
