//! `roko login`, `logout` and `whoami`: the credential the CLI keeps for a
//! roko serve. `whoami`, `logout` and `login --api-key --check` answer a
//! script under `--json` with a JSON document; a login that asks the person
//! (a key at the prompt, or the browser) refuses `--json` (find-595223).

use crate::*;
use roko_cli::cli_output::CommandFailure;

/// `roko login`'s options, as clap parses them.
#[derive(Debug, clap::Args)]
pub(crate) struct LoginArgs {
    /// URL of the roko-serve instance (default: http://localhost:6677).
    #[arg(default_value = "http://localhost:6677")]
    pub(crate) url: String,
    /// Login with an API key instead of browser auth.
    #[arg(long)]
    pub(crate) api_key: bool,
    /// Non-interactive: validate stored credential only.
    #[arg(long, requires = "api_key")]
    pub(crate) check: bool,
    /// URL of the dashboard for browser auth (default: http://localhost:5173).
    #[arg(
        long,
        env = "NUNCHI_DASHBOARD_URL",
        default_value = "http://localhost:5173"
    )]
    pub(crate) dashboard_url: String,
}

pub(crate) async fn cmd_login(args: LoginArgs, json: bool) -> Result<i32> {
    use roko_cli::credentials;
    let LoginArgs {
        url,
        api_key: api_key_mode,
        check,
        dashboard_url,
    } = args;
    let (url, dashboard_url) = (url.as_str(), dashboard_url.as_str());

    let url = url.trim_end_matches('/');

    // Only the check answers without asking the person for anything.
    if json && !check {
        return Err(CommandFailure::json_unsupported("login")
            .with_hint(
                "run it without --json; `roko login --api-key --check --json` checks the \
                 stored key",
            )
            .into());
    }

    if api_key_mode {
        if check {
            // Non-interactive: validate stored credential only.
            match credentials::load_credential()? {
                Some(cred) => match validate_credential(&cred.url, &cred.token).await {
                    Ok(true) => {
                        if json {
                            println!(
                                "{}",
                                serde_json::json!({ "authenticated": true, "server": cred.url })
                            );
                        } else {
                            println!("authenticated to {} (stored credential valid)", cred.url);
                        }
                        return Ok(EXIT_SUCCESS);
                    }
                    Ok(false) => {
                        return Err(CommandFailure::new(format!(
                            "the stored credential for {} is no longer valid",
                            cred.url
                        ))
                        .with_hint(format!(
                            "run `roko login {} --api-key` to store a new one",
                            cred.url
                        ))
                        .with_code("credential_invalid")
                        .into());
                    }
                    Err(e) => return Err(key_check_failed(&cred.url, &e)),
                },
                None => {
                    return Err(CommandFailure::new("no stored credential")
                        .with_hint("run `roko login` to authenticate")
                        .with_code("no_credential")
                        .into());
                }
            }
        }

        // Interactive API key entry.
        if !std::io::stdin().is_terminal() {
            anyhow::bail!(
                "stdin is not a terminal; use --api-key --check for non-interactive mode"
            );
        }

        print!("Enter API key for {url}: ");
        std::io::Write::flush(&mut std::io::stdout())?;

        let key = read_password_from_terminal().unwrap_or_else(|_| {
            let mut buf = String::new();
            let _ = std::io::BufRead::read_line(&mut std::io::stdin().lock(), &mut buf);
            buf
        });
        let key = key.trim().to_string();

        if key.is_empty() {
            anyhow::bail!("empty API key");
        }

        match validate_credential(url, &key).await {
            Ok(true) => {
                let cred = credentials::Credential {
                    url: url.to_string(),
                    token: key,
                    method: "api_key".into(),
                    stored_at: chrono::Utc::now().to_rfc3339(),
                    privy_user_id: None,
                    email: None,
                    wallet_address: None,
                    login_method: None,
                };
                credentials::store_credential(&cred)?;
                println!("authenticated to {url}");
                println!(
                    "credentials stored in {}",
                    credentials::credentials_path().display()
                );
                return Ok(EXIT_SUCCESS);
            }
            Ok(false) => {
                return Err(CommandFailure::new(format!(
                    "invalid API key: roko serve at {url} refused it"
                ))
                .with_hint(format!(
                    "check the key and run `roko login {url} --api-key` again"
                ))
                .with_code("invalid_api_key")
                .into());
            }
            Err(e) => return Err(key_check_failed(url, &e)),
        }
    }

    // Default: browser-based Privy auth flow.
    cmd_login_browser(url, dashboard_url).await
}

/// The failure of a login whose key roko serve, at `url`, could not check:
/// it did not answer, or answered neither yes nor no (exit 2).
fn key_check_failed(url: &str, error: &anyhow::Error) -> anyhow::Error {
    CommandFailure::system(format!(
        "could not check the key with roko serve at {url}: {error:#}"
    ))
    .with_hint("is it running? Start it with `roko serve`")
    .with_code("serve_unreachable")
    .into()
}

/// Browser-based login: start a localhost callback server, open the
/// dashboard's `/cli/auth` page, wait for Privy credentials.
pub(crate) async fn cmd_login_browser(url: &str, dashboard_url: &str) -> Result<i32> {
    use roko_cli::credentials;
    use tokio::sync::oneshot;

    // Callback payload from the dashboard's CliAuth page.
    #[derive(serde::Deserialize)]
    struct CallbackPayload {
        access_token: String,
        privy_user_id: String,
        email: Option<String>,
        wallet_address: Option<String>,
        #[serde(default)]
        login_method: Option<String>,
    }

    let (tx, rx) = oneshot::channel::<CallbackPayload>();
    let tx = std::sync::Arc::new(tokio::sync::Mutex::new(Some(tx)));

    // Build the callback server.
    let tx_for_handler = std::sync::Arc::clone(&tx);
    let app = axum::Router::new()
        .route(
            "/callback",
            axum::routing::options(|| async {
                axum::http::Response::builder()
                    .status(204)
                    .header("Access-Control-Allow-Origin", "*")
                    .header("Access-Control-Allow-Methods", "POST, OPTIONS")
                    .header("Access-Control-Allow-Headers", "Content-Type")
                    .body(axum::body::Body::empty())
                    .expect("invariant: cors preflight response builds")
            }),
        )
        .route(
            "/callback",
            axum::routing::post(move |axum::Json(payload): axum::Json<CallbackPayload>| {
                let tx = std::sync::Arc::clone(&tx_for_handler);
                async move {
                    if let Some(sender) = tx.lock().await.take() {
                        let _ = sender.send(payload);
                    }
                    axum::http::Response::builder()
                        .status(200)
                        .header("Access-Control-Allow-Origin", "*")
                        .body(axum::body::Body::from(r#"{"ok":true}"#))
                        .expect("invariant: callback response builds")
                }
            }),
        );

    // Bind to a random port.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();

    // Spawn the server.
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });

    // Open the browser.
    let dashboard_url = dashboard_url.trim_end_matches('/');
    let auth_url = format!("{dashboard_url}/cli/auth?port={port}");
    println!("Opening browser to authenticate...");
    if webbrowser::open(&auth_url).is_err() {
        println!("Could not open browser automatically.");
        println!("Please open this URL manually:\n  {auth_url}");
    }

    print!("Waiting for login... ");
    std::io::Write::flush(&mut std::io::stdout())?;

    // Wait for the callback with a 5-minute timeout.
    let result = tokio::time::timeout(Duration::from_mins(5), rx).await;
    server_handle.abort();

    match result {
        Ok(Ok(payload)) => {
            println!("done");
            let display_name = payload.email.as_deref().unwrap_or(&payload.privy_user_id);
            println!("\nAuthenticated as {display_name}");

            let cred = credentials::Credential {
                url: url.to_string(),
                token: payload.access_token,
                method: "privy".into(),
                stored_at: chrono::Utc::now().to_rfc3339(),
                privy_user_id: Some(payload.privy_user_id),
                email: payload.email,
                wallet_address: payload.wallet_address,
                login_method: payload.login_method,
            };
            credentials::store_credential(&cred)?;
            println!(
                "Credentials saved to {}",
                credentials::credentials_path().display()
            );
            Ok(EXIT_SUCCESS)
        }
        Ok(Err(_)) => {
            println!("failed");
            anyhow::bail!("callback channel closed unexpectedly");
        }
        Err(_) => {
            println!("timed out");
            anyhow::bail!("no response within 5 minutes; run `roko login` to try again");
        }
    }
}

/// Read a password from the terminal without echoing characters.
///
/// Uses raw terminal mode via crossterm (already a dependency) to suppress
/// echo while the user types. Falls back to plain read on error.
pub(crate) fn read_password_from_terminal() -> Result<String> {
    use roko_cli::inline::RawModeGuard;
    use std::io::Read as _;

    // Guard ensures raw mode is disabled on any exit path (error, bail, panic).
    let _guard = RawModeGuard::enable()?;
    let mut buf = Vec::new();
    let stdin = std::io::stdin();
    let mut handle = stdin.lock();

    loop {
        let mut byte = [0u8; 1];
        handle.read_exact(&mut byte)?;
        match byte[0] {
            b'\n' | b'\r' => break,
            // Backspace / DEL
            0x7f | 0x08 => {
                buf.pop();
            }
            // Ctrl-C
            3 => {
                // Guard will disable raw mode when it drops via bail!
                println!();
                anyhow::bail!("interrupted");
            }
            b => buf.push(b),
        }
    }

    // Explicit drop before printing, so newline renders in cooked mode.
    drop(_guard);
    println!(); // newline after hidden input
    Ok(String::from_utf8_lossy(&buf).to_string())
}

/// Validate an API key against a roko-serve instance.
///
/// Calls `GET {url}/api/health` with the `X-Api-Key` header.
/// Returns `Ok(true)` if the server responds 200, `Ok(false)` if 401/403,
/// and `Err` on connection failure.
pub(crate) async fn validate_credential(url: &str, token: &str) -> Result<bool> {
    let client = reqwest::Client::builder()
        .user_agent("roko-cli/0.1")
        .timeout(Duration::from_secs(10))
        .build()?;

    let resp = client
        .get(format!("{url}/api/health"))
        .header("X-Api-Key", token)
        .send()
        .await?;

    match resp.status().as_u16() {
        200..=299 => Ok(true),
        401 | 403 => Ok(false),
        other => anyhow::bail!("unexpected status {other}"),
    }
}

/// `roko logout`: remove the stored credential, if there is one; under
/// `--json`, `{"removed", "path"}`.
pub(crate) fn cmd_logout(json: bool) -> Result<i32> {
    use roko_cli::credentials;

    let path = credentials::credentials_path();
    let removed = path.exists();
    if removed {
        credentials::clear_credential()?;
    }
    if json {
        println!(
            "{}",
            serde_json::json!({ "removed": removed, "path": path.display().to_string() })
        );
    } else if removed {
        println!("credentials removed from {}", path.display());
    } else {
        println!("no stored credentials found");
    }
    Ok(EXIT_SUCCESS)
}

/// The stored token as `whoami` shows it: its first 8 characters and `...`,
/// or `****` for a shorter one.
fn masked_token(token: &str) -> String {
    if token.len() > 8 {
        format!("{}...", &token[..8])
    } else {
        "****".to_string()
    }
}

/// `roko whoami`: the stored credential, with an API key checked against its
/// roko serve. Not logged in is an answer, not a failure (exit 0); under
/// `--json` it is `{"logged_in": false}`.
pub(crate) async fn cmd_whoami(json: bool) -> Result<i32> {
    use roko_cli::credentials;

    let credential = credentials::load_credential()?;
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&whoami_document(credential.as_ref()).await)?
        );
        return Ok(EXIT_SUCCESS);
    }
    match credential {
        Some(cred) => {
            println!("server:     {}", cred.url);
            println!("method:     {}", cred.method);
            println!("stored at:  {}", cred.stored_at);

            // Show Privy-specific fields.
            if let Some(ref user_id) = cred.privy_user_id {
                println!("user:       {user_id}");
            }
            if let Some(ref email) = cred.email {
                println!("email:      {email}");
            }
            if let Some(ref wallet) = cred.wallet_address {
                println!("wallet:     {wallet}");
            }
            if let Some(ref method) = cred.login_method {
                println!("via:        {method}");
            }

            println!("token:      {}", masked_token(&cred.token));

            // Validate the credential is still good.
            if cred.method == "api_key" {
                print!("status:     ");
                std::io::Write::flush(&mut std::io::stdout())?;
                match validate_credential(&cred.url, &cred.token).await {
                    Ok(true) => println!("valid"),
                    Ok(false) => println!("invalid (server returned 401)"),
                    Err(e) => println!("unreachable ({e})"),
                }
            }
            Ok(EXIT_SUCCESS)
        }
        None => {
            println!("not logged in");
            println!("run `roko login` to authenticate");
            Ok(EXIT_SUCCESS)
        }
    }
}

/// `roko whoami --json`: what the text shows, as one document. `status`
/// (`valid`, `invalid` or `unreachable`, with `status_error`) is there only
/// for an API key, the one kind of credential roko serve checks.
async fn whoami_document(
    credential: Option<&roko_cli::credentials::Credential>,
) -> serde_json::Value {
    let Some(cred) = credential else {
        return serde_json::json!({ "logged_in": false });
    };
    let mut document = serde_json::json!({
        "logged_in": true,
        "server": cred.url,
        "method": cred.method,
        "stored_at": cred.stored_at,
        "user": cred.privy_user_id,
        "email": cred.email,
        "wallet": cred.wallet_address,
        "via": cred.login_method,
        "token": masked_token(&cred.token),
    });
    if cred.method == "api_key" {
        let (status, error) = match validate_credential(&cred.url, &cred.token).await {
            Ok(true) => ("valid", None),
            Ok(false) => ("invalid", None),
            Err(error) => ("unreachable", Some(format!("{error:#}"))),
        };
        document["status"] = status.into();
        if let Some(error) = error {
            document["status_error"] = error.into();
        }
    }
    document
}
