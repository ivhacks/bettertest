// Secrets: values the boss keeps for the tasks that declare them by name. Only a logged-in admin
// lists or changes them (see auth::needs_login), and no route reads a value back.

use super::*;

/// The names of the secrets. Their values never leave the boss but for the tasks that declare them.
pub(super) async fn get_secrets(State(boss): State<Shared>) -> Result<Json<Vec<String>>, Failure> {
    boss.db().secret_names().map(Json).map_err(internal)
}

#[derive(Deserialize)]
pub(super) struct SetSecret {
    name: String,
    value: String,
}

/// Adds a secret, or gives one a new value.
pub(super) async fn set_secret(
    State(boss): State<Shared>,
    Json(set): Json<SetSecret>,
) -> Result<StatusCode, Failure> {
    if !valid_secret_name(&set.name) {
        let why = format!("{:?} cannot be a secret's name: {SECRET_NAMES}", set.name);
        return Err(bad_request(why));
    }
    let set = boss.db().set_secret(&set.name, &set.value);
    set.map(|()| StatusCode::NO_CONTENT).map_err(internal)
}

#[derive(Deserialize)]
pub(super) struct Name {
    name: String,
}

pub(super) async fn remove_secret(
    State(boss): State<Shared>,
    Json(Name { name }): Json<Name>,
) -> Result<StatusCode, Failure> {
    let removed = boss.db().remove_secret(&name);
    removed.map(|()| StatusCode::NO_CONTENT).map_err(internal)
}
