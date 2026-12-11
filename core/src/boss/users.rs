// Users: who a request is, logging in (passwords, certificates, passkeys), and the users page.

use super::*;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential,
};

impl Boss {
    /// Keeps a passkey ceremony's state for five minutes, under a new id the browser sends back.
    pub(super) fn begin_ceremony(&self, ceremony: Ceremony) -> Result<String, Failure> {
        let (id, _) = auth::new_token().map_err(internal)?;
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
    // Logging in never takes away what logged out may do.
    let me = |name, role: Role| Me {
        name,
        role: role.max(logged_out),
        logged_in: true,
    };
    let authorization = text_header(headers, header::AUTHORIZATION);
    if let Some(token) = authorization.strip_prefix("Bearer ").map(str::trim) {
        let hash = auth::token_hash(token);
        // A running task reads what its run needs; nothing more.
        if lock(&boss.task_tokens).contains_key(&hash) {
            return Ok((me("a running task".into(), Role::Read), None));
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
            if expires < now + auth::SESSION_MS - 24 * 60 * 60 * 1000 {
                db.extend_session(&hash, now + auth::SESSION_MS)
                    .map_err(internal)?;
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
    let Some(needed) = auth::needed(request.method().as_str(), request.uri().path()) else {
        return next.run(request).await;
    };
    let me = match who(&boss, request.headers(), &peer) {
        Ok((me, _)) => me,
        Err(failure) => return failure.into_response(),
    };
    if me.role >= needed {
        return next.run(request).await;
    }
    // 401 when logging in could help, 403 when the user is logged in and still may not.
    let needs = needed.as_str();
    if !me.logged_in {
        return unauthorized(format!("log in to do this: it needs {needs} access")).into_response();
    }
    let (name, role) = (&me.name, me.role.as_str());
    let why = format!("{name} has {role} access, and this needs {needs}");
    (StatusCode::FORBIDDEN, why).into_response()
}

pub(super) async fn get_me(
    State(boss): State<Shared>,
    ConnectInfo(peer): ConnectInfo<tls::Peer>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    let (me, user) = who(&boss, &headers, &peer)?;
    // Every page load asks: the browser keeps a session in use as long as the boss does.
    let cookie = match auth::session_token(text_header(&headers, header::COOKIE)) {
        Some(token) if user.is_some() => session_cookie(token, auth::SESSION_MS / 1000),
        _ => Response::default(),
    };
    Ok((cookie.into_parts().0.headers, Json(me)).into_response())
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
    let refused = unauthorized("that name and password do not match");
    let (user, stored) = found.ok_or_else(|| refused.clone())?;
    // Argon2 takes a moment of CPU and memory on purpose: off the async threads.
    let password = login.password;
    let checks = tokio::task::spawn_blocking(move || auth::check_password(&password, &stored));
    if !checks.await.map_err(internal)? {
        return Err(refused);
    }
    start_session(&boss, user)
}

/// Logs the browser in as `user`: a new session, in an HttpOnly cookie.
fn start_session(boss: &Boss, user: i64) -> Result<Response, Failure> {
    let (token, hash) = auth::new_token().map_err(internal)?;
    boss.db()
        .add_session(&hash, user, now() + auth::SESSION_MS)
        .map_err(internal)?;
    Ok(session_cookie(&token, auth::SESSION_MS / 1000))
}

/// Sets the session cookie to `token`, for `max_age` seconds.
fn session_cookie(token: &str, max_age: u64) -> Response {
    let cookie = format!(
        "{}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}",
        auth::COOKIE
    );
    ([(header::SET_COOKIE, cookie)], StatusCode::NO_CONTENT).into_response()
}

pub(super) async fn logout(
    State(boss): State<Shared>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    if let Some(token) = auth::session_token(text_header(&headers, header::COOKIE)) {
        boss.db()
            .end_session(&auth::token_hash(token), now())
            .map_err(internal)?;
    }
    Ok(session_cookie("", 0))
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
    let mut db = boss.db();
    let id = db.add_user(name, new.role).map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            conflict(format!("there is a user named {name} already"))
        }
        e => internal(e),
    })?;
    db.set_password(id, &hash).map_err(internal)?;
    Ok(StatusCode::CREATED)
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

/// `name` and a number past every one in `labels`, so no two of a user's certificates or
/// passkeys share a name, revoked or not.
fn next_label<'a>(name: &str, labels: impl Iterator<Item = &'a String>) -> String {
    let numbers = labels.filter_map(|label| label.rsplit(' ').next()?.parse::<u32>().ok());
    format!("{name} {}", numbers.max().unwrap_or(0) + 1)
}

/// Refuses a change to users that would leave nobody able to administer the boss.
fn check_lockout(boss: &Boss, change: impl FnOnce(&mut Vec<User>)) -> Result<(), Failure> {
    let mut users = boss.db().users().map_err(internal)?;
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
    check_lockout(&boss, |users| {
        for u in users.iter_mut().filter(|u| u.id == set.id) {
            u.role = set.role;
        }
    })?;
    boss.db().set_role(set.id, set.role).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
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
    boss.db().set_password(set.id, &hash).map_err(internal)?;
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
    check_lockout(&boss, |users| users.retain(|u| u.id != user.id))?;
    boss.db().remove_user(user.id).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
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
    let (token, hash) = auth::new_token().map_err(internal)?;
    boss.db().add_api_token(&hash, user.id).map_err(internal)?;
    Ok(Json(NewToken { token }))
}

pub(super) async fn revoke_tokens(
    State(boss): State<Shared>,
    Json(user): Json<Id>,
) -> Result<StatusCode, Failure> {
    boss.db().revoke_api_tokens(user.id).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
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
    let owner = owner(&boss.db(), user.id)?;
    room(&owner, owner.certs.len(), MOST_CERTIFICATES, "certificates")?;
    let label = next_label(&owner.name, owner.certs.iter().map(|c| &c.label));
    let (name, made_label) = (owner.name.clone(), label.clone());
    let made = tokio::task::spawn_blocking(move || tls::client_certificate(&name, &made_label));
    let made = made.await.map_err(internal)?.map_err(internal)?;
    boss.db()
        .add_credential(
            user.id,
            "certificate",
            serde_json::json!({ "label": label, "fingerprint": made.fingerprint, "expires": made.expires }),
        )
        .map_err(internal)?;
    Ok(Json(NewCertificate {
        label,
        p12: openssl::base64::encode_block(&made.p12),
        password: made.password,
    }))
}

/// Revokes a client certificate or a passkey.
pub(super) async fn revoke_credential(
    State(boss): State<Shared>,
    Json(Id { id }): Json<Id>,
) -> Result<StatusCode, Failure> {
    check_lockout(&boss, |users| {
        for u in users.iter_mut() {
            u.certs.retain(|c| c.id != id);
            u.keys.retain(|k| k.id != id);
        }
    })?;
    boss.db().revoke_credential(id).map_err(internal)?;
    Ok(StatusCode::NO_CONTENT)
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
        (Some(id), Some(mine)) if id == mine => id,
        (Some(id), _) if me.role == Role::Admin => id,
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
    let owner = owner(&boss.db(), user)?;
    room(&owner, owner.keys.len(), MOST_PASSKEYS, "passkeys")?;
    // The user's passkeys, as webauthn-rs keeps them.
    let records = boss.db().user_passkeys(user).map_err(internal)?;
    let existing: Vec<webauthn_rs::prelude::Passkey> = records
        .iter()
        .map(|r| serde_json::from_str(r).map_err(internal))
        .collect::<Result<_, Failure>>()?;
    // An authenticator that already holds one of the user's passkeys says so instead of making
    // another.
    let exclude = existing.iter().map(|k| k.cred_id().clone()).collect();
    let webauthn = passkey::webauthn(&headers, boss.tls.is_some()).map_err(bad_request)?;
    let (options, state) = webauthn
        .start_passkey_registration(
            passkey::handle(user),
            &owner.name,
            &owner.name,
            Some(exclude),
        )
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

/// User `id`, with every way they log in. Never logged out, whom no credential is for.
fn owner(db: &Db, id: i64) -> Result<User, Failure> {
    let users = db.users().map_err(internal)?;
    let user = users.into_iter().find(|u| u.id == id && id != 0);
    user.ok_or_else(|| not_found(format!("user {id}")))
}

/// Refuses another of `what` to `owner`, who has `have`, at most `most`.
fn room(owner: &User, have: usize, most: usize, what: &str) -> Result<(), Failure> {
    if have < most {
        return Ok(());
    }
    let name = &owner.name;
    Err(conflict(format!(
        "{name} has {most} {what} already: revoke one first"
    )))
}

/// What the browser sends back to finish a ceremony: its id, and the credential in its JSON form
/// (PublicKeyCredential.toJSON()).
#[derive(Deserialize)]
pub(super) struct Finish<T> {
    pub(super) ceremony: String,
    pub(super) credential: T,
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
    let webauthn = passkey::webauthn(&headers, boss.tls.is_some()).map_err(bad_request)?;
    let made = webauthn
        .finish_passkey_registration(&finish.credential, &state)
        .map_err(|e| bad_request(format!("the passkey does not check out: {e}")))?;
    let credential = auth::hex(made.cred_id());
    let record = serde_json::to_value(&made).map_err(internal)?;
    let db = boss.db();
    let owner = owner(&db, user)?;
    room(&owner, owner.keys.len(), MOST_PASSKEYS, "passkeys")?;
    if db.passkey(&credential).map_err(internal)?.is_some() {
        return Err(conflict("that passkey is added already"));
    }
    let label = next_label(&owner.name, owner.keys.iter().map(|k| &k.label));
    let data = serde_json::json!({ "label": label, "credential": credential, "passkey": record });
    db.add_credential(user, "passkey", data).map_err(internal)?;
    Ok(Json(serde_json::json!({ "label": label })))
}

/// Starts logging in with a passkey: the options for navigator.credentials.get(), and the
/// ceremony's id. No name: the authenticator offers whichever of the boss's passkeys it holds.
pub(super) async fn passkey_login_options(
    State(boss): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, Failure> {
    let webauthn = passkey::webauthn(&headers, boss.tls.is_some()).map_err(bad_request)?;
    let (options, state) = webauthn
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
    let webauthn = passkey::webauthn(&headers, boss.tls.is_some()).map_err(bad_request)?;
    let (handle, id) = webauthn
        .identify_discoverable_authentication(&finish.credential)
        .map_err(|e| unauthorized(format!("the passkey says nothing of whose it is: {e}")))?;
    let credential = auth::hex(id);
    let found = boss.db().passkey(&credential).map_err(internal)?;
    let found = found.filter(|(_, user, _)| passkey::user(handle) == *user);
    let Some((row, user, record)) = found else {
        return Err(unauthorized("that passkey is not, or no longer, anyone's"));
    };
    let mut key: webauthn_rs::prelude::Passkey = serde_json::from_str(&record).map_err(internal)?;
    let result = webauthn
        .finish_discoverable_authentication_v2(&finish.credential, state, &key)
        .map_err(|e| unauthorized(format!("the passkey does not check out: {e}")))?;
    if key.update_credential(&result) == Some(true) {
        let record = serde_json::to_value(&key).map_err(internal)?;
        boss.db().set_passkey(row, &record).map_err(internal)?;
    }
    start_session(&boss, user)
}
