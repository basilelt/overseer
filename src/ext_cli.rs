use crate::extensions::{self, MANIFEST};
use crate::http::Request;
use crate::util::{coloured_text, printable, printable_text};
use serde_json::{json, Value};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage:
  overseer ext list
  overseer ext new <name>
  overseer ext check [<folder>]
  overseer ext install <folder> [--replace] [--keep-data|--clear-data]
  overseer ext enable|disable|remove <id>
  overseer ext log <id>";

fn call(method: &str, target: &str, body: Option<&Value>) -> Result<(u16, Value), String> {
    let state = crate::default_state_dir();
    let socket = crate::daemon::socket_path(&state);
    if let Ok(r) = crate::daemon::request(&socket, method, target, body) {
        return Ok(r);
    }
    let ctx = crate::Ctx::from_env(&crate::procs::System);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let req = Request {
        method: method.into(),
        path: path.into(),
        query: query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        headers: vec![],
        body: body.map(|b| b.to_string().into_bytes()).unwrap_or_default(),
    };
    Ok(crate::daemon::handle(&ctx, &req))
}

fn error_of(v: &Value) -> String {
    v["error"].as_str().unwrap_or("request failed").to_string()
}

fn ask(method: &str, target: &str, body: Option<&Value>) -> Result<Value, String> {
    let (code, v) = call(method, target, body)?;
    if code >= 400 {
        return Err(error_of(&v));
    }
    Ok(v)
}

fn install_args<'a>(args: &[&'a str]) -> Option<(&'a str, Value)> {
    let mut body = json!({});
    let mut folder = None;
    for a in args {
        match *a {
            "--replace" => body["replace"] = json!(true),
            "--keep-data" | "--clear-data" if body["keepData"].is_null() => {
                body["keepData"] = json!(*a == "--keep-data")
            }
            a if !a.starts_with("--") && folder.is_none() => folder = Some(a),
            _ => return None,
        }
    }
    Some((folder?, body))
}

fn replace_question(r: &Value, keep: bool) -> String {
    let old = &r["installed"];
    let what = if old.is_null() {
        format!("what is left of an earlier extension {}", cell(r, "id", ""))
    } else {
        let mut what = format!("{} {}", cell(old, "name", ""), cell(old, "version", ""));
        if let Some(p) = old["path"].as_str() {
            what.push_str(&format!(" (from {})", printable(p)));
        }
        what
    };
    let data = match (r["data"] == true, keep) {
        (false, _) => "",
        (true, true) => ", keeping its data",
        (true, false) => ", deleting its data (--keep-data keeps it)",
    };
    format!(
        "replace {what} with {} {} (from {}){data}?",
        cell(r, "name", ""),
        cell(r, "version", ""),
        cell(r, "path", "")
    )
}

fn install(folder: &Path, mut body: Value) -> Result<Value, String> {
    use std::io::IsTerminal;
    body["path"] = json!(folder);
    let target = "/v1/extensions/install";
    let given = body["keepData"].as_bool();
    let mut again = false;
    loop {
        let (code, v) = call("POST", target, Some(&body))?;
        let r = &v["replaces"];
        if code != 409 || r.is_null() {
            return if code >= 400 {
                Err(error_of(&v))
            } else {
                Ok(v)
            };
        }
        if again {
            eprintln!("it changed since the question, so here it is again");
        }
        let keep = given.unwrap_or(r["keepData"] == true);
        let question = replace_question(r, keep);
        if !std::io::stdin().is_terminal() {
            return Err(format!(
                "{question} Not a terminal; pass --replace to do it"
            ));
        }
        if !crate::util::answers_yes(&question) {
            return Err("nothing was changed".into());
        }
        body["replace"] = json!(true);
        body["id"] = r["id"].clone();
        body["shown"] = r["shown"].clone();
        body["keepData"] = json!(keep);
        again = true;
    }
}

pub fn scaffold(dir: &Path, name: &str) -> Result<(), String> {
    if !extensions::valid_id(name) {
        return Err("the name must be 1-40 chars of a-z, 0-9 and -, starting with a letter".into());
    }
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    std::fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let w =
        |rel: &str, text: String| std::fs::write(dir.join(rel), text).map_err(|e| e.to_string());
    w(
        "Cargo.toml",
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\npublish = false\n\n[dependencies]\noverseer-ext = {{ git = \"https://github.com/basilelt/overseer\" }}\nserde_json = \"1\"\n"
        ),
    )?;
    w(
        MANIFEST,
        serde_json::to_string_pretty(&json!({
            "id": name, "name": name, "version": "0.1.0", "api": extensions::API,
            "description": "", "runtime": "native", "entry": format!("target/release/{name}"),
            "capabilities": ["notify"],
            "commands": [{"id": "hello", "title": format!("Say hello from {name}")}],
        }))
        .map_err(|e| e.to_string())?
            + "\n",
    )?;
    w(
        "src/main.rs",
        "use overseer_ext::{Extension, Host};\nuse serde_json::{json, Value};\n\nstruct Ext;\n\nimpl Extension for Ext {\n    fn command(&mut self, host: &mut Host, id: &str, _args: &Value) -> Result<Value, String> {\n        match id {\n            \"hello\" => {\n                host.notify(\"Hello\", \"It works\")?;\n                Ok(json!({}))\n            }\n            _ => Err(format!(\"unknown command {id}\")),\n        }\n    }\n}\n\nfn main() {\n    overseer_ext::run(Ext);\n}\n".into(),
    )?;
    w(".gitignore", "target/\n".into())
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn access(e: &Value) -> String {
    let events = strings(&e["events"]);
    let mut caps = strings(&e["capabilities"]);
    if caps.is_empty() {
        caps.push("no capabilities");
    }
    let mut out = caps.join(", ");
    if !events.is_empty() {
        out.push_str(&format!("; receives events: {}", events.join(", ")));
    }
    printable(&out)
}

fn cell(e: &Value, key: &str, none: &str) -> String {
    printable(e[key].as_str().unwrap_or(none))
}

fn table(list: &Value) -> String {
    let mut out = String::new();
    for e in list.as_array().into_iter().flatten() {
        let state = if e["error"].is_string() {
            "invalid"
        } else if e["enabled"] == true {
            if e["running"] == true {
                "running"
            } else {
                "enabled"
            }
        } else if e["needsApproval"] == true {
            "needs approval"
        } else {
            "off"
        };
        let mut caps = strings(&e["capabilities"]).join(",");
        let more = strings(&e["newAccess"]);
        if state == "needs approval" && !more.is_empty() {
            caps.push_str(&format!(" (new: {})", more.join(",")));
        }
        out.push_str(&format!(
            "{:<20} {:<10} {:<8} {:<15} {}\n",
            cell(e, "id", ""),
            cell(e, "version", "-"),
            cell(e, "runtime", "-"),
            state,
            printable(e["error"].as_str().unwrap_or(&caps))
        ));
    }
    out
}

pub fn run(args: &[String]) -> ExitCode {
    let fail = |e: String| {
        eprintln!("overseer ext: {}", printable_text(&e));
        ExitCode::FAILURE
    };
    let usage = || {
        eprintln!("{USAGE}");
        ExitCode::from(2)
    };
    let abs = |p: &str| {
        let p = Path::new(p);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        }
    };
    let rest: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    match (args.first().map(String::as_str), rest.as_slice()) {
        (Some("list"), []) => match ask("GET", "/v1/extensions", None) {
            Ok(v) => {
                print!("{}", table(&v));
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        (Some("new"), [name]) => match scaffold(&abs(name), name) {
            Ok(()) => {
                println!("created {name}/: build with `cargo build --release`, then `overseer ext install {name}`");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        (Some("check"), r) if r.len() <= 1 => {
            let dir = abs(r.first().copied().unwrap_or("."));
            match extensions::read_manifest(&dir) {
                Ok(m) => {
                    let version = printable(&m.version);
                    println!("{} {version} is valid (API {})", m.id, m.api);
                    println!(
                        "it asks for: {}",
                        access(&json!({"capabilities": m.capabilities, "events": m.events}))
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        (Some("install"), flags) => {
            let Some((dir, body)) = install_args(flags) else {
                return usage();
            };
            match install(&abs(dir), body) {
                Ok(v) => {
                    println!(
                        "installed {} {}; it stays off until `overseer ext enable {}`\nit asks for: {}",
                        cell(&v, "id", ""),
                        cell(&v, "version", ""),
                        cell(&v, "id", ""),
                        access(&v),
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        (Some(c @ ("enable" | "disable")), [id]) => {
            match ask("POST", &format!("/v1/extensions/{id}/{c}"), None) {
                Ok(v) => {
                    if c == "enable" {
                        println!("{id} enabled with: {}", access(&v));
                    } else {
                        println!("{id} disabled");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        (Some("remove"), [id]) => match ask("DELETE", &format!("/v1/extensions/{id}"), None) {
            Ok(_) => {
                println!("{id} removed");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        (Some("log"), [id]) => match ask("GET", &format!("/v1/extensions/{id}/log"), None) {
            Ok(v) => {
                println!("{}", coloured_text(v["log"].as_str().unwrap_or("")));
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("ov-extcli-{tag}-{}", std::process::id()))
    }

    #[test]
    fn a_scaffold_has_a_valid_manifest_once_built() {
        let d = tmp("new");
        let _ = std::fs::remove_dir_all(&d);
        scaffold(&d, "my-ext").unwrap();
        let text = std::fs::read_to_string(d.join(MANIFEST)).unwrap();
        let m: extensions::Manifest = serde_json::from_str(&text).unwrap();
        assert_eq!((m.id.as_str(), m.api), ("my-ext", extensions::API));
        assert_eq!(m.entry, "target/release/my-ext");
        assert!(m.validate(&d).unwrap_err().contains("does not exist"));
        std::fs::create_dir_all(d.join("target/release")).unwrap();
        std::fs::write(d.join("target/release/my-ext"), "x").unwrap();
        m.validate(&d).unwrap();
        assert!(std::fs::read_to_string(d.join("Cargo.toml"))
            .unwrap()
            .contains("overseer-ext"));
        assert!(d.join("src/main.rs").is_file());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_windows_build_of_the_scaffold_is_found_through_its_exe() {
        let d = tmp("exe");
        let _ = std::fs::remove_dir_all(&d);
        scaffold(&d, "win-ext").unwrap();
        std::fs::create_dir_all(d.join("target/release")).unwrap();
        std::fs::write(d.join("target/release/win-ext.exe"), "x").unwrap();
        let m = extensions::read_manifest_for(&d, true).unwrap();
        assert_eq!(m.id, "win-ext");
        assert!(extensions::read_manifest_for(&d, false).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scaffolding_refuses_bad_names_and_existing_folders() {
        let d = tmp("bad");
        assert!(scaffold(&d, "Bad Name").is_err());
        assert!(scaffold(&d, "../x").is_err());
        std::fs::create_dir_all(&d).unwrap();
        assert!(scaffold(&d, "ok").unwrap_err().contains("already exists"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_list_shows_state_and_reason() {
        let t = table(&json!([
            {"id": "a", "version": "1", "runtime": "native", "enabled": true, "running": true, "capabilities": ["notify"]},
            {"id": "b", "enabled": false, "error": "invalid manifest"},
            {"id": "c", "version": "2", "runtime": "wasi", "enabled": false, "needsApproval": true, "capabilities": ["events.read"], "newAccess": ["events.read"]},
        ]));
        assert!(t.contains("running") && t.contains("notify"));
        assert!(t.contains("invalid") && t.contains("invalid manifest"));
        assert!(t.contains("needs approval") && t.contains("(new: events.read)"));
    }

    #[test]
    fn install_flags_say_what_happens_to_the_old_data() {
        let parsed = |a: &[&str]| install_args(a).map(|(d, b)| (d.to_string(), b));
        assert_eq!(parsed(&["d"]), Some(("d".into(), json!({}))));
        assert_eq!(
            parsed(&["--replace", "d", "--clear-data"]),
            Some(("d".into(), json!({"replace": true, "keepData": false})))
        );
        for bad in [
            &["--replace"][..],
            &["a", "b"],
            &["d", "--force"],
            &["d", "--keep-data", "--clear-data"],
        ] {
            assert_eq!(parsed(bad), None, "{bad:?}");
        }
        let r = json!({"id": "x", "name": "New", "version": "2", "path": "/n", "data": true,
            "installed": {"name": "Old\u{1b}", "version": "1", "path": "/o"}});
        assert_eq!(
            replace_question(&r, false),
            "replace Old\u{fffd} 1 (from /o) with New 2 (from /n), deleting its data (--keep-data keeps it)?"
        );
        let r = json!({"id": "x", "name": "New", "version": "2", "path": "/n", "data": true, "installed": null});
        assert_eq!(
            replace_question(&r, true),
            "replace what is left of an earlier extension x with New 2 (from /n), keeping its data?"
        );
    }

    #[test]
    fn text_of_an_extension_stays_on_its_row() {
        let t = table(&json!([
            {"id": "a", "version": "1\n\u{1b}[2J", "enabled": false, "capabilities": ["x\ry"]},
            {"id": "b", "enabled": false, "error": "é\u{9b}\n"},
        ]));
        assert_eq!(t.lines().count(), 2);
        assert!(!t.contains(['\u{1b}', '\u{9b}', '\r']) && t.contains('é'));
        assert_eq!(
            access(&json!({"events": ["a\u{1b}"]})),
            "no capabilities; receives events: a\u{fffd}"
        );
    }

    #[test]
    fn the_access_line_names_the_capabilities_and_the_events() {
        assert_eq!(access(&json!({"capabilities": []})), "no capabilities");
        assert_eq!(
            access(
                &json!({"capabilities": ["notify", "events.read"], "events": ["task.*", "workspace.*"]})
            ),
            "notify, events.read; receives events: task.*, workspace.*"
        );
    }
}
