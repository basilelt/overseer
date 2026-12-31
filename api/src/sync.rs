use crate::serve::{closing, Slot};
use crate::util::sha256;
use crate::{bearer, fail, lock, App, Out, Policy, MAX_LINES, MAX_LINE_BYTES, UNDELIVERED};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::mpsc;

use crate::wire::*;

const MAX_MESSAGE_BYTES: usize = 16 << 20;

pub async fn upgrade(
    State(app): State<Arc<App>>,
    Path(station): Path<String>,
    h: HeaderMap,
    slot: Option<Extension<Arc<Slot>>>,
    ws: WebSocketUpgrade,
) -> Response {
    match bearer(&h).map(sha256) {
        Some(hash) if app.station_token_ok(&station, &hash) => {
            if slot.is_some_and(|Extension(s)| !s.admit()) {
                return closing();
            }
            ws.max_message_size(MAX_MESSAGE_BYTES)
                .max_frame_size(MAX_MESSAGE_BYTES)
                .on_upgrade(move |s| session(app, station, hash, s))
                .into_response()
        }
        _ => fail(StatusCode::UNAUTHORIZED, "unknown or revoked station token").into_response(),
    }
}

async fn session(app: Arc<App>, station: String, hash: String, mut ws: WebSocket) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let Some(generation) = app.attach(&station, &hash, tx) else {
        let _ = ws.send(Message::Close(None)).await;
        return;
    };
    'conn: loop {
        tokio::select! {
            m = ws.recv() => match m {
                Some(Ok(Message::Text(t))) => {
                    let Some(out) = app.frame(&station, &hash, t.as_str()) else {
                        let _ = ws.send(Message::Close(None)).await;
                        break;
                    };
                    for f in out {
                        if ws.send(Message::Text(f.into())).await.is_err() {
                            break 'conn;
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            o = rx.recv() => match o {
                Some(Out::Frame(f)) => {
                    if ws.send(Message::Text(f.into())).await.is_err() {
                        break;
                    }
                }
                Some(Out::Close) | None => {
                    let _ = ws.send(Message::Close(None)).await;
                    break;
                }
            },
        }
    }
    app.detach(&station, generation);
}

fn owner_notice(db: &Connection, station: &str, hello: &Value) -> Option<String> {
    let ask = |name: &str| {
        format!("ask the api admin for PATCH /v1/stations/{station} {{\"owner\": {name:?}}}")
    };
    let user = "<api user name>";
    match (App::station_owner(db, station), hello["owner"].as_str()) {
        (None, mine) => Some(format!(
            "station {station} has no owner on this api, so its lines are listed under \"unknown\" and it gets no lines of other stations: {}",
            ask(mine.filter(|m| App::is_user(db, m)).unwrap_or(user))
        )),
        (Some(o), Some(mine)) if o != mine => {
            let fix = if App::is_user(db, &o) {
                format!("set \"owner\": {o:?} in config.json")
            } else if App::is_user(db, mine) {
                ask(mine)
            } else {
                format!("set \"owner\": {user:?} in config.json, and {}", ask(user))
            };
            Some(format!(
                "the owner of station {station} is {o:?} on this api but {mine:?} here: {fix}"
            ))
        }
        _ => None,
    }
}

impl App {
    fn frame(&self, station: &str, hash: &str, text: &str) -> Option<Vec<String>> {
        let db = self.db();
        if !App::token_current(&db, station, hash) {
            return None;
        }
        Some(self.apply_frame(&db, station, text))
    }

    fn set_policy(&self, station: &str, frame: &Value) {
        if let Some(c) = lock(&self.conns).get_mut(station) {
            c.policy = Policy::of(frame);
        }
    }

    fn apply_frame(&self, db: &Connection, station: &str, text: &str) -> Vec<String> {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return vec![];
        };
        let now = self.now();
        let Ok((last, online)) = db.query_row(
            "SELECT last_seq, online FROM stations WHERE id = ?1",
            [station],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
        ) else {
            return vec![];
        };
        let _ = db.execute(
            "UPDATE stations SET last_seen_ms = ?2, online = 1 WHERE id = ?1",
            params![station, now],
        );
        if !online {
            self.emit(
                db,
                "station.online",
                json!({ "stationId": station, "lastSeenAt": crate::rfc3339(now) }),
            );
        }
        let ack_noting = |seq: i64, resync: bool, notice: Option<String>| {
            let mut v = json!({ "kind": FRAME_ACK, "seq": seq, FRAME_RESYNC: resync });
            if let Some(n) = notice {
                v["notice"] = json!(n);
            }
            v.to_string()
        };
        let ack = |seq: i64, resync: bool| ack_noting(seq, resync, None);
        match v["kind"].as_str() {
            Some(FRAME_HELLO) => {
                self.set_policy(station, &v);
                self.expire(db, station);
                let theirs = v["lastAckedSeq"].as_i64().unwrap_or(0);
                let mut hello_ack = json!({
                    "kind": FRAME_ACK, "seq": last, FRAME_RESYNC: last == 0 || theirs > last,
                    RESULT_ACKS: true,
                });
                let mark = db.query_row(
                    "SELECT mark FROM station_marks WHERE station_id = ?1 AND seq = ?2",
                    params![station, last],
                    |r| r.get::<_, i64>(0),
                );
                if let Ok(mark) = mark {
                    hello_ack[MARK] = json!(mark);
                }
                if let Some(n) = owner_notice(db, station, &v) {
                    hello_ack["notice"] = json!(n);
                }
                let mut out = vec![hello_ack.to_string()];
                out.extend(
                    lock(&self.inflight)
                        .values()
                        .filter(|(s, _)| s == station)
                        .map(|(_, f)| f.clone()),
                );
                out
            }
            Some(FRAME_SNAPSHOT) => match v["seq"].as_i64().filter(|s| *s >= 1) {
                Some(seq) => {
                    if let Some(notice) =
                        self.apply(db, station, (seq, &v[MARK]), &v["lines"], &Value::Null)
                    {
                        vec![ack_noting(seq, false, notice)]
                    } else {
                        let out = vec![ack(last, true)];
                        self.kick(station);
                        out
                    }
                }
                None => vec![],
            },
            Some(FRAME_DELTA) => match v["seq"].as_i64() {
                Some(seq) if seq <= last => vec![ack(last, false)],
                Some(seq) if seq == last + 1 => {
                    if let Some(notice) =
                        self.apply(db, station, (seq, &v[MARK]), &v["upsert"], &v["remove"])
                    {
                        vec![ack_noting(seq, false, notice)]
                    } else {
                        vec![ack(last, true)]
                    }
                }
                Some(_) => vec![ack(last, true)],
                None => vec![],
            },
            Some(FRAME_HEARTBEAT) => {
                self.set_policy(station, &v);
                let _ = db.execute(
                    "UPDATE stations SET active_count = ?2, mem_used = ?3, mem_total = ?4 WHERE id = ?1",
                    params![
                        station,
                        v["activeCount"].as_i64(),
                        v["memUsedBytes"].as_i64(),
                        v["memTotalBytes"].as_i64()
                    ],
                );
                vec![self.stations_frame(db, station)]
            }
            Some(FRAME_COMMAND_RESULT) => match self.complete(db, station, &v["command"]) {
                Ok(()) if v["ack"] == true => vec![json!({
                    "kind": FRAME_COMMAND_SAVED, "id": v["command"]["id"],
                })
                .to_string()],
                Ok(()) => vec![],
                Err(e) => {
                    crate::serve::log(&format!(
                        "cannot save the result of command {} from {station}: {e}",
                        v["command"]["id"]
                    ));
                    vec![]
                }
            },
            _ => vec![],
        }
    }

    fn stations_frame(&self, db: &Connection, station: &str) -> String {
        let mut by: Vec<(String, Option<i64>, Vec<Value>)> = db
            .prepare("SELECT id, last_seen_ms FROM stations WHERE id != ?1 AND revoked_at IS NULL ORDER BY id")
            .and_then(|mut s| {
                s.query_map([station], |r| Ok((r.get(0)?, r.get(1)?, vec![])))?
                    .collect()
            })
            .unwrap_or_default();
        let owner = App::station_owner(db, station);
        let lines: Vec<(String, String)> = db
            .prepare(
                "SELECT station_id, body FROM lines
                 WHERE owner = ?2 AND station_id != ?1 AND state != 'hung-up'",
            )
            .and_then(|mut s| {
                s.query_map(params![station, owner], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect()
            })
            .unwrap_or_default();
        for (sid, body) in lines {
            if let (Some(e), Ok(l)) = (
                by.iter_mut().find(|e| e.0 == sid),
                serde_json::from_str::<Value>(&body),
            ) {
                e.2.push(l);
            }
        }
        let stations: Vec<Value> = by
            .into_iter()
            .map(|(id, seen, lines)| {
                let mut v = json!({ "stationId": id, "lines": lines });
                if let Some(ms) = seen {
                    v["lastSeenAt"] = json!(crate::rfc3339(ms));
                }
                v
            })
            .collect();
        json!({ "kind": FRAME_STATIONS, "owner": owner, "stations": stations }).to_string()
    }

    fn apply(
        &self,
        db: &Connection,
        station: &str,
        (seq, mark): (i64, &Value),
        upsert: &Value,
        remove: &Value,
    ) -> Option<Option<String>> {
        let run = || -> rusqlite::Result<usize> {
            let tx = db.unchecked_transaction()?;
            let mut source = App::source(&tx, station)?;
            let mut skipped = 0;
            for l in upsert.as_array().into_iter().flatten() {
                if !self.upsert_line(&tx, &mut source, l)? {
                    skipped += 1;
                }
            }
            for id in remove
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                tx.execute(
                    "DELETE FROM lines WHERE id = ?1 AND station_id = ?2",
                    params![id, station],
                )?;
            }
            tx.execute(
                "UPDATE stations SET last_seq = ?2 WHERE id = ?1",
                params![station, seq],
            )?;
            match mark.as_i64() {
                Some(mark) => tx.execute(
                    "INSERT OR REPLACE INTO station_marks (station_id, seq, mark) VALUES (?1, ?2, ?3)",
                    params![station, seq, mark],
                )?,
                None => tx.execute("DELETE FROM station_marks WHERE station_id = ?1", [station])?,
            };
            tx.commit()?;
            Ok(skipped)
        };
        match run() {
            Ok(0) => Some(None),
            Ok(n) => {
                eprintln!("overseer-api: {station} sent {n} invalid lines, skipped");
                Some(Some(format!(
                    "the api skipped {n} lines: invalid, over {MAX_LINE_BYTES} bytes, or past {MAX_LINES} lines for this station"
                )))
            }
            Err(e) => {
                eprintln!("overseer-api: cannot apply seq {seq} from {station}: {e}");
                None
            }
        }
    }

    fn complete(&self, db: &Connection, station: &str, c: &Value) -> rusqlite::Result<()> {
        let (Some(id), Some(status)) = (c["id"].as_str(), c["status"].as_str()) else {
            return Ok(());
        };
        if status != STATUS_DELIVERED && !STATUS_TERMINAL.contains(&status) {
            return Ok(());
        }
        let found = db.query_row(
            "SELECT station_id, body, status FROM commands WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        );
        let Some((owner, body, stored)) = found.optional()? else {
            return Ok(());
        };
        if owner != station {
            return Ok(());
        }
        let Ok(mut cmd) = serde_json::from_str::<Value>(&body) else {
            return Ok(());
        };
        if stored == UNDELIVERED {
            if let Some(m) = cmd.as_object_mut() {
                m.remove("reason");
                m.remove("completedAt");
            }
            cmd["status"] = json!(STATUS_PENDING);
        }
        let old = cmd["status"].as_str().unwrap_or_default();
        if STATUS_TERMINAL.contains(&old) || old == status {
            lock(&self.inflight).remove(id);
            return Ok(());
        }
        cmd["status"] = json!(status);
        if let Some(r) = c["reason"].as_str() {
            cmd["reason"] = json!(r);
        }
        if STATUS_TERMINAL.contains(&status) {
            cmd["completedAt"] = c["completedAt"]
                .as_str()
                .map(|s| json!(s))
                .unwrap_or_else(|| json!(crate::rfc3339(self.now())));
        }
        let tx = db.unchecked_transaction()?;
        tx.execute(
            "UPDATE commands SET status = ?2, body = ?3 WHERE id = ?1",
            params![id, status, cmd.to_string()],
        )?;
        let event = if STATUS_TERMINAL.contains(&status) {
            Some(self.record(&tx, "command.completed", cmd)?)
        } else {
            None
        };
        tx.commit()?;
        lock(&self.inflight).remove(id);
        if let Some(ev) = event {
            self.announce(ev);
        }
        Ok(())
    }
}
