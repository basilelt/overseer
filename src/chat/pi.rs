use super::*;

/// The tool of Pi or Maki, said the way Claude Code says it: the chat and the work log know that form.
pub(crate) fn as_claude(name: &str, input: &Value) -> (&'static str, Value) {
    let path = || input["path"].clone();
    let edits = || {
        let one = |e: &Value| {
            let pick = |a: &str, b: &str| e[a].as_str().or(e[b].as_str()).unwrap_or("").to_string();
            json!({
                "old_string": pick("oldText", "old_string"),
                "new_string": pick("newText", "new_string"),
            })
        };
        match input["edits"].as_array() {
            Some(list) => list.iter().map(one).collect::<Vec<_>>(),
            None => vec![one(input)],
        }
    };
    match name {
        "bash" | "powershell" => ("Bash", input.clone()),
        "read" | "index" | "view_image" => ("Read", json!({"file_path": path()})),
        "write" => (
            "Write",
            json!({"file_path": path(), "content": input["content"]}),
        ),
        "edit" => ("MultiEdit", json!({"file_path": path(), "edits": edits()})),
        "grep" | "find" | "glob" => ("Grep", input.clone()),
        "ls" | "list" => ("LS", input.clone()),
        "websearch" => ("WebSearch", input.clone()),
        "webfetch" => ("WebFetch", input.clone()),
        "task" => ("Task", input.clone()),
        "todo_write" => ("TodoWrite", input.clone()),
        _ => ("", Value::Null),
    }
}

impl Chat {
    pub(super) fn call(&mut self, id: &str, at: Option<i64>, name: &str, input: &Value) {
        let (known, said) = as_claude(name, input);
        if known == "TodoWrite" {
            return self.push_todos(id, at, todos(&said["todos"], "content"));
        }
        let mut t = if known.is_empty() {
            claude_tool(name, input)
        } else {
            claude_tool(known, &said)
        };
        t["name"] = json!(name);
        self.push_tool(id, at, t);
    }

    pub(super) fn note(&mut self, id: &str, at: Option<i64>, text: &str) {
        self.last_msg = None;
        self.upsert(
            id,
            json!({"kind": "notice", "at": at_json(at), "text": capped(text, OUTPUT_CAP)}),
        );
    }

    /// Follows the entries of a session. Pi keeps the ones the user went back from: an entry that
    /// does not follow the last one starts another branch.
    pub(super) fn pi(&mut self, v: &Value, at: Option<i64>) {
        let Some(id) = v["id"].as_str().filter(|_| v["type"] != "session") else {
            return;
        };
        if self.leaf.as_deref() != v["parentId"].as_str() && self.leaf.is_some() {
            self.forked = true;
        }
        self.leaf = Some(id.to_string());
        if self.branch.as_ref().is_some_and(|b| !b.contains(id)) {
            return;
        }
        match v["type"].as_str() {
            Some("message") => self.pi_message(id, &v["message"], at),
            Some("model_change") => {
                if let Some(m) = v["modelId"].as_str() {
                    self.model = Some(m.to_string());
                }
            }
            Some("compaction") => self.note(id, at, "Context compacted"),
            Some("custom_message") if v["display"] == true => {
                let (text, _) = said(&v["content"], false);
                if !text.trim().is_empty() {
                    self.note(id, at, &text);
                }
            }
            _ => {}
        }
    }

    fn pi_message(&mut self, id: &str, m: &Value, at: Option<i64>) {
        match m["role"].as_str() {
            Some("user") => {
                let (text, images) = said(&m["content"], true);
                self.push_user(id, at, &text, images, true);
            }
            Some("assistant") => {
                if let Some(m) = m["model"].as_str() {
                    self.model = Some(m.to_string());
                }
                for (i, c) in m["content"].as_array().into_iter().flatten().enumerate() {
                    match c["type"].as_str() {
                        Some("text") => {
                            let text = c["text"].as_str().unwrap_or("");
                            self.push_text(&format!("{id}:{i}"), Some(id), at, text)
                        }
                        Some("toolCall") => {
                            let call = c["id"].as_str().unwrap_or("");
                            let name = c["name"].as_str().unwrap_or("tool");
                            self.call(call, at, name, &c["arguments"])
                        }
                        _ => {}
                    }
                }
                match m["stopReason"].as_str() {
                    Some("aborted") => self.note(&format!("{id}:end"), at, "Interrupted"),
                    Some("error") => {
                        let text = m["errorMessage"].as_str().unwrap_or("Error");
                        self.note(&format!("{id}:end"), at, text)
                    }
                    _ => {}
                }
            }
            Some("toolResult") => self.finish(
                m["toolCallId"].as_str().unwrap_or(""),
                m["isError"] == true,
                &output_text(&m["content"]),
            ),
            Some("bashExecution") => {
                let cmd = m["command"].as_str().unwrap_or("");
                self.call(id, at, "bash", &json!({"command": cmd}));
                let failed = m["cancelled"] == true || m["exitCode"].as_i64().unwrap_or(0) != 0;
                self.finish(id, failed, m["output"].as_str().unwrap_or(""));
            }
            _ => {}
        }
    }

    pub(super) fn maki(&mut self, v: &Value, line: u64) {
        let d = &v["d"];
        match v["t"].as_str() {
            Some("header") => {
                let model = v["model"].as_str().and_then(|m| m.rsplit('/').next());
                self.model = model.map(str::to_string);
            }
            Some("msg") => {
                let (id, at) = (format!("m{line}"), d["created_at"].as_i64());
                if !d["compaction"].is_null() {
                    return self.note(&id, at, "Context compacted");
                }
                if crate::maki::hidden(d) {
                    return;
                }
                if d["role"] == "user" {
                    let (text, images) = said(&d["content"], true);
                    let shown = d["display_text"].as_str();
                    self.push_user(&id, at, shown.unwrap_or(&text), images, true);
                }
                for (i, c) in d["content"].as_array().into_iter().flatten().enumerate() {
                    let s = |k: &str| c[k].as_str().unwrap_or("");
                    match c["type"].as_str() {
                        Some("text") if d["role"] == "assistant" => {
                            self.push_text(&format!("{id}:{i}"), Some(&id), at, s("text"))
                        }
                        Some("tool_use") => self.call(s("id"), at, s("name"), &c["input"]),
                        Some("tool_result") => self.finish(
                            s("tool_use_id"),
                            c["is_error"] == true,
                            &output_text(&c["content"]),
                        ),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// The images of a message of Pi or Maki, as their type and data.
pub(super) fn images(v: &Value) -> Option<Vec<(&str, &str)>> {
    let (content, kind, holder) = if v["message"]["role"] == "user" && v["type"] == "message" {
        (&v["message"]["content"], "mimeType", None)
    } else if v["t"] == "msg" {
        (&v["d"]["content"], "media_type", Some("source"))
    } else {
        return None;
    };
    let parts = content.as_array().into_iter().flatten();
    Some(
        parts
            .filter(|c| c["type"] == "image")
            .filter_map(|c| {
                let s = holder.map_or(c, |h| &c[h]);
                Some((s[kind].as_str()?, s["data"].as_str()?))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ov-chat-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn see(agent: &str, path: &Path, cursor: Cursor) -> Value {
        let q = Query {
            cursor,
            limit: 100,
            live: None,
        };
        page(agent, path, q).unwrap()
    }

    fn shown(v: &Value) -> Vec<String> {
        let one = |e: &Value| match e["kind"].as_str().unwrap() {
            "tool" => format!(
                "{} {} {}",
                e["tool"]["name"].as_str().unwrap(),
                e["tool"]["state"].as_str().unwrap(),
                e["tool"]["label"].as_str().unwrap()
            ),
            "todos" => format!("todos {}", e["todos"].as_array().unwrap().len()),
            kind => format!("{kind} {}", e["text"].as_str().unwrap()),
        };
        v["entries"].as_array().unwrap().iter().map(one).collect()
    }

    fn append(p: &Path, lines: &[String]) {
        let mut f = std::fs::File::options()
            .append(true)
            .create(true)
            .open(p)
            .unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    }

    fn entry(id: &str, parent: &str, message: Value) -> String {
        json!({"type": "message", "id": id, "parentId": parent, "timestamp": "2026-12-31T15:00:00.000Z", "message": message})
            .to_string()
    }

    fn user(text: &str) -> Value {
        json!({"role": "user", "content": [{"type": "text", "text": text}]})
    }

    #[test]
    fn a_recorded_session_of_pi_is_read_with_its_tools() {
        let v = see(
            "pi",
            Path::new("tests/fixtures/pi/session.jsonl"),
            Cursor::Tail,
        );
        assert_eq!(
            shown(&v),
            [
                "user RUN sleep 3",
                "assistant Let me look. ",
                "bash done run it",
                "assistant Done after the tool. (no output) "
            ]
        );
        assert_eq!(v["model"], "fake-1");
        assert_eq!(v["entries"][2]["tool"]["command"], "sleep 3");
    }

    #[test]
    fn a_recorded_session_of_maki_is_read_without_its_subagents_messages() {
        let p = Path::new("tests/fixtures/maki/CiZz9LS4YpqDj6PgdqZAX.jsonl");
        let v = see("maki", p, Cursor::Tail);
        assert_eq!(
            shown(&v),
            [
                "user RUN touch x9",
                "assistant Let me look. ",
                "bash done run it",
                "assistant Done after the tool. Exit code: 0 ",
                "user TASK please",
                "assistant Let me look. ",
                "task done look around",
                "assistant Done after the tool. Reply to: sub job: say hi  ",
                "user QUESTION now",
                "assistant Let me look. ",
                "question done question",
                "assistant Done after the tool. Colour: Red ",
            ]
        );
        assert_eq!(v["model"], "fake-1");
        assert_eq!(v["entries"][6]["tool"]["detail"], "research");
    }

    #[test]
    fn going_back_in_pi_drops_the_branch_that_was_left() {
        let d = dir("tree");
        let p = d.join("s.jsonl");
        let head = json!({"type": "session", "version": 3, "id": "s", "timestamp": "2026-12-31T15:00:00.000Z", "cwd": "/w"});
        append(
            &p,
            &[
                head.to_string(),
                entry("a", "", user("one")),
                entry("b", "a", user("two")),
            ],
        );
        let v = see("pi", &p, Cursor::Tail);
        assert_eq!(shown(&v), ["user one", "user two"]);
        let at = v["cursor"].as_u64().unwrap();
        append(&p, &[entry("c", "a", user("three"))]);
        let v = see("pi", &p, Cursor::After(at));
        assert_eq!(v["reset"], true);
        assert_eq!(shown(&v), ["user one", "user three"]);
        let at = v["cursor"].as_u64().unwrap();
        append(&p, &[entry("d", "c", user("four"))]);
        let v = see("pi", &p, Cursor::After(at));
        assert_eq!(
            (v["reset"] == true, shown(&v)),
            (false, vec!["user four".into()])
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn errors_commands_and_edits_of_pi_are_shown() {
        let d = dir("pi-kinds");
        let p = d.join("s.jsonl");
        let calls = json!({"role": "assistant", "model": "m", "stopReason": "toolUse", "content": [
            {"type": "thinking", "thinking": "hm"},
            {"type": "toolCall", "id": "e", "name": "edit", "arguments": {"path": "/w/a.rs", "edits": [{"oldText": "x", "newText": "y"}]}},
            {"type": "toolCall", "id": "l", "name": "ls", "arguments": {"path": "/w"}},
            {"type": "toolCall", "id": "o", "name": "mine", "arguments": {}}]});
        let failed = json!({"role": "toolResult", "toolCallId": "e", "isError": true, "content": [{"type": "text", "text": "no"}]});
        let shell = json!({"role": "bashExecution", "command": "ls", "output": "a", "exitCode": 0, "cancelled": false});
        let err = json!({"role": "assistant", "content": [], "stopReason": "error", "errorMessage": "429"});
        let stop = json!({"role": "assistant", "content": [], "stopReason": "aborted"});
        append(
            &p,
            &[
                entry("a", "", calls),
                entry("b", "a", failed),
                entry("c", "b", shell),
                entry("d", "c", err),
                entry("f", "d", stop),
                json!({"type": "compaction", "id": "g", "parentId": "f", "timestamp": "2026-12-31T15:00:00.000Z", "summary": "s"}).to_string(),
                json!({"type": "custom_message", "id": "h", "parentId": "g", "timestamp": "2026-12-31T15:00:00.000Z", "display": true, "content": "note"}).to_string(),
            ],
        );
        let v = see("pi", &p, Cursor::Tail);
        assert_eq!(
            shown(&v),
            [
                "edit failed Edit a.rs",
                "ls running /w",
                "mine running mine",
                "bash done ls",
                "notice 429",
                "notice Interrupted",
                "notice Context compacted",
                "notice note"
            ]
        );
        assert_eq!(
            v["entries"][0]["tool"]["diff"],
            json!({"old": "x", "new": "y"})
        );
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_session_file_maki_wrote_again_starts_the_chat_over() {
        let d = dir("maki-again");
        let p = d.join("s.jsonl");
        let say = |text: &str| {
            json!({"t": "msg", "d": {"role": "user", "content": [{"type": "text", "text": text}], "created_at": 1}})
                .to_string()
        };
        append(&p, &[say("one")]);
        let at = see("maki", &p, Cursor::Tail)["cursor"].as_u64().unwrap();
        let hidden = json!({"t": "msg", "d": {"role": "user", "display_text": "", "content": [{"type": "text", "text": "secret"}]}});
        let mark = json!({"t": "msg", "d": {"role": "assistant", "compaction": {"len": 1}, "content": []}});
        let plan = json!({"t": "msg", "d": {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "todo_write", "input": {"todos": [{"content": "x", "status": "pending"}]}}]}});
        let new = d.join("new");
        append(
            &new,
            &[
                hidden.to_string(),
                mark.to_string(),
                say("two"),
                plan.to_string(),
            ],
        );
        std::fs::rename(&new, &p).unwrap();
        let v = see("maki", &p, Cursor::After(at));
        if cfg!(unix) {
            assert_eq!(v["reset"], true);
            assert_eq!(
                shown(&v),
                ["notice Context compacted", "user two", "todos 1"]
            );
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn images_of_both_are_served_from_their_message() {
        let d = dir("images");
        let pi = json!({"type": "message", "id": "a", "parentId": null, "timestamp": "2026-12-31T15:00:00.000Z",
            "message": {"role": "user", "content": [{"type": "text", "text": "see"}, {"type": "image", "mimeType": "image/png", "data": "aGk="}]}});
        let maki = json!({"t": "msg", "d": {"role": "user", "content": [
            {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": "aGk="}}]}});
        for (agent, line, mime) in [("pi", pi, "image/png"), ("maki", maki, "image/jpeg")] {
            let p = d.join(format!("{agent}.jsonl"));
            append(&p, &[line.to_string()]);
            let e = &see(agent, &p, Cursor::Tail)["entries"][0];
            assert_eq!(e["images"], 1, "{agent}");
            let at = e["imagesAt"].as_u64().unwrap();
            assert_eq!(
                image(&p, at, 0).unwrap(),
                (mime.to_string(), b"hi".to_vec())
            );
            assert_eq!(image(&p, at, 1).unwrap_err().0, 404);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn commands_are_named_as_each_tool_takes_them() {
        let d = dir("commands");
        for (f, text) in [
            (
                ".pi/skills/deep/SKILL.md",
                "---\ndescription: Look deep\n---\n",
            ),
            (".pi/prompts/fix.md", "Fix it"),
            (".maki/commands/ship.md", "Ship it"),
            (".maki/skills/quiet/SKILL.md", "x"),
        ] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let names = |agent: &str| -> Vec<String> {
            let v = commands(agent, &d.join("none"), &d, d.to_str().unwrap());
            let all = v["commands"].as_array().unwrap().iter();
            all.filter(|c| c["source"] == "project")
                .map(|c| c["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names("pi"), ["/skill:deep", "/fix"]);
        assert_eq!(names("maki"), ["/project:ship"]);
        let _ = std::fs::remove_dir_all(d);
    }
}
