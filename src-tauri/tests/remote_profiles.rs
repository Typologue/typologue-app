use std::{fs, path::PathBuf};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::{Value, json};
use typologue::{Application, Result};

struct Study(PathBuf);

impl Study {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "typologue-remote-profile-{}-{name}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn open(&self) -> Application {
        Application::open_optional(None, &self.0).unwrap()
    }
    fn db(&self) -> Connection {
        Connection::open(self.0.join("study.sqlite3")).unwrap()
    }
}

impl Drop for Study {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rpc(app: &Application, op: &str, body: Value) -> Result<Value> {
    app.dispatch(serde_json::from_value(json!({"operation":op,"payload":body})).unwrap())
}

fn profile() -> Value {
    json!({"id":"gateway","name":"Gateway","protocol":"openai_compatible","defaultModel":"small","baseUrl":"http://127.0.0.1:23001/v1"})
}

fn remote() -> Value {
    json!({"kind":"remote","profileId":"gateway","model":"large","reasoningControl":"low"})
}
fn settings() -> Value {
    serde_json::from_str::<Value>(include_str!("../../shared/configs/default_settings.json"))
        .unwrap()["taskModelRouting"]
        .clone()
}

#[test]
fn profile_migration_retains_keys_and_route_deletion_is_atomic() {
    let data = Study::new("routes");
    // Open an existing pre-profile database.
    let db = data.db();
    db.execute("CREATE TABLE before_profiles (value INTEGER)", [])
        .unwrap();
    db.execute("INSERT INTO before_profiles VALUES (17)", [])
        .unwrap();
    let app = data.open();
    assert_eq!(
        db.query_row("SELECT value FROM before_profiles", [], |r| r
            .get::<_, i32>(0))
            .unwrap(),
        17
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for name in ["study.sqlite3", "study.sqlite3-shm", "study.sqlite3-wal"] {
            assert_eq!(
                fs::metadata(data.0.join(name))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    assert_eq!(
        rpc(&app, "getTaskModelRoutes", json!({})).unwrap(),
        settings()
    );
    let key = "sk-test-private-4f2a";
    let saved = rpc(
        &app,
        "saveRemoteProviderProfile",
        json!({"profile":profile(),"apiKey":key}),
    )
    .unwrap();
    assert_eq!(saved["credentialHint"], "sk-...4f2a");
    assert_eq!(saved["credentialStatus"], "configured");
    assert_eq!(saved["timeoutMs"], 20_000);
    assert_eq!(saved["reasoningControl"], "off");
    assert!(!saved.to_string().contains(key));
    let mut edit = saved.clone();
    edit["name"] = "Edited".into();
    edit["credentialHint"] = "untrusted".into();
    let edited = rpc(&app, "saveRemoteProviderProfile", json!({"profile":edit})).unwrap();
    assert_eq!(edited["credentialHint"], "sk-...4f2a");
    assert_eq!(
        db.query_row(
            "SELECT secret_payload FROM remote_provider_credentials",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        key
    );
    let mut routed = settings();
    routed["fallbackToLocal"] = false.into();
    for task in ["articleSummary", "wordSpelling"] {
        routed["routes"][task] = remote();
    }
    assert_eq!(
        rpc(&app, "saveTaskModelRoutes", routed.clone()).unwrap(),
        routed
    );
    let mut invalid = routed.clone();
    invalid["fallbackToLocal"] = true.into();
    invalid["routes"]["wordSpelling"]["profileId"] = "absent".into();
    assert!(rpc(&app, "saveTaskModelRoutes", invalid).is_err());
    app.shutdown().unwrap();
    let app = data.open();
    assert_eq!(rpc(&app, "getTaskModelRoutes", json!({})).unwrap(), routed);
    let remove = || {
        rpc(
            &app,
            "deleteRemoteProviderProfile",
            json!({"profileId":"gateway"}),
        )
    };
    db.execute_batch(
        "CREATE TRIGGER interrupt_delete BEFORE DELETE ON remote_provider_profiles
        BEGIN SELECT raise(ABORT,'simulated interruption'); END;",
    )
    .unwrap();
    assert!(remove().is_err());
    assert_eq!(rpc(&app, "getTaskModelRoutes", json!({})).unwrap(), routed);
    db.execute("DROP TRIGGER interrupt_delete", []).unwrap();
    assert_eq!(
        remove().unwrap(),
        json!({"deleted":true,"clearedRoutes":["articleSummary","wordSpelling"]})
    );
    let mut defaults = settings();
    defaults["fallbackToLocal"] = false.into();
    assert_eq!(
        rpc(&app, "getTaskModelRoutes", json!({})).unwrap(),
        defaults
    );
    assert_eq!(
        remove().unwrap(),
        json!({"deleted":false,"clearedRoutes":[]})
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM remote_provider_credentials",
            [],
            |r| r.get::<_, usize>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn provider_and_oauth_endpoints_require_tls_or_loopback() {
    let data = Study::new("url");
    let app = data.open();
    for endpoint in [
        "https://example.org/v1",
        "http://127.0.0.1:8800",
        "http://[::1]:4500/v1",
        "http://localhost",
    ] {
        let mut p = profile();
        p["baseUrl"] = endpoint.into();
        let saved = rpc(&app, "saveRemoteProviderProfile", json!({"profile":p})).unwrap();
        assert_eq!(saved["credentialStatus"], "missing");
        assert!(saved["credentialHint"].is_null());
    }
    for url in [
        "http://provider.test",
        "http://localhost.example.com",
        "http://127.0.0.2",
        "http://2130706433",
        "http://127.1",
        "http://[::2]",
        "https://user:private@provider.test",
        "file:///tmp/a",
        "https://provider.test/?key=private",
    ] {
        let mut p = profile();
        p["baseUrl"] = url.into();
        let error = rpc(&app, "saveRemoteProviderProfile", json!({"profile":p})).unwrap_err();
        assert_eq!(
            serde_json::to_value(error).unwrap()["code"],
            "invalid_request"
        );
    }
    for prop in ["tokenUrl", "authorizeUrl", "deviceCodeUrl"] {
        let mut p = profile();
        p["authMode"] = "subscription_oauth".into();
        p["oauthConfig"] = json!({"clientId":"client","tokenUrl":"https://issuer/token","authorizeUrl":"https://issuer/auth"});
        p["oauthConfig"][prop] = "http://provider.test/oauth".into();
        assert!(rpc(&app, "saveRemoteProviderProfile", json!({"profile":p})).is_err());
    }
    for key in [
        "clientSecret",
        "client-secret",
        "access_token",
        "refreshToken",
        "apiKey",
    ] {
        let mut p = profile();
        p["authMode"] = "subscription_oauth".into();
        p["oauthConfig"] = json!({"clientId":"public", "authorizeUrl":"https://issuer/auth",
            "tokenUrl":format!("https://issuer/token?{key}=private")});
        assert!(rpc(&app, "saveRemoteProviderProfile", json!({"profile":p})).is_err());
    }
    let short = rpc(
        &app,
        "saveRemoteProviderProfile",
        json!({"profile":profile(),"apiKey":"ab"}),
    )
    .unwrap();
    assert_eq!(short["credentialHint"], "...");
}

#[test]
fn backup_roundtrip_restores_only_nonsecret_profiles_and_routes() {
    let data = Study::new("backup");
    let app = data.open();
    let key = "sk-unique-backup-sentinel-2734";
    let access = "unique-access-token-sentinel";
    let refresh = "unique-refresh-token-sentinel";
    rpc(
        &app,
        "saveRemoteProviderProfile",
        json!({"profile":profile(),"apiKey":key}),
    )
    .unwrap();
    let mut p = profile();
    p["id"] = "subscription".into();
    p["authMode"] = "subscription_oauth".into();
    rpc(&app, "saveRemoteProviderProfile", json!({"profile":p})).unwrap();
    data.db().execute("INSERT INTO remote_provider_credentials VALUES ('subscription','oauth_tokens',?1,unixepoch())",
        [json!({"accessToken":access,"refreshToken":refresh,"expiresAt":null}).to_string()]).unwrap();
    let mut config = settings();
    config["routes"]["sentenceTranslation"] = remote();
    rpc(&app, "saveTaskModelRoutes", config.clone()).unwrap();
    let prefs = json!({"locale":"en","study":{"target":"en","order":["en","ja"],"profiles":{"ja":["en",""]},
        "stats":false,"pace":"wpm","kana":true,"romaji":false,"ipa":true,"summary":true,"hideSoftKeyboard":true,
        "shortcuts":{"retrySentence":"Tab","speakSentence":"Alt+KeyS","speakWord":"Alt+KeyW",
            "toggleTranslation":"Alt+KeyT","skipWord":"Alt+KeyN"}}});
    let saved = rpc(
        &app,
        "exportStudy",
        json!({"kind":"backup","preferences":prefs}),
    )
    .unwrap();
    let archive = STANDARD.decode(saved["base64"].as_str().unwrap()).unwrap();
    for private in [
        key,
        access,
        refresh,
        "remote_provider_credentials",
        "remote_provider_auth_attempts",
        "sk-...2734",
    ] {
        assert!(
            !archive
                .windows(private.len())
                .any(|word| word == private.as_bytes())
        );
    }
    let table = b"remote_provider_profiles";
    assert!(archive.windows(table.len()).any(|word| word == table));
    let restore = rpc(
        &app,
        "stageBackup",
        json!({"filename":"profile.zip","base64":saved["base64"]}),
    )
    .unwrap();
    rpc(&app, "restoreBackup", json!({"token":restore["token"]})).unwrap();
    let profiles = rpc(&app, "listRemoteProviderProfiles", json!({})).unwrap();
    assert_eq!(profiles.as_array().unwrap().len(), 2);
    for p in profiles.as_array().unwrap() {
        assert_eq!(p["credentialStatus"], "missing");
        assert!(p["credentialHint"].is_null());
    }
    assert_eq!(rpc(&app, "getTaskModelRoutes", json!({})).unwrap(), config);
    assert_eq!(
        data.db()
            .query_row(
                "SELECT count(*) FROM remote_provider_credentials",
                [],
                |r| r.get::<_, usize>(0)
            )
            .unwrap(),
        0
    );
}
