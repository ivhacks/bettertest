// Secrets: values the boss keeps for the tasks that declare them by name. Only an
// admin lists or changes them, logged out too while logged out is admin, and no route reads a
// value back. A running task's token counts as read, so it never may.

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
        let why = format!(
            "{:?} cannot be a secret's name: a secret's name is letters, digits and '_', not \
             starting with a digit",
            set.name
        );
        return Err(bad_request(why));
    }
    no_content(boss.db().set_secret(&set.name, &set.value))
}

/// Secret names are keys of the file a task reads them from, and names in pipedefs.
fn valid_secret_name(name: &str) -> bool {
    let mut chars = name.chars();
    let first = chars.next();
    first.is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Deserialize)]
pub(super) struct Name {
    name: String,
}

pub(super) async fn remove_secret(
    State(boss): State<Shared>,
    Json(Name { name }): Json<Name>,
) -> Result<StatusCode, Failure> {
    no_content(boss.db().remove_secret(&name))
}
