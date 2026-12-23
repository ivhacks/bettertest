// Users: who a request is, logging in (passwords, certificates, passkeys), and the users page.

use super::*;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Webauthn,
};

impl Boss {
    /// Keeps a passkey ceremony's state for five minutes, under a new id the browser sends back.
    pub(super) fn begin_ceremony(&self, ceremony: Ceremony) -> Result<String, Failure> {
        let id = auth::new_token().map_err(internal)?.token;
        let now = now();
        let mut ceremonies = lock(&self.ceremonies);
        ceremonies.retain(|_, p| p.expires > now);
        if ceremonies.len() >= MOST_CEREMONIES {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "too many passkey ceremonies under way: try again in a few minutes".into(),
            ));
        }
        let expires = now + passkey::CEREMONY_MS;
        ceremonies.insert(id.clone(), Pending { ceremony, expires });
        Ok(id)
    }

    fn webauthn(&self, headers: &HeaderMap) -> Result<Webauthn, Failure> {
        passkey::webauthn(&self.origin(headers)?).map_err(bad_request)
    }

    /// Ends a ceremony, which works once, handing back its state.
    pub(super) fn end_ceremony(&self, id: &str) -> Result<Ceremony, Failure> {
        match lock(&self.ceremonies).remove(id) {
            Some(pending) if pending.expires > now() => Ok(pending.ceremony),
            _ => Err(unauthorized(
                "that passkey ceremony is unknown, finished or expired: try again",
            )),
        }
    }
}

/// A passkey ceremony under way: adding a passkey to a user, or logging in with one. webauthn-rs's
/// state for it holds the challenge the authenticator has to sign.
pub(super) enum Ceremony {
    Register {
        user: i64,
        state: PasskeyRegistration,
    },
    Login(DiscoverableAuthentication),
}

pub(super) struct Pending {
    ceremony: Ceremony,
    pub(super) expires: u64,
}

/// The most passkey ceremonies under way at once. Each is a few dozen bytes for five minutes, and
/// anyone may start a login, so this bounds what they can make the boss hold.
pub(super) const MOST_CEREMONIES: usize = 10_000;

/// Who the request is: its session's user, or the logged-out user. Its role is the higher of the two,
/// so logging in never takes anything away. Extends a session that is in use. With it, the id of
/// its user when it is one (not logged out, not a running task).
pub(super) fn who(
    boss: &Boss,
    headers: &HeaderMap,
    peer: &tls::Peer,
) -> Result<(Me, Option<i64>), Failure> {
    let db = boss.db();
    let logged_out = db.logged_out().map_err(internal)?;
    let now = now();
    let me = |name, role: Role| Me {
        name,
        role: role.max(logged_out),
        logged_in: true,
    };
    let authorization = text_header(headers, header::AUTHORIZATION).split_once(' ');
    // RFC 7235: `bearer` is `Bearer`.
    if let Some((scheme, token)) = authorization
        && scheme.eq_ignore_ascii_case("bearer")
    {
        let hash = auth::token_hash(token.trim());
        // A running task reads what its run needs; nothing more, whatever logged out may do.
        if lock(&boss.task_tokens).contains(&hash) {
            let task = Me {
                name: "a running task".into(),
                role: Role::Read,
                logged_in: true,
            };
            return Ok((task, None));
        }
        if let Some((id, name, role)) = db.api_token(&hash).map_err(internal)? {
            return Ok((me(name, role), Some(id)));
        }
        return Err(unauthorized("that token is not, or no longer, valid"));
    }
    if let Some(token) = auth::session_token(text_header(headers, header::COOKIE)) {
        let hash = auth::token_hash(token);
        if let Some((id, name, role, expires)) = db.session(&hash, now).map_err(internal)? {
            // Pushed out once a day at most, so using the boss does not write on every request.
            // One not pushed out (a full disk) is still good until it expires.
            if expires < now + auth::SESSION_MS - 24 * 60 * 60 * 1000
                && let Err(e) = db.extend_session(&hash, now + auth::SESSION_MS)
            {
                eprintln!("could not extend a session: {e}");
            }
            return Ok((me(name, role), Some(id)));
        }
    }
    // A client certificate the browser presented over HTTPS logs its user in on every request.
    if let Some(fingerprint) = peer.certificate.as_deref()
        && let Some((id, name, role)) = db.certificate_user(fingerprint).map_err(internal)?
    {
        return Ok((me(name, role), Some(id)));
    }
    let logged_out = Me {
        name: "logged out".into(),
        role: logged_out,
        logged_in: false,
    };
    Ok((logged_out, None))
}

/// Lets a request through if who sent it may do what it asks (see auth::needed). Otherwise 401 or
/// 403, with what to do about it.
pub(super) async fn guard(
    State(boss): State<Shared>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    request: axum::extract::Request,
    next: Next,
) -> Response {
    // Only the boss's own pages change things. A page in the artifacts' origin is the same site,
    // so the browser sends it the session cookie, which keeps no other site out. A terminal's stream
    // is a GET, but it starts a shell on the worker.
    let fetched_from = text_header(request.headers(), SEC_FETCH_SITE);
    let path = request.uri().path();
    let reads = matches!(request.method().as_str(), "GET" | "HEAD");
    let changes = !reads || path == "/api/worker-terminal/stream";
    if changes && matches!(fetched_from, "same-site" | "cross-site") {
        let refused = "only the boss's own pages may change anything";
        return (StatusCode::FORBIDDEN, refused).into_response();
    }
    let Some(needed) = auth::needed(request.method().as_str(), path) else {
        return next.run(request).await;
    };
    let (me, _) = match who(&boss, request.headers(), &peer) {
        Ok(found) => found,
        Err(refused) => return refused.into_response(),
    };
    match refusal(&me, needed) {
        None => next.run(request).await,
        Some(refused) => refused.into_response(),
    }
}

const SEC_FETCH_SITE: header::HeaderName = header::HeaderName::from_static("sec-fetch-site");

/// Why `me` may not do what needs `needed`, if it may not: 401 when logging in could help, 403 when
/// the user is logged in and still may not.
pub(super) fn refusal(me: &Me, needed: Role) -> Option<Failure> {
    if me.role >= needed {
        return None;
    }
    let status = if me.logged_in {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::UNAUTHORIZED
    };
    Some((status, me.refused(needed)))
}

/// The session cookie again, for 30 more days, when the request came with one.
pub(super) fn kept_session(headers: &HeaderMap) -> Option<SetCookie> {
    let token = auth::session_token(text_header(headers, header::COOKIE))?;
    Some(set_cookie(token, auth::SESSION_MS / 1000))
}

#[derive(Deserialize)]
pub(super) struct Login {
    name: String,
    password: String,
}

/// Starts a session for a user whose password checks out, in an HttpOnly cookie.
pub(super) async fn login(
    State(boss): State<Shared>,
    Json(login): Json<Login>,
) -> Result<Response, Failure> {
    let found = boss.db().password(&login.name).map_err(internal)?;
    // The same answer for an unknown name as for a wrong password, so it says nothing about who exists.
    let refused = || unauthorized("that name and password do not match");
    let (user, stored) = found.ok_or_else(refused)?;
    let checks =
        tokio::task::spawn_blocking(move || auth::check_password(&login.password, &stored));
    if !checks.await.map_err(internal)? {
        return Err(refused());
    }
    start_session(&boss.db(), user)
}

/// Logs the browser in as `user`: a new session, in an HttpOnly cookie.
fn start_session(db: &Db, user: i64) -> Result<Response, Failure> {
    let auth::Token { token, hash } = auth::new_token().map_err(internal)?;
    db.add_session(&hash, user, now() + auth::SESSION_MS)
        .map_err(internal)?;
    let cookie = set_cookie(&token, auth::SESSION_MS / 1000);
    Ok((cookie, StatusCode::NO_CONTENT).into_response())
}

pub(super) type SetCookie = [(header::HeaderName, String); 1];

fn set_cookie(token: &str, max_age: u64) -> SetCookie {
    let cookie = format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}",
        auth::COOKIE
    );
    [(header::SET_COOKIE, cookie)]
}

pub(super) async fn logout(
    State(boss): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    if let Some(token) = auth::session_token(text_header(&headers, header::COOKIE)) {
        let ended = boss.db().end_session(&auth::token_hash(token));
        ended.map_err(internal)?;
    }
    Ok((set_cookie("", 0), StatusCode::NO_CONTENT).into_response())
}

pub(super) async fn get_users(State(boss): State<Shared>) -> Result<Json<Vec<User>>, Failure> {
    boss.db().users().map(Json).map_err(internal)
}

#[derive(Deserialize)]
pub(super) struct NewUser {
    name: String,
    role: Role,
    password: String,
}

pub(super) async fn add_user(
    State(boss): State<Shared>,
    Json(new): Json<NewUser>,
) -> Result<StatusCode, Failure> {
    let name = new.name.trim();
    if name.is_empty() || name == "logged out" {
        return Err(bad_request(format!("{name:?} cannot be a user's name")));
    }
    let hash = hash_password(new.password).await?;
    let taken = || conflict(format!("there is a user named {name} already"));
    let added = boss.db().add_user(name, new.role, &hash);
    added.map_err(|e| refused(e, taken))?;
    Ok(StatusCode::CREATED)
}

/// What a write the db refused means: one that breaks a constraint (a name taken, a user who is
/// not there) is the request's doing, as `why` says; anything else is the boss's.
fn refused(e: rusqlite::Error, why: impl FnOnce() -> Failure) -> Failure {
    match e.sqlite_error_code() {
        Some(rusqlite::ErrorCode::ConstraintViolation) => why(),
        _ => internal(e),
    }
}

/// A new password's hash, once it is long enough. Argon2 takes a moment of CPU and memory on
/// purpose: off the async threads.
async fn hash_password(password: String) -> Result<String, Failure> {
    if password.chars().count() < 8 {
        return Err(bad_request("a password has at least 8 characters"));
    }
    let hash = tokio::task::spawn_blocking(move || auth::hash_password(&password));
    hash.await.map_err(internal)?.map_err(internal)
}

/// The answer to a request whose write to the db went through.
pub(super) fn no_content(written: rusqlite::Result<()>) -> Result<StatusCode, Failure> {
    written.map(|_| StatusCode::NO_CONTENT).map_err(internal)
}

/// 204 for a write that changed something, 404 saying there is no `what` for one that did not.
fn found(
    changed: rusqlite::Result<bool>,
    what: std::fmt::Arguments,
) -> Result<StatusCode, Failure> {
    match changed.map_err(internal)? {
        true => Ok(StatusCode::NO_CONTENT),
        false => Err(not_found(what)),
    }
}

/// Refuses a change to users that would leave nobody able to administer the boss.
fn check_lockout(db: &Db, change: impl FnOnce(&mut Vec<User>)) -> Result<(), Failure> {
    let mut users = db.users().map_err(internal)?;
    change(&mut users);
    if auth::locks_out(&users) {
        return Err(conflict(
            "that would leave nobody able to administer bettertest: add an admin who can log in \
             first, or keep logged out at admin",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct SetRole {
    id: i64,
    role: Role,
}

pub(super) async fn set_role(
    State(boss): State<Shared>,
    Json(set): Json<SetRole>,
) -> Result<StatusCode, Failure> {
    let db = boss.db();
    check_lockout(&db, |users| {
        for u in users.iter_mut().filter(|u| u.id == set.id) {
            u.role = set.role;
        }
    })?;
    found(
        db.set_role(set.id, set.role),
        format_args!("user {}", set.id),
    )
}

#[derive(Deserialize)]
pub(super) struct SetPassword {
    id: i64,
    password: String,
}

pub(super) async fn set_password(
    State(boss): State<Shared>,
    Json(set): Json<SetPassword>,
) -> Result<StatusCode, Failure> {
    if set.id == 0 {
        return Err(bad_request("logged out has no password"));
    }
    let hash = hash_password(set.password).await?;
    let nobody = || not_found(format!("user {}", set.id));
    let written = boss.db().set_password(set.id, &hash);
    written.map_err(|e| refused(e, nobody))?;
    Ok(StatusCode::NO_CONTENT)
}

/// A user, or a credential, by id.
#[derive(Deserialize)]
pub(super) struct Id {
    id: i64,
}

pub(super) async fn remove_user(
    State(boss): State<Shared>,
    Json(user): Json<Id>,
) -> Result<StatusCode, Failure> {
    if user.id == 0 {
        let why = "logged out is always there; lower its role instead";
        return Err(bad_request(why));
    }
    let db = boss.db();
    check_lockout(&db, |users| users.retain(|u| u.id != user.id))?;
    no_content(db.remove_user(user.id))
}

/// Makes an API token for a user, for scripts and curl. It is shown this once: the db keeps only
/// its hash.
pub(super) async fn new_token(
    State(boss): State<Shared>,
    Json(user): Json<Id>,
) -> Result<Json<NewToken>, Failure> {
    if user.id == 0 {
        return Err(bad_request("logged out needs no token"));
    }
    let auth::Token { token, hash } = auth::new_token().map_err(internal)?;
    let nobody = || not_found(format!("user {}", user.id));
    let added = boss.db().add_api_token(&hash, user.id);
    added.map_err(|e| refused(e, nobody))?;
    Ok(Json(NewToken { token }))
}

pub(super) async fn revoke_tokens(
    State(boss): State<Shared>,
    Json(user): Json<Id>,
) -> Result<StatusCode, Failure> {
    no_content(boss.db().revoke_api_tokens(user.id))
}

/// Makes a client certificate for a user, for certificate login: the browser presents it over
/// HTTPS and is that user. The boss keeps only its fingerprint; key and file leave with this answer.
pub(super) async fn new_certificate(
    State(boss): State<Shared>,
    Json(user): Json<Id>,
) -> Result<Json<NewCertificate>, Failure> {
    if boss.tls.is_none() {
        let why = "certificate login needs HTTPS: start the boss with --cert and --key";
        return Err(conflict(why));
    }
    let (name, label) = owner(&boss.db(), user.id, Few::Certificates)?;
    let made_label = label.clone();
    let made = tokio::task::spawn_blocking(move || tls::client_certificate(&name, &made_label));
    let made = made.await.map_err(internal)?.map_err(internal)?;
    // Checked again under the db's lock: another made meanwhile would share its label, and the
    // two could pass the limit.
    let db = boss.db();
    if owner(&db, user.id, Few::Certificates)?.1 != label {
        return Err(conflict(
            "another certificate was made for them meanwhile: try again",
        ));
    }
    let data = serde_json::json!({ "label": label, "fingerprint": made.fingerprint, "expires": made.expires });
    db.add_credential(user.id, "certificate", &data)
        .map_err(internal)?;
    Ok(Json(NewCertificate {
        label,
        p12: openssl::base64::encode_block(&made.p12),
        password: made.password,
    }))
}

pub(super) async fn revoke_credential(
    State(boss): State<Shared>,
    Json(Id { id }): Json<Id>,
) -> Result<StatusCode, Failure> {
    let db = boss.db();
    check_lockout(&db, |users| {
        for u in users.iter_mut() {
            u.certs.retain(|c| c.id != id);
            u.keys.retain(|k| k.id != id);
        }
    })?;
    found(
        db.revoke_credential(id),
        format_args!("certificate or passkey {id}"),
    )
}

#[derive(Deserialize)]
pub(super) struct PasskeyFor {
    // None: the user logged in.
    id: Option<i64>,
}

/// Starts adding a passkey: the options for the browser's navigator.credentials.create(), in
/// WebAuthn's JSON form, and the ceremony's id. Users add passkeys for themselves; an admin may add
/// one for anyone, with an authenticator at hand (a security key to give them, say).
pub(super) async fn new_passkey_options(
    State(boss): State<Shared>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    headers: HeaderMap,
    Json(body): Json<PasskeyFor>,
) -> Result<Json<serde_json::Value>, Failure> {
    let (me, mine) = who(&boss, &headers, &peer)?;
    let user = match (body.id, mine) {
        (Some(id), mine) if mine == Some(id) || me.role == Role::Admin => id,
        (None, Some(mine)) => mine,
        _ if me.logged_in => {
            let why = format!("{} may add passkeys only for themselves", me.name);
            return Err((StatusCode::FORBIDDEN, why));
        }
        _ => {
            let why = "log in first: a passkey is added for the user logged in";
            return Err(unauthorized(why));
        }
    };
    let (name, _) = owner(&boss.db(), user, Few::Passkeys)?;
    // An authenticator that already holds one of the user's passkeys says so instead of making
    // another. The db keeps each as webauthn-rs does.
    let mut exclude = vec![];
    for record in boss.db().user_passkeys(user).map_err(internal)? {
        let key: Passkey = serde_json::from_str(&record).map_err(internal)?;
        exclude.push(key.cred_id().clone());
    }
    let (options, state) = boss
        .webauthn(&headers)?
        .start_passkey_registration(passkey::handle(user), &name, &name, Some(exclude))
        .map_err(internal)?;
    let mut options = serde_json::to_value(options.public_key).map_err(internal)?;
    // Discoverable, so logging in needs no name: the authenticator offers the boss's passkeys.
    options["authenticatorSelection"]["residentKey"] = "required".into();
    options["authenticatorSelection"]["requireResidentKey"] = true.into();
    let ceremony = boss.begin_ceremony(Ceremony::Register { user, state })?;
    Ok(Json(serde_json::json!({
        "ceremony": ceremony,
        "publicKey": options,
    })))
}

enum Few {
    Certificates,
    Passkeys,
}

/// The name of user `id`, who has room for another of `what`, and the label the new one gets: the
/// name and a number past every one of theirs, so no two of theirs share a label. Never
/// logged out, whom no credential is for.
fn owner(db: &Db, id: i64, what: Few) -> Result<(String, String), Failure> {
    let users = db.users().map_err(internal)?;
    let user = users.into_iter().find(|u| u.id == id && id != 0);
    let user = user.ok_or_else(|| not_found(format!("user {id}")))?;
    let (labels, most, what): (Vec<&str>, _, _) = match what {
        Few::Certificates => {
            let labels = user.certs.iter().map(|c| c.label.as_str());
            (labels.collect(), MOST_CERTIFICATES, "certificates")
        }
        Few::Passkeys => {
            let labels = user.keys.iter().map(|k| k.label.as_str());
            (labels.collect(), MOST_PASSKEYS, "passkeys")
        }
    };
    if labels.len() >= most {
        let why = format!("{} has {most} {what} already: revoke one first", user.name);
        return Err(conflict(why));
    }
    let numbers = labels
        .iter()
        .filter_map(|label| label.rsplit(' ').next()?.parse::<u32>().ok());
    let label = format!("{} {}", user.name, numbers.max().unwrap_or(0) + 1);
    Ok((user.name, label))
}

/// What the browser sends back to finish a ceremony: its id, and the credential in its JSON form
/// (PublicKeyCredential.toJSON()).
#[derive(Deserialize)]
pub(super) struct Finish<T> {
    ceremony: String,
    credential: T,
}

/// Finishes adding a passkey, once webauthn-rs finds that what the authenticator made checks out.
pub(super) async fn new_passkey(
    State(boss): State<Shared>,
    headers: HeaderMap,
    Json(finish): Json<Finish<RegisterPublicKeyCredential>>,
) -> Result<Json<serde_json::Value>, Failure> {
    let Ceremony::Register { user, state } = boss.end_ceremony(&finish.ceremony)? else {
        return Err(bad_request("that ceremony was for logging in"));
    };
    let made = boss
        .webauthn(&headers)?
        .finish_passkey_registration(&finish.credential, &state)
        .map_err(|e| bad_request(format!("the passkey does not check out: {e}")))?;
    let credential = auth::hex(made.cred_id());
    let record = serde_json::to_value(&made).map_err(internal)?;
    let db = boss.db();
    let (_, label) = owner(&db, user, Few::Passkeys)?;
    if db.passkey(&credential).map_err(internal)?.is_some() {
        return Err(conflict("that passkey is added already"));
    }
    let data = serde_json::json!({ "label": label, "credential": credential, "passkey": record });
    db.add_credential(user, "passkey", &data)
        .map_err(internal)?;
    Ok(Json(serde_json::json!({ "label": label })))
}

/// Starts logging in with a passkey: the options for navigator.credentials.get(), and the
/// ceremony's id. No name: the authenticator offers whichever of the boss's passkeys it holds.
pub(super) async fn passkey_login_options(
    State(boss): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Failure> {
    let (options, state) = boss
        .webauthn(&headers)?
        .start_discoverable_authentication()
        .map_err(internal)?;
    let ceremony = boss.begin_ceremony(Ceremony::Login(state))?;
    Ok(Json(serde_json::json!({
        "ceremony": ceremony,
        "publicKey": options.public_key,
    })))
}

/// Logs in with a passkey, once webauthn-rs finds its signature over the ceremony's challenge
/// checks out (and its signature counter has not gone back, which would mean a copied key).
pub(super) async fn passkey_login(
    State(boss): State<Shared>,
    headers: HeaderMap,
    Json(finish): Json<Finish<PublicKeyCredential>>,
) -> Result<Response, Failure> {
    let Ceremony::Login(state) = boss.end_ceremony(&finish.ceremony)? else {
        return Err(unauthorized("that ceremony was for adding a passkey"));
    };
    let webauthn = boss.webauthn(&headers)?;
    let (handle, id) = webauthn
        .identify_discoverable_authentication(&finish.credential)
        .map_err(|e| unauthorized(format!("the passkey says nothing of whose it is: {e}")))?;
    let found = boss.db().passkey(&auth::hex(id)).map_err(internal)?;
    let found = found.filter(|stored| passkey::user(handle) == stored.user);
    let Some(stored) = found else {
        return Err(unauthorized("that passkey is not, or no longer, anyone's"));
    };
    let mut key: Passkey = serde_json::from_str(&stored.record).map_err(internal)?;
    let result = webauthn
        .finish_discoverable_authentication_v2(&finish.credential, state, &key)
        .map_err(|e| unauthorized(format!("the passkey does not check out: {e}")))?;
    if key.update_credential(&result) == Some(true) {
        let record = serde_json::to_string(&key).map_err(internal)?;
        boss.db()
            .set_passkey(stored.row, &record)
            .map_err(internal)?;
    }
    start_session(&boss.db(), stored.user)
}
