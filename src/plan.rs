use serde_json::{json, Value};

const MAX_PLAN: usize = 200;

struct PlanItem {
    call: String,
    id: String,
    text: String,
    state: String,
}

#[derive(Default)]
pub(crate) struct TaskPlan {
    items: Vec<PlanItem>,
    created: u64,
}

impl TaskPlan {
    pub(crate) fn apply(&mut self, call: &str, name: &str, input: &Value) {
        if name == "TaskCreate" {
            let Some(text) = input["subject"].as_str() else {
                return;
            };
            self.created += 1;
            self.items.push(PlanItem {
                call: call.to_string(),
                id: self.created.to_string(),
                text: text.to_string(),
                state: "pending".to_string(),
            });
            if self.items.len() > MAX_PLAN {
                let i = self
                    .items
                    .iter()
                    .position(|x| x.state == "completed")
                    .unwrap_or(0);
                self.items.remove(i);
            }
        } else {
            let id = input["taskId"]
                .as_str()
                .map(str::to_string)
                .or_else(|| input["taskId"].as_u64().map(|n| n.to_string()));
            let Some(i) = id.and_then(|id| self.items.iter().position(|x| x.id == id)) else {
                return;
            };
            match input["status"].as_str() {
                Some("deleted") => {
                    self.items.remove(i);
                }
                st => {
                    if let Some(st @ ("pending" | "in_progress" | "completed")) = st {
                        self.items[i].state = st.to_string();
                    }
                    if let Some(t) = input["subject"].as_str() {
                        self.items[i].text = t.to_string();
                    }
                }
            }
        }
    }

    pub(crate) fn awaits(&self, call: &str) -> bool {
        self.items.iter().any(|x| x.call == call)
    }

    pub(crate) fn result(&mut self, call: &str, failed: bool, out: &str) -> bool {
        let Some(i) = self.items.iter().position(|x| x.call == call) else {
            return false;
        };
        if failed {
            self.items.remove(i);
        } else if let Some(n) = out
            .split_once('#')
            .map(|(_, r)| {
                r.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
            })
            .filter(|n| !n.is_empty())
        {
            self.items[i].id = n;
        }
        true
    }

    pub(crate) fn items(&self) -> Vec<Value> {
        self.items
            .iter()
            .map(|x| json!({"text": x.text, "state": x.state}))
            .collect()
    }
}
