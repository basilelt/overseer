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
    pub(crate) fn apply(&mut self, call: &str, name: &str, input: &Value) -> bool {
        if name == "TaskCreate" {
            let Some(text) = input["subject"].as_str() else {
                return false;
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
                return false;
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
        true
    }

    /// A finished plan ends with the prompt it was made for. The numbering goes on, as the agent's does.
    pub(crate) fn next_prompt(&mut self) {
        if self.items.iter().all(|x| x.state == "completed") {
            self.items.clear();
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

pub(crate) fn finished(plan: &[Value]) -> bool {
    plan.iter().all(|x| x["state"] == "completed")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(p: &TaskPlan) -> Vec<(String, String)> {
        p.items()
            .iter()
            .map(|v| {
                (
                    v["text"].as_str().unwrap().to_string(),
                    v["state"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    #[test]
    fn create_update_delete_and_rename() {
        let mut p = TaskPlan::default();
        assert!(p.apply("c1", "TaskCreate", &json!({"subject": "A"})));
        assert!(p.apply("c2", "TaskCreate", &json!({"subject": "B"})));
        assert!(p.apply(
            "u1",
            "TaskUpdate",
            &json!({"taskId": 1, "status": "completed", "subject": "A2"})
        ));
        assert!(p.apply(
            "u2",
            "TaskUpdate",
            &json!({"taskId": "2", "status": "deleted"})
        ));
        assert_eq!(texts(&p), [("A2".into(), "completed".into())]);
    }

    #[test]
    fn no_op_calls_report_no_change() {
        let mut p = TaskPlan::default();
        assert!(!p.apply("c", "TaskCreate", &json!({"description": "x"})));
        assert!(!p.apply(
            "u",
            "TaskUpdate",
            &json!({"taskId": "9", "status": "completed"})
        ));
        assert!(!p.apply("u", "TaskUpdate", &json!({"status": "completed"})));
        assert!(p.items().is_empty());
    }

    #[test]
    fn result_remaps_the_id_or_drops_a_failed_create() {
        let mut p = TaskPlan::default();
        p.apply("c1", "TaskCreate", &json!({"subject": "A"}));
        p.apply("c2", "TaskCreate", &json!({"subject": "B"}));
        assert!(p.awaits("c1"));
        assert!(p.result("c1", false, "Task #7 created successfully: A"));
        assert!(p.result("c2", true, "denied"));
        assert!(!p.result("zz", false, ""));
        p.apply(
            "u",
            "TaskUpdate",
            &json!({"taskId": "7", "status": "in_progress"}),
        );
        assert_eq!(texts(&p), [("A".into(), "in_progress".into())]);
    }

    #[test]
    fn a_finished_plan_ends_at_the_next_prompt_and_numbering_goes_on() {
        let mut p = TaskPlan::default();
        let done = |id: &str| json!({"taskId": id, "status": "completed"});
        p.apply("c1", "TaskCreate", &json!({"subject": "A"}));
        p.next_prompt();
        p.apply("u1", "TaskUpdate", &done("1"));
        p.apply("c2", "TaskCreate", &json!({"subject": "B"}));
        assert_eq!(p.items().len(), 2);
        p.apply("u2", "TaskUpdate", &done("2"));
        p.next_prompt();
        assert!(p.items().is_empty());
        p.apply("c3", "TaskCreate", &json!({"subject": "C"}));
        assert!(p.apply("u3", "TaskUpdate", &done("3")));
        assert_eq!(texts(&p), [("C".into(), "completed".into())]);
    }

    #[test]
    fn plan_is_bounded() {
        let mut p = TaskPlan::default();
        for i in 0..(MAX_PLAN + 20) {
            p.apply(&i.to_string(), "TaskCreate", &json!({"subject": "t"}));
        }
        assert_eq!(p.items().len(), MAX_PLAN);
    }
}
