// Tests of boss/secrets.rs: who may see and change secrets, through the boss's router and guard, and
// how a task gets the ones it declares, against a stand-in worker. A child of the boss's tests (see
// the #[path] in test/boss.rs), so it reaches what the boss keeps private.

use super::user_tests::{Caller, add_user, served};
use super::*;
use axum::extract::Multipart;
use serde_json::json;

/// On a boss nobody locked down, logged out is admin and uses the secrets logged out. Once an admin
/// locks it down, logged out no longer may, and a logged-in admin still does.
#[tokio::test]
async fn secrets_are_for_an_admin_logged_out_too_until_the_boss_is_locked_down() {
    let (_, url) = served().await;
    let anyone = Caller::anyone(&url);
    let secret = json!({"name": "API_KEY", "value": "s3cret-value"});
    let set = anyone.post("/api/set-secret", secret.clone()).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    let listed = anyone.get("/api/secrets").await;
    assert_eq!(
        (listed.status, listed.body.as_str()),
        (StatusCode::OK, r#"["API_KEY"]"#)
    );

    assert_eq!(
        add_user(&anyone, "root", "admin").await.status,
        StatusCode::CREATED
    );
    assert_eq!(
        add_user(&anyone, "dev", "write").await.status,
        StatusCode::CREATED
    );
    let admin = anyone.log_in("root", "correct horse").await;
    let set = admin.post("/api/set-secret", secret.clone()).await;
    assert_eq!(set.status, StatusCode::NO_CONTENT, "{}", set.body);
    let changed = json!({"name": "API_KEY", "value": "n3w-value"});
    assert_eq!(
        admin.post("/api/set-secret", changed).await.status,
        StatusCode::NO_CONTENT
    );
    let listed = admin.get("/api/secrets").await;
    assert_eq!(
        (listed.status, listed.body.as_str()),
        (StatusCode::OK, r#"["API_KEY"]"#)
    );
    // Nor does any page carry a value.
    for path in ["/secrets", "/api/secrets", "/api/users"] {
        let body = admin.get(path).await.body;
        assert!(
            !body.contains("s3cret-value") && !body.contains("n3w-value"),
            "{path}: {body}"
        );
    }

    for name in ["", "2FA", "API-KEY", "KEY NAME"] {
        let bad = admin
            .post("/api/set-secret", json!({"name": name, "value": "x"}))
            .await;
        assert_eq!(bad.status, StatusCode::BAD_REQUEST, "{name:?}");
    }
    // Logged in, but not an admin, once logged out is not one either: a role is never below
    // logged out's.
    let locked = admin
        .post("/api/set-role", json!({"id": 0, "role": "read"}))
        .await;
    assert_eq!(locked.status, StatusCode::NO_CONTENT, "{}", locked.body);
    let dev = anyone.log_in("dev", "correct horse").await;
    let refused = dev.get("/api/secrets").await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);

    // Locked down, logged out (read) may not, and hears to log in.
    for answer in [
        anyone.get("/api/secrets").await,
        anyone.post("/api/set-secret", secret).await,
        anyone
            .post("/api/remove-secret", json!({"name": "API_KEY"}))
            .await,
    ] {
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
        assert_eq!(answer.body, "log in to do this: it needs admin access");
    }

    let removed = admin
        .post("/api/remove-secret", json!({"name": "API_KEY"}))
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert_eq!(admin.get("/api/secrets").await.body, "[]");
}

/// A running task acts for its run, and only reads: on a boss nobody locked down, whose logged-out
/// user is admin, its token still may not list or change the secrets.
#[tokio::test]
async fn a_running_task_may_not_use_the_secrets_api() {
    let (boss, url) = served().await;
    lock(&boss.task_tokens).insert(auth::token_hash("task-token"));
    let task = Caller::anyone(&url).with_token("task-token");
    for answer in [
        task.get("/api/secrets").await,
        task.post("/api/set-secret", json!({"name": "API_KEY", "value": "x"}))
            .await,
        task.post("/api/remove-secret", json!({"name": "API_KEY"}))
            .await,
    ] {
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.body);
    }
    assert_eq!(boss.db().secret_names().unwrap(), Vec::<String>::new());
}

/// A stand-in worker that keeps the `secrets` field of every start-task form (empty without one),
/// and answers each with `stream`.
async fn secrets_worker(stream: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let forms: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = forms.clone();
    let start_task = move |mut form: Multipart| async move {
        let mut secrets = String::new();
        while let Some(field) = form.next_field().await.unwrap() {
            if field.name() == Some("secrets") {
                secrets = field.text().await.unwrap();
            }
        }
        lock(&heard).push(secrets);
        ([(header::CONTENT_TYPE, "text/event-stream")], stream)
    };
    let app = Router::new().route("/start-task", post(start_task));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, forms)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_gets_only_the_secrets_it_declares_and_its_log_never_shows_them() {
    // The task prints its secret, alone, in a line, and split over lines the way a PEM key is.
    let stream = "event: stdout\ndata: key=k3y-value!\ndata: -----BEGIN-----\ndata: abcdefgh\n\n\
                  event: stdout\ndata: ijklmnop\ndata: -----END-----\n\nevent: exit\ndata: 0\n\n";
    let (url, forms) = secrets_worker(stream).await;
    let boss = boss(workers(&[(&url, &["x86"], 0, 2)]));
    boss.db().set_secret("API_KEY", "k3y-value!").unwrap();
    let pem = "-----BEGIN-----\nabcdefgh\nijklmnop\n-----END-----\n";
    boss.db().set_secret("PEM", pem).unwrap();
    boss.db().set_secret("OTHER", "not-for-this-task").unwrap();
    // Nothing to hide of an empty one.
    boss.db().set_secret("EMPTY", "").unwrap();
    let declaring = |name: &str, secrets: &[&str]| Task {
        worker: Some(url.clone()),
        labels: vec![],
        secrets: secrets.iter().map(|s| s.to_string()).collect(),
        ..task(name)
    };
    let stage = Stage {
        name: "Deploy".into(),
        sandbox: None,
        tasks: vec![
            declaring("upload", &["API_KEY", "PEM", "EMPTY"]),
            declaring("check", &["API_KEY", "MISSING", "GONE"]),
        ],
    };
    let pipeline = Pipeline {
        stages: vec![stage.clone()],
        sandboxes: Default::default(),
    };
    let run = (boss.db())
        .insert_run("app", &pipeline, None, &BTreeMap::new())
        .unwrap();
    let r = Running {
        boss: boss.clone(),
        run: Arc::new(run.clone()),
        source: "".into(),
        cancelled: watch::channel(None).1,
        spanning: Spanning::default(),
        holds: Holds::default(),
        force: None,
    };
    let passed = run_parallel_stage(&r, &pipeline, 0, &stage, &run.stages[0]).await;
    assert!(!passed, "check has secrets the boss does not");

    let [upload, check] = [0, 1].map(|i| log_text(&boss, run.stages[0].tasks[i].id));
    assert_eq!(upload, ["key=***\n***\n***", "***\n***", "exit code 0",]);
    assert_eq!(
        check,
        ["the boss has no secret MISSING, GONE: add it on the Secrets page"]
    );
    // Only upload reached the worker, with its own secrets alone.
    let expected = json!({"API_KEY": "k3y-value!", "EMPTY": "", "PEM": pem}).to_string();
    assert_eq!(*lock(&forms), [expected]);
}

#[test]
fn a_value_is_hidden_whole_and_a_line_at_a_time() {
    let values = [
        "abc".to_string(),
        "abcdef".to_string(),
        "line one\n{\nline two".to_string(),
    ];
    let hidden = hidden(values.iter());
    assert_eq!(
        hidden,
        [
            "line one\n{\nline two",
            "line one",
            "line two",
            "abcdef",
            "abc"
        ]
    );
    // The longer first, so none of it is left; a brace alone is no secret.
    assert_eq!(
        mask("abcdefg abc { line two".into(), &hidden),
        "***g *** { ***"
    );
    assert!(super::hidden([String::new()].iter()).is_empty());
}

/// A secret's name is a key of a task's file and a name in a pipedef, so only ASCII will do: no
/// letter of another alphabet, nothing after a line break.
#[tokio::test]
async fn a_secret_s_name_is_ascii_letters_digits_and_underscores() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    for name in ["_", "A", "_2", "api_key", "KEY_2"] {
        let set = anyone
            .post("/api/set-secret", json!({"name": name, "value": "x"}))
            .await;
        assert_eq!(set.status, StatusCode::NO_CONTENT, "{name:?}: {}", set.body);
    }
    for name in ["2", "É", "KÉY", "KEY\n", "KEY-2", "a.b"] {
        let set = anyone
            .post("/api/set-secret", json!({"name": name, "value": "x"}))
            .await;
        assert_eq!(set.status, StatusCode::BAD_REQUEST, "{name:?}");
        let why = format!(
            "{name:?} cannot be a secret's name: a secret's name is letters, digits and '_', not \
             starting with a digit"
        );
        assert_eq!(set.body, why);
    }
    assert_eq!(
        boss.db().secret_names().unwrap(),
        ["A", "KEY_2", "_", "_2", "api_key"]
    );
}

/// A secret's value is kept exactly as given, whatever it holds: line breaks, quotes, other
/// alphabets, nothing at all. Setting a name again replaces its value rather than adding a second,
/// and removing a name there is no secret for removes nothing else.
#[tokio::test]
async fn a_secret_s_value_is_kept_exactly_and_replaced_whole() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    let values = [
        ("MULTI", "line one\nline two\r\n"),
        ("QUOTED", r#"a "quoted" \ value"#),
        ("UNICODE", "pässwörd 🔑"),
        ("EMPTY", ""),
    ];
    for (name, value) in values {
        let set = anyone
            .post("/api/set-secret", json!({"name": name, "value": value}))
            .await;
        assert_eq!(set.status, StatusCode::NO_CONTENT, "{name}: {}", set.body);
    }
    let names: Vec<String> = values.iter().map(|(name, _)| name.to_string()).collect();
    let kept = boss.db().secrets_named(&names).unwrap();
    let expected: BTreeMap<String, String> = values
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    assert_eq!(kept, expected);

    let again = json!({"name": "MULTI", "value": "replaced"});
    assert_eq!(
        anyone.post("/api/set-secret", again).await.status,
        StatusCode::NO_CONTENT
    );
    let multi = boss.db().secrets_named(&["MULTI".into()]).unwrap();
    assert_eq!(multi["MULTI"], "replaced");
    let listed = anyone.get("/api/secrets").await;
    assert_eq!(listed.body, r#"["EMPTY","MULTI","QUOTED","UNICODE"]"#);

    let gone = json!({"name": "NEVER_SET"});
    let removed = anyone.post("/api/remove-secret", gone).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(
        boss.db().secret_names().unwrap(),
        ["EMPTY", "MULTI", "QUOTED", "UNICODE"]
    );
}

/// A request to set a secret without a name or a value, or with one that is not a string, is
/// refused before anything is written.
#[tokio::test]
async fn a_secret_needs_a_name_and_a_value_both_strings() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    for body in [
        json!({"name": "API_KEY"}),
        json!({"value": "x"}),
        json!({"name": "API_KEY", "value": 7}),
        json!({"name": null, "value": "x"}),
    ] {
        let set = anyone.post("/api/set-secret", body.clone()).await;
        assert_eq!(
            set.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body}: {}",
            set.body
        );
    }
    assert!(boss.db().secret_names().unwrap().is_empty());
}

/// What makes a name, character by character: ASCII letters and '_' to start, then digits too.
/// Digits and letters of other scripts, which Rust's own is_alphanumeric takes, are not, nor is a
/// NUL, which would end the name for C.
#[tokio::test]
async fn a_secret_s_name_is_checked_a_character_at_a_time() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    let set = |name: &'static str| {
        let anyone = anyone.clone();
        async move {
            let body = json!({"name": name, "value": "x"});
            anyone.post("/api/set-secret", body).await.status
        }
    };
    for name in ["a", "Z", "__", "_9", "a9_b"] {
        assert_eq!(set(name).await, StatusCode::NO_CONTENT, "{name:?}");
    }
    for name in ["9a", "a٣", "ǅ", "ⅷ", "a\u{0}", "a\t", "a=b", " a", "a "] {
        assert_eq!(set(name).await, StatusCode::BAD_REQUEST, "{name:?}");
    }
    assert_eq!(
        boss.db().secret_names().unwrap(),
        ["Z", "_9", "__", "a", "a9_b"]
    );
}

/// Removing a secret removes that one only, and setting it again afterwards makes it anew.
#[tokio::test]
async fn removing_a_secret_leaves_the_others() {
    let (boss, url) = served().await;
    let anyone = Caller::anyone(&url);
    for name in ["A", "B", "C"] {
        let set = json!({"name": name, "value": format!("value of {name}")});
        assert_eq!(
            anyone.post("/api/set-secret", set).await.status,
            StatusCode::NO_CONTENT
        );
    }
    let removed = anyone
        .post("/api/remove-secret", json!({"name": "B"}))
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.body);
    assert_eq!(anyone.get("/api/secrets").await.body, r#"["A","C"]"#);
    let names = ["A".to_string(), "B".to_string(), "C".to_string()];
    let kept = boss.db().secrets_named(&names).unwrap();
    assert_eq!(
        kept.into_iter().collect::<Vec<_>>(),
        [
            ("A".to_string(), "value of A".to_string()),
            ("C".to_string(), "value of C".to_string())
        ]
    );
    let again = json!({"name": "B", "value": "new"});
    assert_eq!(
        anyone.post("/api/set-secret", again).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(anyone.get("/api/secrets").await.body, r#"["A","B","C"]"#);
    let missing = anyone.post("/api/remove-secret", json!({})).await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(anyone.get("/api/secrets").await.body, r#"["A","B","C"]"#);
}
