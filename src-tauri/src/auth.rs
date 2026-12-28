use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rand::RngCore;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::error::Error as StdError;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

const KEYRING_SERVICE: &str = "net.rustwatch.desktop";
const DEFAULT_BASE_URL: &str = "https://rustwatch.net";

pub fn base_url() -> &'static str {
    static BASE_URL: OnceLock<String> = OnceLock::new();
    BASE_URL
        .get_or_init(|| {
            std::env::var("RUSTWATCH_BASE_URL")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
                .trim_end_matches('/')
                .to_string()
        })
        .as_str()
}

/// Scope the keyring slot to the configured server origin so switching
/// `RUSTWATCH_BASE_URL` (for local development or staging) never submits a
/// production credential to another server.
fn keyring_user() -> String {
    let raw = base_url();
    let origin = Url::parse(raw)
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_else(|_| raw.to_string());
    format!("refresh-credential:{origin}")
}

pub fn device_label() -> String {
    let raw = hostname::get()
        .ok()
        .and_then(|s| s.into_string().ok())
        .unwrap_or_else(|| "RustWatch Desktop".to_string());
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '\''))
        .take(64)
        .collect();
    let trimmed = cleaned.trim();
    if !trimmed.chars().next().is_some_and(char::is_alphanumeric) {
        "RustWatch Desktop".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn load_saved_credential() -> Option<String> {
    let user = keyring_user();
    let entry = keyring::Entry::new(KEYRING_SERVICE, &user).ok()?;
    entry.get_password().ok().filter(|s| s.starts_with("rwd_"))
}

fn save_credential(credential: &str) -> Result<(), String> {
    let user = keyring_user();
    let entry = keyring::Entry::new(KEYRING_SERVICE, &user)
        .map_err(|e| format!("OS keyring unavailable: {e}"))?;
    entry
        .set_password(credential)
        .map_err(|e| format!("Could not store credential in OS keyring: {e}"))
}

pub async fn save_credential_async(credential: String) -> Result<(), String> {
    tokio::task::spawn_blocking(move || save_credential(&credential))
        .await
        .map_err(|e| format!("Keyring task failed: {e}"))?
}

fn clear_saved_credential() {
    let user = keyring_user();
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, &user) {
        let _ = entry.delete_credential();
    }
}

pub async fn clear_saved_credential_async() {
    let _ = tokio::task::spawn_blocking(clear_saved_credential).await;
}

#[derive(Debug, Clone)]
pub struct AccessToken {
    pub token: String,
    pub expires_at: Instant,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeResponse {
    credential: String,
    access_token: String,
    expires_in: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshResponse {
    access_token: String,
    expires_in: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExchangeBody<'a> {
    code: &'a str,
    code_verifier: &'a str,
    redirect_uri: &'a str,
    label: &'a str,
}

#[derive(Debug, Serialize)]
struct CredentialBody<'a> {
    credential: &'a str,
}

fn random_base64url(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(&buf)
}

fn s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn format_request_error(err: &reqwest::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur: Option<&(dyn StdError + 'static)> = err.source();
    while let Some(src) = cur {
        let s = src.to_string();
        if !parts.last().is_some_and(|p| p == &s) {
            parts.push(s);
        }
        cur = src.source();
    }
    parts.join(": ")
}

/// Runs the RFC 8252 loopback PKCE S256 sign-in flow:
/// binds `127.0.0.1:0`, opens the user's system browser to `/desktop-auth`,
/// waits for the single-use callback code, validates `state`, and exchanges
/// for an `rwd_` credential + first 10-minute access JWT.
pub async fn run_pkce_sign_in<F>(
    client: &Client,
    mut cancel_rx: tokio::sync::watch::Receiver<bool>,
    open_browser: F,
) -> Result<(String, AccessToken), String>
where
    F: FnOnce(&str) -> Result<(), String>,
{
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("Failed to bind local callback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to inspect local port: {e}"))?
        .port();

    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let verifier = random_base64url(48);
    let challenge = s256_challenge(&verifier);
    let state = random_base64url(24);
    let label = device_label();

    let mut auth_url = Url::parse(&format!("{}/desktop-auth", base_url()))
        .map_err(|e| format!("Invalid RUSTWATCH_BASE_URL: {e}"))?;
    auth_url
        .query_pairs_mut()
        .append_pair("code_challenge", &challenge)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("state", &state)
        .append_pair("label", &label);

    open_browser(auth_url.as_str())?;

    let code = tokio::select! {
        res = tokio::time::timeout(Duration::from_secs(300), wait_for_callback(listener, &state)) => {
            res.map_err(|_| "Sign-in timed out waiting for browser approval.".to_string())??
        }
        _ = cancel_rx.changed() => {
            return Err("Sign-in cancelled.".to_string());
        }
    };

    let res = client
        .post(format!("{}/api/desktop/v1/auth/exchange", base_url()))
        .json(&ExchangeBody {
            code: &code,
            code_verifier: &verifier,
            redirect_uri: &redirect_uri,
            label: &label,
        })
        .send()
        .await
        .map_err(|e| format!("Token exchange request failed: {}", format_request_error(&e)))?;

    if !res.status().is_success() {
        return Err(format!("Sign-in exchange refused ({})", res.status()));
    }

    let body: ExchangeResponse = res
        .json()
        .await
        .map_err(|e| format!("Invalid exchange response: {e}"))?;

    let access = AccessToken {
        token: body.access_token,
        expires_at: Instant::now() + Duration::from_secs(body.expires_in.saturating_sub(30)),
    };
    Ok((body.credential, access))
}

async fn wait_for_callback(listener: TcpListener, expected_state: &str) -> Result<String, String> {
    loop {
        let (mut socket, _) = listener
            .accept()
            .await
            .map_err(|e| format!("Callback accept failed: {e}"))?;

        let mut buf = [0u8; 4096];
        let n = match socket.read(&mut buf).await {
            Ok(0) => continue, // Speculative browser preconnect closed without sending data.
            Ok(n) => n,
            Err(_) => continue,
        };
        let req = String::from_utf8_lossy(&buf[..n]);
        let first_line = req.lines().next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");

        // Ignore unrelated browser probes (e.g. /favicon.ico) and keep waiting for /callback.
        let url = match Url::parse(&format!("http://127.0.0.1{target}")) {
            Ok(u) if method == "GET" && u.path() == "/callback" => u,
            _ => {
                let not_found =
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = socket.write_all(not_found.as_bytes()).await;
                let _ = socket.shutdown().await;
                continue;
            }
        };
        let parsed_result: Result<String, String> = (|| {
            let mut code: Option<String> = None;
            let mut returned_state: Option<String> = None;
            let mut error: Option<String> = None;
            for (k, v) in url.query_pairs() {
                match k.as_ref() {
                    "code" => code = Some(v.into_owned()),
                    "state" => returned_state = Some(v.into_owned()),
                    "error" => error = Some(v.into_owned()),
                    _ => {}
                }
            }
            if returned_state.as_deref() != Some(expected_state) {
                return Err("Callback state mismatch".to_string());
            }
            if let Some(err) = error {
                return Err(format!("Sign-in cancelled ({err})"));
            }
            code.ok_or_else(|| "Callback missing authorization code".to_string())
        })();

        let (status_line, html) = match &parsed_result {
            Ok(_) => (
                "HTTP/1.1 200 OK",
                "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:32px'><h2>Signed in to RustWatch Desktop</h2><p>You can close this tab and return to the app.</p></body></html>",
            ),
            Err(msg) => (
                "HTTP/1.1 400 Bad Request",
                if msg.contains("cancelled") {
                    "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:32px'><h2>Sign-in cancelled</h2><p>You can close this tab.</p></body></html>"
                } else {
                    "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:32px'><h2>Sign-in failed</h2><p>Please try again from RustWatch Desktop.</p></body></html>"
                },
            ),
        };
        let response = format!(
            "{status_line}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{html}",
            html.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
        return parsed_result;
    }
}

pub enum RefreshError {
    Revoked,
    Transient(String),
}

pub async fn refresh_access_token(
    client: &Client,
    credential: &str,
) -> Result<AccessToken, RefreshError> {
    let res = client
        .post(format!("{}/api/desktop/v1/auth/refresh", base_url()))
        .json(&CredentialBody { credential })
        .send()
        .await
        .map_err(|e| RefreshError::Transient(format!("Refresh failed: {}", format_request_error(&e))))?;

    // A 403 is a ban that may be lifted or an edge refusal, not a revoked credential.
    if res.status().as_u16() == 401 {
        return Err(RefreshError::Revoked);
    }
    if !res.status().is_success() {
        return Err(RefreshError::Transient(format!("HTTP {}", res.status())));
    }
    let body: RefreshResponse = res
        .json()
        .await
        .map_err(|e| RefreshError::Transient(format!("Bad refresh JSON: {e}")))?;
    Ok(AccessToken {
        token: body.access_token,
        expires_at: Instant::now() + Duration::from_secs(body.expires_in.saturating_sub(30)),
    })
}

pub async fn sign_out_remote(client: &Client, credential: &str) {
    let _ = client
        .post(format!("{}/api/desktop/v1/auth/sign-out", base_url()))
        .json(&CredentialBody { credential })
        .send()
        .await;
}
