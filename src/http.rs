use serde_json::{json, Value};
use std::io::Write;

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub fn q<'a>(r: &'a Request, k: &str) -> Option<&'a str> {
    r.query
        .iter()
        .find(|(a, _)| a == k)
        .map(|(_, v)| v.as_str())
}

pub fn header<'a>(r: &'a Request, k: &str) -> Option<&'a str> {
    r.headers
        .iter()
        .find(|(a, _)| a == k)
        .map(|(_, v)| v.as_str())
}

impl Request {
    pub fn param(&self, k: &str) -> Option<String> {
        q(self, k).map(crate::util::percent_decode)
    }

    pub fn is_true(&self, k: &str) -> bool {
        q(self, k) == Some("true")
    }

    pub fn is_one(&self, k: &str) -> bool {
        q(self, k) == Some("1")
    }

    pub fn not_false(&self, k: &str) -> bool {
        q(self, k) != Some("false")
    }
}

pub fn dry_run(r: &Request) -> bool {
    r.not_false("dryRun")
}

pub(crate) fn err(code: u16, msg: impl Into<String>) -> (u16, Value) {
    (code, json!({ "error": msg.into() }))
}

pub(crate) fn res(code: u16, r: Result<Value, (u16, String)>) -> (u16, Value) {
    r.map(|v| (code, v)).unwrap_or_else(|(c, e)| err(c, e))
}

pub type Res<T> = Result<T, (u16, String)>;

pub(crate) fn bad(m: impl Into<String>) -> (u16, String) {
    (400, m.into())
}

pub(crate) fn conflict(m: impl Into<String>) -> (u16, String) {
    (409, m.into())
}

pub(crate) const SSE_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\nretry: 2000\n\n";

/// `replay` is how many bytes of history come before the live output of a terminal.
pub(crate) fn switching_protocols(accept: &str, replay: usize) -> String {
    format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\nX-Overseer-Replay: {replay}\r\n\r\n")
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Content",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        507 => "Insufficient Storage",
        _ => "Internal Server Error",
    }
}

const ONE_WRITE: usize = 16 << 10;

pub fn respond_raw(s: &mut (impl Write + ?Sized), code: u16, ctype: &str, body: &[u8]) {
    write_response(s, code, ctype, "", body)
}

pub(crate) fn write_response(
    s: &mut (impl Write + ?Sized),
    code: u16,
    ctype: &str,
    extra: &str,
    body: &[u8],
) {
    let mut out = format!(
        "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{extra}Connection: close\r\n\r\n",
        reason(code),
        body.len()
    )
    .into_bytes();
    if body.len() <= ONE_WRITE {
        out.extend_from_slice(body);
        let _ = s.write_all(&out);
    } else if s.write_all(&out).is_ok() {
        let _ = s.write_all(body);
    }
}

pub(crate) fn respond_err(s: &mut (impl Write + ?Sized), code: u16, msg: &str) {
    respond(s, code, &json!({ "error": msg }));
}

pub(crate) fn respond(s: &mut (impl Write + ?Sized), code: u16, v: &Value) {
    respond_raw(
        s,
        code,
        "application/json",
        &serde_json::to_vec(v).unwrap_or_default(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Writes(Vec<Vec<u8>>);

    impl Write for Writes {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.push(b.to_vec());
            Ok(b.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_small_reply_is_one_write_and_a_large_body_is_not_copied() {
        for (len, writes) in [(0, 1), (ONE_WRITE, 1), (ONE_WRITE + 1, 2)] {
            let body = vec![b'x'; len];
            let mut w = Writes(vec![]);
            respond_raw(&mut w, 503, "text/plain", &body);
            assert_eq!(w.0.len(), writes, "{len}");
            let sent = w.0.concat();
            let head = format!("HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n");
            assert_eq!(sent, [head.as_bytes(), &body].concat());
        }
    }

    #[test]
    fn error_shortcuts_and_stream_heads_keep_their_bytes() {
        assert_eq!(bad("x"), (400, "x".to_string()));
        assert_eq!(conflict("y"), (409, "y".to_string()));
        assert_eq!(res(201, Ok(json!(1))), (201, json!(1)));
        assert_eq!(res(201, Err(bad("x"))), (400, json!({"error": "x"})));
        assert_eq!(SSE_HEAD, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\nretry: 2000\n\n");
        assert_eq!(switching_protocols("k=", 12), "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: k=\r\nX-Overseer-Replay: 12\r\n\r\n");
    }

    #[test]
    fn query_helpers_keep_one_convention_each() {
        let req = |q: &str| Request {
            method: "GET".into(),
            path: "/".into(),
            query: q
                .split('&')
                .filter_map(|kv| kv.split_once('='))
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            headers: vec![],
            body: vec![],
        };
        let r = req("p=a%2Fb+c&t=true&o=1&f=false&x=yes");
        assert_eq!(r.param("p").as_deref(), Some("a/b c"));
        assert_eq!(r.param("missing"), None);
        assert!(r.is_true("t") && !r.is_true("o") && !r.is_true("missing"));
        assert!(r.is_one("o") && !r.is_one("t") && !r.is_one("missing"));
        assert!(!r.not_false("f") && r.not_false("x") && r.not_false("missing"));
        assert!(dry_run(&req("")) && !dry_run(&req("dryRun=false")));
    }
}
