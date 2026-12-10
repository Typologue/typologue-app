use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use url::form_urlencoded;

use super::*;

struct Data(PathBuf);
impl Data {
    fn open() -> (Self, Application) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "typologue-wire-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let app =
            Application::open_optional(crate::optional_starter_pack().as_deref(), &root).unwrap();
        (Self(root), app)
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rpc(app: &Application, operation: &str, payload: Value) -> Value {
    let request = serde_json::from_value(json!({"operation":operation,"payload":payload})).unwrap();
    app.dispatch(request).unwrap()
}

#[test]
fn probe_and_fetch_models_using_all_three_wire_protocols() {
    let (_data, app) = Data::open();
    for protocol in ["openai_compatible", "anthropic", "gemini"] {
        let schema = json!({"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],"additionalProperties":false});
        let (base, worker) = mock::serve(2, move |req| {
            let gemini = protocol == "gemini";
            let anthropic = protocol == "anthropic";
            let header = if anthropic {
                "x-api-key"
            } else if gemini {
                "x-goog-api-key"
            } else {
                "authorization"
            };
            assert_eq!(
                req.headers[header],
                if header == "authorization" {
                    "Bearer loopback-fixture"
                } else {
                    "loopback-fixture"
                }
            );
            if anthropic {
                assert_eq!(req.headers["anthropic-version"], "2023-06-01");
            }
            if req.method == "GET" {
                assert_eq!(req.target, "/v1/models");
                return (
                    200,
                    if gemini {
                        json!({"models":[{"name":"models/example"}]})
                    } else {
                        json!({"data":[{"id":"example"}]})
                    },
                );
            }
            assert_eq!(req.method, "POST");
            let body: Value = serde_json::from_str(&req.body).unwrap();
            let response = match protocol {
                "openai_compatible" => {
                    assert_eq!(req.target, "/v1/chat/completions");
                    assert_eq!(
                        body["response_format"],
                        json!({"type":"json_schema","json_schema":{"name":"connection_probe","strict":true,"schema":schema}})
                    );
                    assert_eq!(body["reasoning_effort"], "none");
                    assert_eq!(body["max_completion_tokens"], 32);
                    mock::openai(json!({"ok":true}))
                }
                "anthropic" => {
                    assert_eq!(req.target, "/v1/messages");
                    assert_eq!(
                        body["output_config"],
                        json!({"format":{"type":"json_schema","schema":schema}})
                    );
                    assert_eq!(body["thinking"], json!({"type":"disabled"}));
                    assert_eq!(body["max_tokens"], 32);
                    json!({"content":[{"type":"text","text":"{\"ok\":true}"}]})
                }
                _ => {
                    assert_eq!(req.target, "/v1/models/example:generateContent");
                    assert_eq!(
                        body["generationConfig"],
                        json!({"responseMimeType":"application/json","responseSchema":{
                        "type":"OBJECT","properties":{"ok":{"type":"BOOLEAN"}},"required":["ok"]},"thinkingConfig":{"thinkingBudget":0},"maxOutputTokens":32})
                    );
                    json!({"candidates":[{"content":{"parts":[{"text":"{\"ok\":true}"}]}}]})
                }
            };
            (200, response)
        });
        rpc(
            &app,
            "saveRemoteProviderProfile",
            json!({"profile":{"id":protocol,"name":"Loopback","baseUrl":format!("{base}/v1"),"protocol":protocol,"defaultModel":"example"},"apiKey":"loopback-fixture"}),
        );
        let result = rpc(
            &app,
            "testRemoteProviderProfile",
            json!({"profileId":protocol}),
        );
        assert_eq!(result["ok"], true, "{result}");
        assert_eq!(result["structuredOutputVerified"], true);
        assert_eq!(result["modelUsed"], "example");
        assert!(result["latencyMs"].is_u64());
        assert_eq!(
            rpc(
                &app,
                "fetchRemoteProviderModels",
                json!({"profileId":protocol})
            ),
            json!({"models":["example"]})
        );
        worker.join().unwrap();
    }
}

#[test]
fn anthropic_retries_unsupported_schema_with_single_forced_tool_and_validates_result() {
    let (base, worker) = mock::serve(2, |req| {
        let body: Value = serde_json::from_str(&req.body).unwrap();
        if body.get("output_config").is_some() {
            return (
                400,
                json!({"error":{"message":"output_config: extra inputs are not permitted"}}),
            );
        }
        assert_eq!(body["tools"].as_array().unwrap().len(), 1);
        assert_eq!(
            body["tool_choice"],
            json!({"type":"tool","name":"article_summary"})
        );
        assert_eq!(
            body["tools"][0]["input_schema"],
            schema::task("article_summary").unwrap().schema
        );
        assert_eq!(body["thinking"], json!({"type":"disabled"}));
        (
            200,
            json!({"content":[{"type":"tool_use","name":"article_summary","input":{
            "summary":"Test.","citations":[1],"translations":[{"text":"Test.","language":"en","unexpected":true}]}}]}),
        )
    });
    let p:Profile=serde_json::from_value(json!({"id":"mock","name":"Example","baseUrl":base,"protocol":"anthropic","defaultModel":"test"})).unwrap();
    assert!(generate(&p, "model", "off", "fixture", "article_summary", &json!({})).is_err());
    worker.join().unwrap();
}

fn oauth_profile(app: &Application, base: &str, mode: &str) {
    rpc(
        app,
        "saveRemoteProviderProfile",
        json!({"profile":{"id":"subscription","name":"Subscription","baseUrl":base,"protocol":"anthropic","defaultModel":"test","authMode":"subscription_oauth",
        "oauthConfig":{"clientId":"reader","tokenUrl":format!("{base}/token"),"authorizeUrl":format!("{base}/authorize"),"deviceCodeUrl":format!("{base}/device"),"mode":mode,"scopes":["read"]}}}),
    );
}

#[test]
fn pkce_callback_exchange_refresh_bearer_and_sign_out() {
    let (_data, app) = Data::open();
    let challenge = Arc::new(Mutex::new(String::new()));
    let expected = Arc::clone(&challenge);
    let mut count = 0;
    let (base, worker) = mock::serve(3, move |req| {
        count += 1;
        if count == 3 {
            assert_eq!(req.method, "GET");
            assert_eq!(req.target, "/models");
            assert_eq!(req.headers["authorization"], "Bearer refreshed-fixture");
            assert!(!req.headers.contains_key("x-api-key"));
            return (200, json!({"data":[{"id":"test"}]}));
        }
        assert_eq!(req.target, "/token");
        let form: HashMap<_, _> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(form["client_id"], "reader");
        if count == 1 {
            assert_eq!(form["grant_type"], "authorization_code");
            assert_eq!(form["code"], "browser-code");
            assert_eq!(
                URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes())),
                *expected.lock().unwrap()
            );
            assert!(form["redirect_uri"].starts_with("http://127.0.0.1:"));
            (
                200,
                json!({"access_token":"first-fixture","refresh_token":"renew-fixture","expires_in":20}),
            )
        } else {
            assert_eq!(form["grant_type"], "refresh_token");
            assert_eq!(form["refresh_token"], "renew-fixture");
            (
                200,
                json!({"access_token":"refreshed-fixture","expires_in":3600}),
            )
        }
    });
    oauth_profile(&app, &base, "pkce_loopback");
    let start = rpc(
        &app,
        "startProviderSubscriptionAuth",
        json!({"profileId":"subscription"}),
    );
    let token = json!({"authSessionId":start["authSessionId"]});
    // A delayed post-edit cleanup preserves the sign-in that began after that edit.
    app.oauth_sessions
        .invalidate(&connection(&app).unwrap(), "subscription")
        .unwrap();
    assert_eq!(
        rpc(&app, "pollProviderSubscriptionAuth", token.clone())["status"],
        "pending"
    );
    let authorize = Url::parse(start["authorizeUrl"].as_str().unwrap()).unwrap();
    let query: HashMap<_, _> = authorize.query_pairs().into_owned().collect();
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["scope"], "read");
    *challenge.lock().unwrap() = query["code_challenge"].clone();
    let callback = Url::parse(&query["redirect_uri"]).unwrap();
    for (state, status) in [("wrong", "400"), (&query["state"], "200")] {
        let mut stream = TcpStream::connect(("127.0.0.1", callback.port().unwrap())).unwrap();
        write!(
            stream,
            "GET /callback?code=browser-code&state={state} HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with(&format!("HTTP/1.1 {status}")));
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let reply = rpc(&app, "pollProviderSubscriptionAuth", token.clone());
        if reply["status"] != "pending" {
            assert_eq!(reply["status"], "completed", "{reply}");
            assert_eq!(reply["profile"]["credentialStatus"], "signed_in");
            assert_eq!(reply["profile"]["credentialHint"], "Subscription");
            assert!(!reply.to_string().contains("fixture"));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    rpc(
        &app,
        "fetchRemoteProviderModels",
        json!({"profileId":"subscription"}),
    );
    worker.join().unwrap();
    let out = rpc(
        &app,
        "signOutProviderSubscription",
        json!({"profileId":"subscription"}),
    );
    assert_eq!(out["credentialStatus"], "missing");
    assert_eq!(
        rpc(&app, "pollProviderSubscriptionAuth", token)["status"],
        "expired"
    );
}

#[test]
fn device_grant_obeys_poll_interval_and_handles_pending_then_completion() {
    let (_data, app) = Data::open();
    let mut count = 0;
    let (base, worker) = mock::serve(3, move |req| {
        count += 1;
        if count == 1 {
            assert_eq!(req.target, "/device");
            let verify = format!("http://{}/verify", req.headers["host"]);
            return (
                200,
                json!({"verification_uri":verify,"device_code":"opaque-code","user_code":"READ","expires_in":300,"interval":1}),
            );
        }
        assert_eq!(req.target, "/token");
        let form: HashMap<_, _> = form_urlencoded::parse(req.body.as_bytes())
            .into_owned()
            .collect();
        assert_eq!(
            form["grant_type"],
            "urn:ietf:params:oauth:grant-type:device_code"
        );
        assert_eq!(form["device_code"], "opaque-code");
        if count == 2 {
            (400, json!({"error":"authorization_pending"}))
        } else {
            (
                200,
                json!({"access_token":"device-fixture","expires_in":3600}),
            )
        }
    });
    oauth_profile(&app, &base, "device_code");
    let start = rpc(
        &app,
        "startProviderSubscriptionAuth",
        json!({"profileId":"subscription"}),
    );
    assert_eq!(start["userCode"], "READ");
    assert!(!start.to_string().contains("opaque-code"));
    let token = json!({"authSessionId":start["authSessionId"]});
    assert_eq!(
        rpc(&app, "pollProviderSubscriptionAuth", token.clone())["status"],
        "pending"
    );
    thread::sleep(Duration::from_millis(1050));
    assert_eq!(
        rpc(&app, "pollProviderSubscriptionAuth", token.clone())["status"],
        "pending"
    );
    thread::sleep(Duration::from_millis(1050));
    assert_eq!(
        rpc(&app, "pollProviderSubscriptionAuth", token)["status"],
        "completed"
    );
    worker.join().unwrap();
}

#[test]
fn reasoning_levels_map_to_each_provider_budget() {
    let tiers = ["minimal", "low", "medium", "high"];
    for protocol in ["openai_compatible", "anthropic", "gemini"] {
        let mut i = 0;
        let (base, worker) = mock::serve(4, move |req| {
            let body: Value = serde_json::from_str(&req.body).unwrap();
            let out = match protocol {
                "openai_compatible" => {
                    assert_eq!(body["reasoning_effort"], tiers[i]);
                    mock::openai(json!({"ok":true}))
                }
                "anthropic" => {
                    assert_eq!(body["thinking"]["type"], "enabled");
                    assert_eq!(
                        body["thinking"]["budget_tokens"],
                        [1024, 2048, 4096, 8192][i]
                    );
                    json!({"content":[{"type":"text","text":"{\"ok\":true}"}]})
                }
                _ => {
                    assert_eq!(
                        body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
                        [256, 1024, 4096, 8192][i]
                    );
                    json!({"candidates":[{"content":{"parts":[{"text":"{\"ok\":true}"}]}}]})
                }
            };
            i += 1;
            (200, out)
        });
        let p: Profile = serde_json::from_value(
            json!({"name":"mock","protocol":protocol,"defaultModel":"mock","baseUrl":base}),
        )
        .unwrap();
        for tier in tiers {
            generate(&p, "m", tier, "fixture", "connection_probe", &json!({})).unwrap();
        }
        worker.join().unwrap();
    }
}

#[test]
fn malformed_probe_responses_report_failure_without_echoing_provider_content() {
    let (_data, app) = Data::open();
    let mut replies = vec![
        (200, mock::openai(json!({"ok":false}))),
        (
            200,
            mock::openai(json!({"ok":true,"unknown":"untrusted response"})),
        ),
        (
            200,
            json!({"choices":[{"message":{"content":"untrusted response"}}]}),
        ),
        (401, json!({"error":"untrusted response"})),
    ]
    .into_iter();
    let (base, worker) = mock::serve(4, move |_| replies.next().unwrap());
    rpc(
        &app,
        "saveRemoteProviderProfile",
        json!({"profile":{"id":"bad","name":"Bad output",
        "protocol":"openai_compatible","defaultModel":"m","baseUrl":base},"apiKey":"fixture"}),
    );
    for _ in 0..4 {
        let probe = rpc(
            &app,
            "testRemoteProviderProfile",
            json!({"profileId":"bad"}),
        );
        assert_eq!(probe["ok"], false);
        assert_eq!(probe["structuredOutputVerified"], false);
        assert!(probe["error"].is_string());
        assert!(!probe.to_string().contains("untrusted response"));
    }
    worker.join().unwrap();
}

#[test]
fn sign_out_from_another_engine_during_exchange_cancels_the_grant() {
    use std::sync::mpsc::sync_channel;
    let (data, app) = Data::open();
    let other =
        Application::open_optional(crate::optional_starter_pack().as_deref(), &data.0).unwrap();
    let (began, exchange) = sync_channel(0);
    let (release, released) = sync_channel(0);
    let (base, worker) = mock::serve(2, move |req| {
        if req.target == "/device" {
            return (
                200,
                json!({"verification_uri":format!("http://{}/verify",req.headers["host"]),
                "device_code":"cancel-me","user_code":"READ","interval":1,"expires_in":300}),
            );
        }
        began.send(()).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        (200, json!({"access_token":"late-token","expires_in":3600}))
    });
    oauth_profile(&app, &base, "device_code");
    let auth = rpc(
        &app,
        "startProviderSubscriptionAuth",
        json!({"profileId":"subscription"}),
    );
    thread::sleep(Duration::from_millis(1050));
    thread::scope(|scope| {
        let wait = scope.spawn(|| {
            rpc(
                &app,
                "pollProviderSubscriptionAuth",
                json!({"authSessionId":auth["authSessionId"]}),
            )
        });
        exchange.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            rpc(
                &other,
                "signOutProviderSubscription",
                json!({"profileId":"subscription"})
            )["credentialStatus"],
            "missing"
        );
        release.send(()).unwrap();
        assert_eq!(wait.join().unwrap()["status"], "expired");
    });
    assert_eq!(
        profile(&connection(&app).unwrap(), "subscription")
            .unwrap()
            .credential_status,
        "missing"
    );
    worker.join().unwrap();
}

#[test]
fn failed_refresh_marks_subscription_expired_until_next_sign_in() {
    let (_data, app) = Data::open();
    let (base, worker) = mock::serve(1, |req| {
        assert_eq!(req.target, "/token");
        (
            400,
            json!({"error":"invalid_grant","error_description":"revoked-fixture"}),
        )
    });
    oauth_profile(&app, &base, "pkce_loopback");
    let db = connection(&app).unwrap();
    let expiry = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 30;
    db.execute("INSERT INTO remote_provider_credentials VALUES ('subscription','oauth_tokens',?1,unixepoch())",
        [json!({"accessToken":"access-fixture","refreshToken":"revoked-fixture","expiresAt":expiry}).to_string()]).unwrap();
    for _ in 0..2 {
        let reply = rpc(
            &app,
            "testRemoteProviderProfile",
            json!({"profileId":"subscription"}),
        );
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("sign in"));
        assert!(!reply.to_string().contains("fixture"));
    }
    assert_eq!(
        profile(&db, "subscription").unwrap().credential_status,
        "expired"
    );
    worker.join().unwrap();
}

#[test]
fn concurrent_processes_refresh_a_rotating_token_once() {
    use std::process::{Command, Stdio};

    const ROOT: &str = "TYPOLOGUE_TEST_ROTATING_REFRESH_STUDY";
    const CLIENT: &str = "TYPOLOGUE_TEST_ROTATING_REFRESH_CLIENT";
    if let (Some(root), Some(client)) = (std::env::var_os(ROOT), std::env::var_os(CLIENT)) {
        let root = PathBuf::from(root);
        let db = crate::remote_llm::open_database(&root.join("study.sqlite3")).unwrap();
        let profile = profile(&db, "subscription").unwrap();
        fs::write(root.join(client), []).unwrap();
        assert_eq!(oauth::credential(&db, &profile).unwrap(), "rotated-access");
        return;
    }

    let (data, app) = Data::open();
    let second_ready = data.0.join("client-two");
    let (began, requested) = std::sync::mpsc::sync_channel(1);
    let (base, worker) = mock::serve(1, move |req| {
        assert_eq!(req.target, "/token");
        assert!(req.body.contains("refresh_token=single-use"));
        began.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !second_ready.exists() {
            assert!(Instant::now() < deadline, "second process did not start");
            thread::sleep(Duration::from_millis(10));
        }
        thread::sleep(Duration::from_millis(100));
        (
            200,
            json!({"access_token":"rotated-access","refresh_token":"next-use","expires_in":3600}),
        )
    });
    oauth_profile(&app, &base, "pkce_loopback");
    connection(&app).unwrap().execute(
        "INSERT INTO remote_provider_credentials VALUES ('subscription','oauth_tokens',?1,unixepoch())",
        [json!({"accessToken":"old-access","refreshToken":"single-use","expiresAt":1}).to_string()]
    ).unwrap();
    let spawn = |client| {
        Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "remote_llm::wire::tests::concurrent_processes_refresh_a_rotating_token_once",
            ])
            .env(ROOT, &data.0)
            .env(CLIENT, client)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let first = spawn("client-one");
    requested.recv_timeout(Duration::from_secs(10)).unwrap();
    let second = spawn("client-two");
    for child in [first, second] {
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    worker.join().unwrap();
}

#[test]
fn stale_sign_out_cannot_clear_a_reconfigured_api_key_hint() {
    let (_data, app) = Data::open();
    oauth_profile(&app, "http://127.0.0.1:9081", "pkce_loopback");
    let mut db = connection(&app).unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    tx.execute("UPDATE remote_provider_profiles SET auth_mode='api_key',credential_hint='sk-...1234' WHERE id='subscription'", []).unwrap();
    tx.execute("INSERT INTO remote_provider_credentials VALUES ('subscription','api_key','sk-fixture-1234',unixepoch())", []).unwrap();
    thread::scope(|scope| {
        let (started, ready) = std::sync::mpsc::sync_channel(1);
        let app = &app;
        let sign_out = scope.spawn(move || {
            started.send(()).unwrap();
            oauth::sign_out(app, "subscription")
        });
        ready.recv().unwrap();
        thread::sleep(Duration::from_millis(100));
        tx.commit().unwrap();
        assert_eq!(
            sign_out.join().unwrap().unwrap_err().code,
            "invalid_request"
        );
    });
    let p = profile(&db, "subscription").unwrap();
    assert_eq!(p.credential_status, "configured");
    assert_eq!(p.credential_hint.as_deref(), Some("sk-...1234"));
}
