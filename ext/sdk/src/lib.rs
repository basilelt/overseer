use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{BufRead, Write};

pub const API: u64 = 1;

pub type Ui = Value;

pub mod ui {
    use super::Ui;
    use serde_json::json;

    pub fn stack(children: Vec<Ui>) -> Ui {
        json!({"type": "stack", "children": children})
    }
    pub fn row(children: Vec<Ui>) -> Ui {
        json!({"type": "row", "children": children})
    }
    pub fn heading(text: &str) -> Ui {
        json!({"type": "heading", "text": text})
    }
    pub fn text(text: &str) -> Ui {
        json!({"type": "text", "text": text})
    }
    pub fn code(text: &str) -> Ui {
        json!({"type": "code", "text": text})
    }
    pub fn badge(text: &str) -> Ui {
        json!({"type": "badge", "text": text})
    }
    pub fn list(items: &[&str]) -> Ui {
        json!({"type": "list", "items": items})
    }
    pub fn table(columns: &[&str], rows: Vec<Vec<String>>) -> Ui {
        json!({"type": "table", "columns": columns, "rows": rows})
    }
    pub fn button(label: &str, action: &str) -> Ui {
        json!({"type": "button", "label": label, "action": action})
    }
    pub fn input(name: &str, placeholder: &str) -> Ui {
        json!({"type": "input", "name": name, "placeholder": placeholder})
    }
    pub fn input_action(name: &str, placeholder: &str, action: &str) -> Ui {
        json!({"type": "input", "name": name, "placeholder": placeholder, "action": action})
    }
    pub fn progress(value: f64, label: &str) -> Ui {
        json!({"type": "progress", "value": value, "label": label})
    }
    pub fn link(label: &str, url: &str) -> Ui {
        json!({"type": "link", "label": label, "url": url})
    }
}

#[allow(unused_variables)]
pub trait Extension {
    fn command(&mut self, host: &mut Host, id: &str, args: &Value) -> Result<Value, String> {
        Err(format!("unknown command {id}"))
    }
    fn render(&mut self, host: &mut Host, panel: &str, params: &Value) -> Result<Ui, String> {
        Err(format!("unknown panel {panel}"))
    }
    fn action(
        &mut self,
        host: &mut Host,
        panel: &str,
        action: &str,
        value: &Value,
        inputs: &Value,
    ) -> Result<Option<Ui>, String> {
        Ok(None)
    }
    fn tool(&mut self, host: &mut Host, name: &str, args: &Value) -> Result<Value, String> {
        Err(format!("unknown tool {name}"))
    }
    fn event(&mut self, host: &mut Host, kind: &str, data: &Value) {}
}

pub struct Host<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
    next: u64,
    queued: VecDeque<Value>,
    pub data_dir: String,
    pub capabilities: Vec<String>,
}

impl Host<'_> {
    fn send(&mut self, v: &Value) -> std::io::Result<()> {
        writeln!(self.output, "{v}")?;
        self.output.flush()
    }

    fn read(&mut self) -> Option<Value> {
        let mut line = String::new();
        loop {
            line.clear();
            if self.input.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Ok(v) = serde_json::from_str(&line) {
                return Some(v);
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let id = 1_000_000 + self.next;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .map_err(|e| e.to_string())?;
        loop {
            let msg = self.read().ok_or("Overseer closed the connection")?;
            if msg["id"] == id && msg.get("method").is_none() {
                return match msg.get("error") {
                    Some(e) if !e.is_null() => {
                        Err(e["message"].as_str().unwrap_or("host error").to_string())
                    }
                    _ => Ok(msg["result"].clone()),
                };
            }
            self.queued.push_back(msg);
        }
    }

    pub fn notify(&mut self, title: &str, body: &str) -> Result<(), String> {
        self.call("host/notify", json!({"title": title, "body": body}))
            .map(|_| ())
    }

    pub fn lines(&mut self) -> Result<Vec<Value>, String> {
        let v = self.call("host/lines", json!({}))?;
        Ok(v.as_array().cloned().unwrap_or_default())
    }
}

fn dispatch(
    ext: &mut impl Extension,
    host: &mut Host,
    method: &str,
    p: &Value,
) -> Option<Result<Value, String>> {
    let s = |k: &str| p[k].as_str().unwrap_or_default().to_string();
    Some(match method {
        "initialize" => {
            host.data_dir = s("dataDir");
            host.capabilities = p["capabilities"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({"api": API}))
        }
        "command/run" => ext.command(host, &s("id"), &p["args"]),
        "panel/render" => ext.render(host, &s("panel"), &p["params"]),
        "panel/action" => ext
            .action(host, &s("panel"), &s("action"), &p["value"], &p["inputs"])
            .map(|u| u.unwrap_or(Value::Null)),
        "tool/call" => ext.tool(host, &s("name"), &p["arguments"]),
        "event" => {
            ext.event(host, &s("type"), &p["data"]);
            return None;
        }
        "shutdown" => std::process::exit(0),
        m => Err(format!("method not found: {m}")),
    })
}

pub fn serve(mut ext: impl Extension, input: &mut dyn BufRead, output: &mut dyn Write) {
    let mut host = Host {
        input,
        output,
        next: 0,
        queued: VecDeque::new(),
        data_dir: String::new(),
        capabilities: vec![],
    };
    loop {
        let msg = match host.queued.pop_front() {
            Some(m) => m,
            None => match host.read() {
                Some(m) => m,
                None => return,
            },
        };
        let Some(method) = msg["method"].as_str() else {
            continue;
        };
        let id = msg.get("id").cloned();
        let Some(result) = dispatch(&mut ext, &mut host, method, &msg["params"]) else {
            continue;
        };
        let Some(id) = id else { continue };
        let reply = match result {
            Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": v}),
            Err(e) => {
                let code = if e.starts_with("method not found") {
                    -32601
                } else {
                    -32000
                };
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": e}})
            }
        };
        if host.send(&reply).is_err() {
            return;
        }
    }
}

pub fn run(ext: impl Extension) {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(ext, &mut stdin.lock(), &mut stdout.lock());
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Echo;
    impl Extension for Echo {
        fn command(&mut self, host: &mut Host, id: &str, _: &Value) -> Result<Value, String> {
            host.notify("hi", id)?;
            Ok(json!(id))
        }
        fn render(&mut self, _: &mut Host, _: &str, _: &Value) -> Result<Ui, String> {
            Ok(ui::text("x"))
        }
    }

    fn talk(lines: &[Value]) -> Vec<Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let mut out = vec![];
        serve(Echo, &mut input.as_bytes(), &mut out);
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn it_answers_initialize_render_and_unknown_methods() {
        let out = talk(&[
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"dataDir":"/d","capabilities":["notify"]}}),
            json!({"jsonrpc":"2.0","id":2,"method":"panel/render","params":{"panel":"p"}}),
            json!({"jsonrpc":"2.0","id":3,"method":"nope","params":{}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tool/call","params":{"name":"t"}}),
        ]);
        assert_eq!(out[0]["result"]["api"], 1);
        assert_eq!(out[1]["result"]["type"], "text");
        assert_eq!(out[2]["error"]["code"], -32601);
        assert!(out[3]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("unknown tool"));
    }

    #[test]
    fn a_host_call_waits_for_its_own_answer_and_keeps_other_requests() {
        let out = talk(&[
            json!({"jsonrpc":"2.0","id":1,"method":"command/run","params":{"id":"go"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"panel/render","params":{"panel":"p"}}),
            json!({"jsonrpc":"2.0","id":1000001,"result":{}}),
        ]);
        assert_eq!(out[0]["method"], "host/notify");
        assert_eq!(out[1]["result"], "go");
        assert_eq!(out[2]["result"]["type"], "text");
    }

    #[test]
    fn ui_helpers_build_the_wire_shapes() {
        assert_eq!(
            ui::button("Go", "go"),
            json!({"type":"button","label":"Go","action":"go"})
        );
        assert_eq!(
            ui::input_action("n", "Note", "add"),
            json!({"type":"input","name":"n","placeholder":"Note","action":"add"})
        );
        assert_eq!(ui::stack(vec![ui::text("a")])["children"][0]["text"], "a");
    }
}
