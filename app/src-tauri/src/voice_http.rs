use std::time::Duration;

use base64::Engine;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::Serialize;

use crate::release_http;

const MAX_BODY: usize = 32 << 20;
const MAX_REPLY: usize = 1 << 20;

#[derive(Debug, Serialize, PartialEq)]
pub struct VoiceReply {
    pub status: u16,
    pub body: String,
}

fn valid(url: &str) -> Result<reqwest::Url, String> {
    let u = reqwest::Url::parse(url).map_err(|e| e.to_string())?;
    match u.scheme() {
        "http" | "https" => Ok(u),
        _ => Err("only http and https endpoints are allowed".into()),
    }
}

fn client(timeout: Duration) -> Result<reqwest::Client, String> {
    release_http::builder()
        .user_agent("overseer-voice")
        .timeout(timeout)
        .build()
        .map_err(|e| e.to_string())
}

pub async fn post(
    url: &str,
    content_type: &str,
    key: Option<&str>,
    body_b64: &str,
) -> Result<VoiceReply, String> {
    let url = valid(url)?;
    let body = base64::engine::general_purpose::STANDARD
        .decode(body_b64)
        .map_err(|e| e.to_string())?;
    if body.len() > MAX_BODY {
        return Err("audio is too long to upload".into());
    }
    let mut req = client(Duration::from_secs(60))?
        .post(url)
        .header(CONTENT_TYPE, content_type)
        .body(body);
    if let Some(k) = key.filter(|k| !k.is_empty()) {
        req = req.header(AUTHORIZATION, format!("Bearer {k}"));
    }
    let mut res = req.send().await.map_err(|e| e.without_url().to_string())?;
    let status = res.status().as_u16();
    let mut bytes: Vec<u8> = Vec::new();
    while bytes.len() < MAX_REPLY {
        match res.chunk().await.map_err(|e| e.without_url().to_string())? {
            Some(c) => bytes.extend_from_slice(&c),
            None => break,
        }
    }
    bytes.truncate(MAX_REPLY);
    Ok(VoiceReply {
        status,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    })
}

pub async fn probe(url: &str, ms: u64) -> bool {
    let Ok(u) = valid(url) else { return false };
    if !matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) {
        return false;
    }
    let Ok(c) = client(Duration::from_millis(ms)) else {
        return false;
    };
    c.get(u).send().await.is_ok()
}

#[tauri::command]
pub async fn voice_post(
    url: String,
    content_type: String,
    key: Option<String>,
    body: String,
) -> Result<VoiceReply, String> {
    post(&url, &content_type, key.as_deref(), &body).await
}

#[tauri::command]
pub async fn voice_probe(url: String) -> bool {
    probe(&url, 800).await
}

/// The name of a microphone that does not hear the speakers: only on Linux with PipeWire, other
/// engines cancel the echo themselves.
#[tauri::command]
pub async fn voice_echo_free(window: tauri::WebviewWindow, on: bool) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if on {
            return crate::echo_cancel::start(window.label());
        }
        crate::echo_cancel::stop(window.label());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (window, on);
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release_http::testhttp;

    const B64: &str = "aGk=";

    #[tokio::test]
    async fn posts_the_decoded_body_with_type_and_key() {
        let (base, reqs) = testhttp::serve_once(200, r#"{"text":"hello"}"#).await;
        let r = post(
            &format!("{base}/v1/audio/transcriptions"),
            "multipart/form-data; boundary=x",
            Some("k"),
            B64,
        )
        .await
        .unwrap();
        assert_eq!(
            r,
            VoiceReply {
                status: 200,
                body: r#"{"text":"hello"}"#.into()
            }
        );
        let seen = reqs.await.unwrap();
        assert!(seen.starts_with("post /v1/audio/transcriptions"));
        assert!(seen.contains("content-type: multipart/form-data; boundary=x"));
        assert!(seen.contains("authorization: bearer k"));
        assert!(seen.ends_with("hi"));
    }

    #[tokio::test]
    async fn reports_an_http_error_status_without_failing() {
        let (base, _r) = testhttp::serve_once(503, "down").await;
        let r = post(&base, "audio/wav", None, B64).await.unwrap();
        assert_eq!((r.status, r.body.as_str()), (503, "down"));
    }

    #[tokio::test]
    async fn skips_an_empty_key() {
        let (base, reqs) = testhttp::serve_once(200, "{}").await;
        post(&base, "audio/wav", Some(""), B64).await.unwrap();
        assert!(!reqs.await.unwrap().contains("authorization"));
    }

    #[tokio::test]
    async fn rejects_other_schemes_bad_urls_and_bad_base64() {
        assert!(post("file:///etc/passwd", "a/b", None, B64).await.is_err());
        assert!(post("nope", "a/b", None, B64).await.is_err());
        assert!(post("http://127.0.0.1:1", "a/b", None, "!!").await.is_err());
    }

    #[tokio::test]
    async fn an_unreachable_server_is_an_error() {
        assert!(post("http://127.0.0.1:1/x", "a/b", None, B64)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn probes_only_loopback_servers() {
        let (base, _r) = testhttp::serve_once(200, "{}").await;
        assert!(probe(&base, 800).await);
        assert!(!probe("http://127.0.0.1:1/", 300).await);
        assert!(!probe("http://example.com/", 300).await);
        assert!(!probe("ftp://127.0.0.1/", 300).await);
    }
}
