use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

struct Out(std::io::Stdout);

impl Out {
    fn send(&mut self, v: Value) {
        let _ = writeln!(self.0, "{v}");
        let _ = self.0.flush();
    }

    fn raw(&mut self, s: &str) {
        let _ = writeln!(self.0, "{s}");
        let _ = self.0.flush();
    }
}

struct Stub {
    rx: Receiver<Value>,
    out: Out,
    next: u64,
    cancelled: bool,
    mode: String,
    sid: String,
    queue: Vec<Value>,
    mcp: Value,
}

impl Stub {
    fn pump(&mut self, wait: Duration) -> Option<Value> {
        if !self.queue.is_empty() {
            return Some(self.queue.remove(0));
        }
        self.rx.recv_timeout(wait).ok()
    }

    fn update(&mut self, u: Value) {
        let sid = self.sid.clone();
        self.out.send(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}}));
    }

    fn say(&mut self, t: &str) {
        self.update(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}),
        );
    }

    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = 1000 + self.next;
        self.out
            .send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let Some(m) = self.rx.recv_timeout(Duration::from_secs(20)).ok() else {
                return json!({"error": {"message": "no answer"}});
            };
            if m["id"] == json!(id) && m.get("method").is_none() {
                return m;
            }
            if m["method"] == "session/cancel" {
                self.cancelled = true;
                continue;
            }
            self.queue.push(m);
        }
    }

    fn hold(&mut self) -> bool {
        self.hold_for(100)
    }

    fn hold_for(&mut self, ticks: u32) -> bool {
        for _ in 0..ticks {
            if self.cancelled {
                break;
            }
            if let Some(m) = self.pump(Duration::from_millis(100)) {
                if m["method"] == "session/cancel" {
                    self.cancelled = true;
                }
            }
        }
        self.cancelled
    }

    fn prompt(&mut self, id: Value, text: &str) {
        self.cancelled = false;
        let mut parts = text.splitn(3, ' ');
        let cmd = parts.next().unwrap_or("");
        let a = parts.next().unwrap_or("");
        let b = parts.next().unwrap_or("");
        let mut stop = "end_turn";
        match cmd {
            "tool" => {
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run ls", "kind": "execute", "status": "pending"}));
                self.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "done"}}]}));
                self.say("tool ran");
            }
            "task" => {
                self.update(json!({"sessionUpdate": "plan", "entries": [
                    {"content": "explore", "priority": "high", "status": "completed"},
                    {"content": "write", "priority": "low", "status": "in_progress"}]}));
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Task", "kind": "other", "status": "in_progress", "rawInput": {"subagent_type": "Explore", "description": "Map it", "model": "haiku"}, "locations": [{"path": "src/a.rs", "line": 3}]}));
                if a == "hold" {
                    if self.hold() {
                        stop = "cancelled";
                    }
                } else {
                    self.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}));
                    self.say("delegated");
                }
            }
            "plan" => {
                self.update(json!({"sessionUpdate": "plan", "entries": [{"content": "step one", "priority": "high", "status": "in_progress"}]}));
                self.update(json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "thinking"}}));
                self.update(
                    json!({"sessionUpdate": "current_mode_update", "currentModeId": "plan"}),
                );
                self.update(json!({"sessionUpdate": "session_info_update", "title": "Stub title"}));
                self.say("planned");
            }
            "perm" => {
                let call = if a == "full" {
                    let lines = |w: &str| (0..40).map(|i| format!("{w} {i}\n")).collect::<String>();
                    json!({"toolCallId": "c2", "title": "Tidy up", "kind": "execute",
                        "rawInput": {"command": format!("rm -rf {}", (0..60).map(|i| format!("build/output/package-{i}")).collect::<Vec<_>>().join(" ")), "cwd": "/srv/project", "timeout": 60},
                        "content": [
                            {"type": "diff", "path": "/srv/project/src/one.ts", "oldText": "const a = 1;\n", "newText": "const a = 2;\n"},
                            {"type": "diff", "path": "/srv/project/src/two.ts", "oldText": null, "newText": lines("added line")}],
                        "locations": [{"path": "/srv/project/src/three.ts"}]})
                } else {
                    json!({"toolCallId": "c2", "title": "Edit file"})
                };
                let mut options = vec![
                    json!({"optionId": "allow", "name": "Allow", "kind": "allow_once"}),
                    json!({"optionId": "deny", "name": "Deny", "kind": "reject_once"}),
                ];
                if a == "full" {
                    options.insert(1, json!({"optionId": "always", "name": "Always allow rm -rf build/output/package-0 build/output/package-1 build/output/package-2 in /srv/project", "kind": "allow_always"}));
                }
                let r = self.ask(
                    "session/request_permission",
                    json!({"sessionId": self.sid, "toolCall": call, "options": options}),
                );
                let o = &r["result"]["outcome"];
                let t = match o["outcome"].as_str() {
                    Some("selected") => format!("perm:{}", o["optionId"].as_str().unwrap_or("")),
                    Some(x) => format!("perm:{x}"),
                    None => "perm:none".into(),
                };
                self.say(&t);
                if o["outcome"] == "cancelled" {
                    stop = "cancelled";
                }
            }
            "read" => {
                let r = self.ask(
                    "fs/read_text_file",
                    json!({"sessionId": self.sid, "path": a}),
                );
                match r["result"]["content"].as_str() {
                    Some(c) => self.say(&format!("read:{c}")),
                    None => self.say(&format!(
                        "readerr:{}",
                        r["error"]["message"].as_str().unwrap_or("?")
                    )),
                }
            }
            "write" => {
                let r = self.ask(
                    "fs/write_text_file",
                    json!({"sessionId": self.sid, "path": a, "content": b}),
                );
                if r.get("error").is_some() {
                    self.say(&format!(
                        "writeerr:{}",
                        r["error"]["message"].as_str().unwrap_or("?")
                    ));
                } else {
                    self.say("written");
                }
            }
            "term" => {
                let r = self.ask("terminal/create", json!({"sessionId": self.sid, "command": "sh", "args": ["-c", format!("{a} {b}")], "outputByteLimit": 4096}));
                let Some(t) = r["result"]["terminalId"].as_str().map(String::from) else {
                    self.say(&format!(
                        "termerr:{}",
                        r["error"]["message"].as_str().unwrap_or("?")
                    ));
                    self.finish(id, stop);
                    return;
                };
                let w = self.ask(
                    "terminal/wait_for_exit",
                    json!({"sessionId": self.sid, "terminalId": t}),
                );
                let o = self.ask(
                    "terminal/output",
                    json!({"sessionId": self.sid, "terminalId": t}),
                );
                self.ask(
                    "terminal/release",
                    json!({"sessionId": self.sid, "terminalId": t}),
                );
                self.say(&format!(
                    "term:{}:{}",
                    w["result"]["exitCode"],
                    o["result"]["output"].as_str().unwrap_or("").trim()
                ));
            }
            "background" => {
                self.ask(
                    "terminal/create",
                    json!({"sessionId": self.sid, "command": "sleep", "args": [a]}),
                );
                self.say("started");
            }
            "mcp-servers" => {
                let v = self.mcp.to_string();
                self.say(&v);
            }
            "mcp-call" => {
                let r = mcp_call(&self.mcp, a, b);
                self.say(&format!("mcp:{r}"));
            }
            "unknown" => {
                let r = self.ask("nope/unknown", json!({}));
                self.say(&format!("unknown:{}", r["error"]["code"]));
            }
            "foreign" => {
                let r = self.ask(
                    "fs/read_text_file",
                    json!({"sessionId": "someone-else", "path": a}),
                );
                self.say(&format!("foreign:{}", r["error"]["code"]));
            }
            "garbage" => {
                self.out.raw("this is not json");
                self.out.raw("{\"jsonrpc\": \"2.0\", \"method\": ");
                self.say("survived");
            }
            "silent" => {
                if self.hold_for(1200) {
                    stop = "cancelled";
                }
            }
            "slow" => {
                if self.hold() {
                    stop = "cancelled";
                }
            }
            "crash" => {
                self.say("about to crash");
                eprintln!("stub crashed on purpose");
                std::process::exit(3);
            }
            "flood" => {
                let n: usize = a.parse().unwrap_or(100);
                for i in 0..n {
                    self.say(&format!("{i} "));
                }
            }
            "orphan" => {
                let _ = std::process::Command::new("sleep").arg("30").spawn();
                std::process::exit(4);
            }
            "bigout" => {
                self.say(&"x".repeat(300_000));
            }
            "error" => {
                self.out.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "stub prompt failure"}}));
                return;
            }
            _ => self.say(&format!("echo: {text}")),
        }
        self.finish(id, stop);
    }

    fn finish(&mut self, id: Value, stop: &str) {
        self.out
            .send(json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": stop}}));
    }

    fn reply(&mut self, id: Value, r: Value) {
        self.out
            .send(json!({"jsonrpc": "2.0", "id": id, "result": r}));
    }

    fn fail(&mut self, id: Value, code: i64, msg: &str) {
        self.out
            .send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}));
    }
}

fn mcp_call(servers: &Value, tool: &str, args: &str) -> String {
    use std::process::{Command, Stdio};
    let Some(srv) = servers.get(0) else {
        return "no-server".into();
    };
    let mut cmd = Command::new(srv["command"].as_str().unwrap_or(""));
    cmd.args(
        srv["args"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str),
    );
    for e in srv["env"].as_array().into_iter().flatten() {
        if let (Some(k), Some(v)) = (e["name"].as_str(), e["value"].as_str()) {
            cmd.env(k, v);
        }
    }
    let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return "spawn-failed".into();
    };
    let arguments: Value = serde_json::from_str(if args.is_empty() { "{}" } else { args })
        .unwrap_or_else(|_| json!({}));
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    for m in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "stub", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": arguments}}),
    ] {
        let _ = writeln!(stdin, "{m}");
    }
    let _ = stdin.flush();
    let mut out = "no-answer".to_string();
    for l in std::io::BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
    {
        let Ok(v) = serde_json::from_str::<Value>(&l) else {
            continue;
        };
        if v["id"] == 2 {
            let t = v["result"]["content"][0]["text"].as_str().unwrap_or("");
            out = format!("{}:{t}", v["result"]["isError"]);
            break;
        }
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    out
}

pub fn run(args: &[String]) -> i32 {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let (tx, rx) = channel();
    let deaf = flag("--deaf");
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l) {
                if deaf && v["method"] == "session/new" {
                    let _ = tx.send(v);
                    std::thread::sleep(Duration::from_secs(60));
                    break;
                }
                if tx.send(v).is_err() {
                    break;
                }
            }
        }
    });
    let mut s = Stub {
        rx,
        out: Out(std::io::stdout()),
        next: 0,
        cancelled: false,
        mode: "default".into(),
        sid: String::new(),
        queue: Vec::new(),
        mcp: json!([]),
    };
    if flag("--need-vt-env") && std::env::var("VT_ACP_ENABLED").as_deref() != Ok("1") {
        eprintln!("Agent Client Protocol integration is disabled");
        return 1;
    }
    if flag("--die") || (flag("--die-if") && std::path::Path::new("stub-die").exists()) {
        eprintln!("stub refuses to start");
        return 2;
    }
    if flag("--grandchild") {
        if let Ok(g) = std::process::Command::new("sleep").arg("300").spawn() {
            let _ = std::fs::write("stub-pids", format!("{} {}", std::process::id(), g.id()));
        }
    }
    if flag("--claude-live") {
        if let Ok(dir) = std::env::var("CLAUDE_CONFIG_DIR") {
            let dir = std::path::Path::new(&dir).join("sessions");
            let _ = std::fs::create_dir_all(&dir);
            let pid = std::process::id();
            let _ = std::fs::write(
                dir.join(format!("{pid}.json")),
                json!({"pid": pid, "sessionId": "claude-live-session", "cwd": "/tmp", "startedAt": crate::util::now_ms(), "status": "idle", "updatedAt": crate::util::now_ms()}).to_string(),
            );
        }
    }
    let locked = flag("--auth-if") && std::path::Path::new("stub-auth").exists();
    let mut authed = !flag("--auth") && !locked;
    let mut prompt_authed = !(flag("--auth-on-prompt") || flag("--auth-on-prompt-no-methods"));
    let mut sessions = 0;
    while let Some(m) = s.pump(Duration::from_secs(3600)) {
        let id = m["id"].clone();
        let p = &m["params"];
        match m["method"].as_str() {
            Some("initialize") => {
                if flag("--chatty-init") {
                    loop {
                        s.out.raw("");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                if flag("--noise-first") {
                    s.out.raw("stub banner on stdout");
                }
                let version = if flag("--future") { 99 } else { 1 };
                let mut caps = json!({"promptCapabilities": {"image": false}});
                if !flag("--no-load") {
                    caps["loadSession"] = json!(true);
                }
                if flag("--resume-only") || flag("--load-only-fails") {
                    caps["sessionCapabilities"] = json!({"resume": {}});
                }
                let methods = if !authed || flag("--auth-on-prompt") || flag("--busy-on-prompt") {
                    json!([{"id": "key", "name": "API key"}])
                } else {
                    json!([])
                };
                s.reply(id, json!({"protocolVersion": version, "agentCapabilities": caps, "agentInfo": {"name": "stub", "version": "0"}, "authMethods": methods}));
            }
            Some("authenticate") => {
                if p["methodId"] == "key" {
                    authed = true;
                    prompt_authed = true;
                    s.reply(id, json!({}));
                } else {
                    s.fail(id, -32602, "bad method");
                }
            }
            Some("session/new") => {
                if !authed {
                    s.fail(id, -32000, "Authentication required");
                    continue;
                }
                if flag("--no-mcp") && p["mcpServers"].as_array().is_some_and(|a| !a.is_empty()) {
                    s.fail(id, -32602, "mcpServers not supported");
                    continue;
                }
                if flag("--ask-first") {
                    s.ask("session/request_permission", json!({"toolCall": {"toolCallId": "trust", "title": "Trust this folder"}, "options": [{"optionId": "yes", "name": "Yes", "kind": "allow_once"}]}));
                }
                s.mcp = p["mcpServers"].clone();
                sessions += 1;
                s.sid = format!("stub-{sessions}");
                let sid = s.sid.clone();
                if flag("--no-modes") {
                    s.reply(id, json!({"sessionId": sid}));
                } else {
                    s.reply(id, json!({"sessionId": sid, "modes": {"currentModeId": "default", "availableModes": [{"id": "default", "name": "Default"}, {"id": "plan", "name": "Plan"}]}, "models": {"currentModelId": "m1", "availableModels": [{"modelId": "m1", "name": "Model one"}, {"modelId": "m2", "name": "Model two"}]}}));
                }
            }
            Some("session/load") | Some("session/resume") => {
                if flag("--no-mcp") && p["mcpServers"].as_array().is_some_and(|a| !a.is_empty()) {
                    s.fail(id, -32602, "mcpServers not supported");
                    continue;
                }
                if flag("--hang-load") && m["method"] == "session/load" {
                    continue;
                }
                if flag("--slow-load") {
                    for _ in 0..200 {
                        if std::path::Path::new("stub-go").exists() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
                if !authed {
                    s.fail(id, -32000, "Authentication required");
                    continue;
                }
                if flag("--trickle-load") && m["method"] == "session/load" {
                    s.sid = p["sessionId"].as_str().unwrap_or("").to_string();
                    for _ in 0..4 {
                        std::thread::sleep(Duration::from_millis(300));
                        s.say("replayed history");
                    }
                    s.reply(id, Value::Null);
                    continue;
                }
                if flag("--load-fails")
                    || (flag("--load-only-fails") && m["method"] == "session/load")
                {
                    s.fail(id, -32602, "unknown session");
                    continue;
                }
                s.sid = p["sessionId"].as_str().unwrap_or("").to_string();
                s.mcp = p["mcpServers"].clone();
                if m["method"] == "session/load" {
                    s.say("replayed history");
                }
                s.reply(
                    id,
                    if m["method"] == "session/load" {
                        Value::Null
                    } else {
                        json!({})
                    },
                );
            }
            Some("session/set_mode") => {
                s.mode = p["modeId"].as_str().unwrap_or("").to_string();
                let mode = s.mode.clone();
                if !flag("--silent-set-mode") {
                    s.update(
                        json!({"sessionUpdate": "current_mode_update", "currentModeId": mode}),
                    );
                }
                s.reply(id, json!({}));
            }
            Some("session/set_model") => s.reply(id, json!({})),
            Some("session/set_config_option") => s.reply(id, json!({"configOptions": []})),
            Some("session/prompt") if flag("--busy-on-prompt") => {
                s.fail(id, -32000, "Server overloaded, retry later");
            }
            Some("session/prompt") if !prompt_authed => {
                let text = p["prompt"][0]["text"].as_str().unwrap_or("").to_string();
                s.cancelled = false;
                if text.starts_with("slow") {
                    s.hold();
                } else if text.starts_with("perm") {
                    s.ask("session/request_permission", json!({"sessionId": s.sid, "toolCall": {"toolCallId": "c2", "title": "Edit file"}, "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]}));
                }
                s.fail(
                    id,
                    -32000,
                    "Authentication is required before this operation can be performed.",
                );
            }
            Some("session/prompt") => {
                let text = p["prompt"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                s.prompt(id, &text);
            }
            Some("session/cancel") => s.cancelled = true,
            Some(_) if !id.is_null() => s.fail(id, -32601, "method not found"),
            _ => {}
        }
    }
    0
}
