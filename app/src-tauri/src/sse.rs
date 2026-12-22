use crate::http;
use crate::transport::DaemonConn;
use tokio::io::{AsyncWriteExt, BufReader};

pub async fn stream(
    conn: &DaemonConn,
    last: Option<String>,
    parser: &mut SseParser,
    mut on: impl FnMut(serde_json::Value),
) -> bool {
    let Ok(io) = conn.open().await else {
        return false;
    };
    let mut r = BufReader::new(io);
    let mut headers = vec![("Accept", "text/event-stream")];
    if let Some(id) = last.as_deref() {
        headers.push(("Last-Event-ID", id));
    }
    let req = http::encode_request("GET", &conn.path("/v1/events"), &headers, None);
    if r.get_mut().write_all(&req).await.is_err() {
        return false;
    }
    let Ok(head) = http::read_head(&mut r).await else {
        return false;
    };
    if head.status != 200 {
        return false;
    }
    let mut got = false;
    let _ = http::stream_body(&mut r, &head, |chunk| {
        got = true;
        for ev in parser.push(chunk) {
            if let Some(v) = to_envelope(&ev) {
                on(v);
            }
        }
    })
    .await;
    got
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SseEvent {
    pub id: Option<String>,
    pub event: String,
    pub data: String,
}

#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    id: Option<String>,
    event: String,
    data: Vec<String>,
    pub last_id: Option<String>,
}

impl SseParser {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let raw: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(ev) = self.line(line) {
                out.push(ev);
            }
        }
        out
    }

    fn line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            if self.data.is_empty() {
                self.event.clear();
                return None;
            }
            let ev = SseEvent {
                id: self.id.take(),
                event: std::mem::take(&mut self.event),
                data: std::mem::take(&mut self.data).join("\n"),
            };
            if ev.id.is_some() {
                self.last_id.clone_from(&ev.id);
            }
            return Some(ev);
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "data" => self.data.push(value.to_string()),
            "event" => self.event = value.to_string(),
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            _ => {}
        }
        None
    }
}

pub fn to_envelope(ev: &SseEvent) -> Option<serde_json::Value> {
    let mut v: serde_json::Value = serde_json::from_str(&ev.data).ok()?;
    let obj = v.as_object_mut()?;
    if !obj.contains_key("type") && !ev.event.is_empty() {
        obj.insert("type".into(), ev.event.clone().into());
    }
    if let (false, Some(id)) = (obj.contains_key("id"), &ev.id) {
        obj.insert("id".into(), id.clone().into());
    }
    Some(v)
}

// Same reason as ws::output_frames: JSON of 8 KiB or more reaches the webview through an async
// fetch that can stall the ordered channel. Events are objects; a bigger one goes as
// `[text, last]` pieces that stay on the eval path and the app joins before parsing.
pub const EVAL_JSON_MAX: usize = 8192;
pub const EVENT_PIECE: usize = 4000;

pub fn event_frames(v: &serde_json::Value) -> Vec<String> {
    let text = v.to_string();
    if text.len() < EVAL_JSON_MAX {
        return vec![text];
    }
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let mut end = rest.len().min(EVENT_PIECE);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        out.push(serde_json::json!([piece, tail.is_empty()]).to_string());
        rest = tail;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joined(frames: &[String]) -> serde_json::Value {
        let mut text = String::new();
        for (i, f) in frames.iter().enumerate() {
            assert!(
                f.len() < EVAL_JSON_MAX,
                "{} bytes would go through fetch",
                f.len()
            );
            let v: serde_json::Value = serde_json::from_str(f).unwrap();
            if frames.len() == 1 {
                return v;
            }
            text.push_str(v[0].as_str().unwrap());
            assert_eq!(v[1].as_bool(), Some(i == frames.len() - 1));
        }
        serde_json::from_str(&text).unwrap()
    }

    #[test]
    fn a_small_event_goes_whole() {
        let v = serde_json::json!({"type": "line.updated", "id": "7"});
        let frames = event_frames(&v);
        assert_eq!(frames, [v.to_string()]);
    }

    #[test]
    fn a_big_event_goes_in_pieces_that_stay_on_the_eval_path() {
        let quotes = "\"\\".repeat(5000);
        let accents = "é漢🦀".repeat(3000);
        let v = serde_json::json!({"type": "lines", "a": quotes, "b": accents, "c": "x".repeat(EVAL_JSON_MAX)});
        let frames = event_frames(&v);
        assert!(frames.len() > 1);
        assert_eq!(joined(&frames), v);
    }

    #[test]
    fn an_event_just_under_the_limit_goes_whole() {
        let pad = EVAL_JSON_MAX - serde_json::json!({"p": ""}).to_string().len() - 1;
        let v = serde_json::json!({"p": "y".repeat(pad)});
        assert_eq!(v.to_string().len(), EVAL_JSON_MAX - 1);
        assert_eq!(event_frames(&v).len(), 1);
        let v = serde_json::json!({"p": "y".repeat(pad + 1)});
        assert!(event_frames(&v).len() > 1);
        assert_eq!(joined(&event_frames(&v)), v);
    }

    #[test]
    fn parses_events_comments_and_multiline_data() {
        let mut p = SseParser::default();
        let evs = p.push(b": ping\n\nid: 7\nevent: line.updated\ndata: {\"a\":\ndata: 1}\n\n");
        assert_eq!(
            evs,
            vec![SseEvent {
                id: Some("7".into()),
                event: "line.updated".into(),
                data: "{\"a\":\n1}".into()
            }]
        );
        assert_eq!(p.last_id.as_deref(), Some("7"));
    }

    #[test]
    fn handles_partial_chunks_and_crlf() {
        let mut p = SseParser::default();
        assert!(p.push(b"id: 1\r\nevent: task.cre").is_empty());
        assert!(p.push(b"ated\r\ndata:{}").is_empty());
        let evs = p.push(b"\r\n\r\n");
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].event, "task.created");
        assert_eq!(evs[0].data, "{}");
    }

    #[test]
    fn event_without_data_is_dropped() {
        let mut p = SseParser::default();
        assert!(p.push(b"event: x\n\n").is_empty());
        assert_eq!(p.push(b"data: 1\n\n")[0].event, "");
    }

    #[test]
    fn envelope_fills_type_and_id() {
        let ev = SseEvent {
            id: Some("3".into()),
            event: "term.created".into(),
            data: r#"{"data":{"id":"t"}}"#.into(),
        };
        let v = to_envelope(&ev).unwrap();
        assert_eq!(v["type"], "term.created");
        assert_eq!(v["id"], "3");
        let full = SseEvent {
            id: Some("4".into()),
            event: "x".into(),
            data: r#"{"id":"9","type":"line.created","at":"t","data":{}}"#.into(),
        };
        assert_eq!(to_envelope(&full).unwrap()["type"], "line.created");
        assert!(to_envelope(&SseEvent {
            data: "not json".into(),
            ..Default::default()
        })
        .is_none());
    }
}
