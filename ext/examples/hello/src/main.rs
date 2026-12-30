use overseer_ext::{ui, Extension, Host, Ui};
use serde_json::{json, Value};

#[derive(Default)]
struct Hello {
    notes: Vec<String>,
    events: usize,
}

impl Extension for Hello {
    fn command(&mut self, host: &mut Host, id: &str, _args: &Value) -> Result<Value, String> {
        match id {
            "greet" => {
                host.notify("Hello", "Greetings from the example extension")?;
                Ok(json!({"greeted": true}))
            }
            "die" => std::process::exit(1),
            _ => Err(format!("unknown command {id}")),
        }
    }

    fn render(&mut self, host: &mut Host, _panel: &str, _params: &Value) -> Result<Ui, String> {
        let sessions = host.lines().map(|l| l.len()).unwrap_or(0);
        let notes: Vec<&str> = self.notes.iter().map(String::as_str).collect();
        Ok(ui::stack(vec![
            ui::heading("Hello"),
            ui::text(&format!(
                "{sessions} sessions, {} workspace events seen",
                self.events
            )),
            ui::row(vec![
                ui::input_action("note", "Add a note", "add"),
                ui::button("Add", "add"),
            ]),
            ui::list(&notes),
        ]))
    }

    fn action(
        &mut self,
        host: &mut Host,
        panel: &str,
        action: &str,
        _value: &Value,
        inputs: &Value,
    ) -> Result<Option<Ui>, String> {
        if action == "add" {
            if let Some(n) = inputs["note"].as_str().filter(|n| !n.is_empty()) {
                self.notes.push(n.to_string());
            }
        }
        self.render(host, panel, &Value::Null).map(Some)
    }

    fn tool(&mut self, _host: &mut Host, name: &str, args: &Value) -> Result<Value, String> {
        match name {
            "echo" => Ok(json!({"text": args["text"].as_str().unwrap_or_default().to_uppercase()})),
            _ => Err(format!("unknown tool {name}")),
        }
    }

    fn event(&mut self, _host: &mut Host, _kind: &str, _data: &Value) {
        self.events += 1;
    }
}

fn main() {
    overseer_ext::run(Hello::default());
}
