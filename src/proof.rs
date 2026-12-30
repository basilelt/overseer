use crate::http::{bad, Res};
use crate::util::{format_rfc3339, now_ms, ulid};
use crate::Ctx;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

pub const MAX_FILE: u64 = 8 * 1024 * 1024;
pub const MAX_COUNT: usize = 20;
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
const STALE: Duration = Duration::from_secs(30 * 24 * 3600);
const CAPTURE_LIMIT: Duration = Duration::from_secs(30);
const CONNECT_LIMIT: Duration = Duration::from_secs(2);
const THUMB_LIMIT: Duration = Duration::from_secs(10);
const THUMB_W: u32 = 480;
const THUMB_H: u32 = 304;
pub const THUMB_MAX: u64 = 60_000;
const THUMB_DATA_URL_MAX: u64 = 79_000;
const THUMB_MARK: &str = "OVERSEER-THUMB:data:image/jpeg;base64,";
const THUMB_JPEG: &str = "thumb.jpg";
const THUMB_PNG: &str = "thumb.png";
pub const THUMB_INLINE_MAX: u64 = 96 * 1024;
const BROWSERS: [&str; 7] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "microsoft-edge",
    "brave-browser",
];
const MAC_BROWSERS: [&str; 3] = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

static CAPTURE: Mutex<()> = Mutex::new(());

pub fn root(state: &Path) -> PathBuf {
    state.join("proofs")
}

fn task_dir(ctx: &Ctx, task: &str) -> PathBuf {
    root(&ctx.state_dir).join(task)
}

fn task_exists(ctx: &Ctx, id: &str) -> Res<crate::tasks::Task> {
    let reg = crate::registry::db(ctx)?;
    crate::tasks::get(&reg, id)
}

fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn mime_of(ext: &str) -> Option<(&'static str, &'static str)> {
    Some(match ext {
        "png" => ("image/png", "image"),
        "jpg" | "jpeg" => ("image/jpeg", "image"),
        "gif" => ("image/gif", "image"),
        "webp" => ("image/webp", "image"),
        "webm" => ("video/webm", "video"),
        "mp4" => ("video/mp4", "video"),
        _ => return None,
    })
}

fn is_of_type(ext: &str, head: &[u8]) -> bool {
    let at = |i: usize, sig: &[u8]| head.get(i..i + sig.len()) == Some(sig);
    match ext {
        "png" => at(0, b"\x89PNG\r\n\x1a\n"),
        "jpg" | "jpeg" => at(0, &[0xFF, 0xD8, 0xFF]),
        "gif" => at(0, b"GIF87a") || at(0, b"GIF89a"),
        "webp" => at(0, b"RIFF") && at(8, b"WEBP"),
        "webm" => at(0, &[0x1A, 0x45, 0xDF, 0xA3]),
        "mp4" => at(4, b"ftyp"),
        _ => false,
    }
}

fn attachable(ctx: &Ctx, t: &crate::tasks::Task, path: &Path) -> Res<PathBuf> {
    let missing = |e: std::io::Error| bad(format!("{}: {e}", path.display()));
    let real = path.canonicalize().map_err(missing)?;
    let home = crate::quorum::reviewer_cwd(&crate::registry::db(ctx)?, t)
        .or_else(|| t.worktree_path.clone())
        .unwrap_or_else(|| t.project.clone());
    let inside = [
        PathBuf::from(&home),
        std::env::temp_dir(),
        PathBuf::from("/tmp"),
    ]
    .iter()
    .filter_map(|r| r.canonicalize().ok())
    .any(|r| real.starts_with(r));
    if !inside {
        return Err((
            403,
            format!(
                "{} is outside the task's worktree and the temporary directory: copy the file into {home} and attach the copy",
                path.display()
            ),
        ));
    }
    Ok(real)
}

fn clean_text(v: &Value, max: usize) -> Option<String> {
    v.as_str()
        .map(|s| s.trim().chars().take(max).collect::<String>())
        .filter(|s| !s.is_empty())
}

fn head_commit(wt: Option<&str>) -> Option<String> {
    let dir = wt.filter(|p| Path::new(p).is_dir())?;
    let mut c = Command::new("git");
    crate::git::git_env(c.args(["-C", dir, "rev-parse", "--short", "HEAD"]));
    crate::exec::stdout_ok(&mut c, Duration::from_secs(5))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn meta_files(dir: &Path) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut out: Vec<Value> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    out.sort_by_key(|v| v["createdMs"].as_i64().unwrap_or(0));
    out
}

pub fn list(ctx: &Ctx, task: &str) -> Res<Vec<Value>> {
    task_exists(ctx, task)?;
    Ok(meta_files(&task_dir(ctx, task)))
}

pub fn list_for(ctx: &Ctx, task: &str, pr: bool) -> Res<Value> {
    let mut proofs = list(ctx, task)?;
    let mut out = json!({});
    let on = crate::registry::Registry::open(&ctx.state_dir)
        .map(|r| pr_images(&r))
        .unwrap_or(false);
    let images = on && proofs.iter().any(|p| p["kind"] == "image");
    let known = if images {
        task_repo_private(ctx, task)
    } else {
        Some(None)
    };
    let private = known == Some(Some(true));
    if private {
        out["privateRepo"] = json!(true);
    }
    if !(pr && images && !private) {
        for p in proofs.iter_mut().filter_map(Value::as_object_mut) {
            p.remove("rawUrl");
        }
    }
    if pr && private {
        out["imageError"] = json!(PRIVATE_TEXT);
    } else if pr
        && images
        && proofs
            .iter()
            .any(|p| p["kind"] == "image" && p["rawUrl"].is_null())
    {
        out["imageError"] = json!(match known {
            Some(_) => UNPUBLISHED_TEXT,
            None => CHECKING_TEXT,
        });
    }
    out["markdown"] = json!(markdown(&proofs));
    out["proofs"] = json!(proofs);
    Ok(out)
}

pub fn publish_approved(ctx: &Ctx, task: &str) -> Option<String> {
    let on = crate::registry::Registry::open(&ctx.state_dir).is_ok_and(|r| pr_images(&r));
    let images = || {
        meta_files(&task_dir(ctx, task))
            .iter()
            .any(|p| p["kind"] == "image")
    };
    if !on || !images() {
        return None;
    }
    let until = Instant::now() + PUBLISH_LIMIT;
    let (_, e) = publish_images(ctx, task, until).err()?;
    if left(until).is_none() {
        return Some(format!(
            "publishing them took longer than {} s and was stopped",
            PUBLISH_LIMIT.as_secs()
        ));
    }
    Some(e.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub fn count(ctx: &Ctx, task: &str) -> usize {
    meta_files(&task_dir(ctx, task)).len()
}

fn evict(dir: &Path) {
    let mut all = meta_files(dir);
    let mut total: u64 = all.iter().map(|v| v["size"].as_u64().unwrap_or(0)).sum();
    while all.len() > MAX_COUNT || (total > MAX_BYTES && all.len() > 1) {
        let old = all.remove(0);
        total = total.saturating_sub(old["size"].as_u64().unwrap_or(0));
        remove_proof(dir, old["id"].as_str().unwrap_or(""));
    }
}

fn remove_proof(dir: &Path, id: &str) {
    if !plain_id(id) {
        return;
    }
    let meta = dir.join(format!("{id}.json"));
    if let Ok(v) = std::fs::read_to_string(&meta) {
        if let Some(f) = serde_json::from_str::<Value>(&v)
            .ok()
            .and_then(|v| v["file"].as_str().map(str::to_string))
            .filter(|f| plain_name(f))
        {
            let _ = std::fs::remove_file(dir.join(f));
        }
    }
    remove_thumbs(dir, id);
    let _ = std::fs::remove_file(meta);
}

fn remove_thumbs(dir: &Path, id: &str) {
    for ext in [THUMB_JPEG, THUMB_PNG] {
        let _ = std::fs::remove_file(dir.join(format!("{id}.{ext}")));
    }
}

fn plain_name(f: &str) -> bool {
    !f.is_empty() && !f.contains(['/', '\\', '\0']) && f != "." && f != ".."
}

struct New<'a> {
    task: &'a crate::tasks::Task,
    name: String,
    note: Option<String>,
    ext: &'a str,
    source: &'a str,
    url: Option<String>,
}

fn too_big() -> (u16, String) {
    (413, "a proof file may not exceed 8 MB".into())
}

fn record(ctx: &Ctx, n: New, from: &Path) -> Res<Value> {
    let (mime, kind) = mime_of(n.ext).ok_or_else(|| bad("unsupported file type"))?;
    let unreadable = |e: std::io::Error| (400, format!("{}: {e}", from.display()));
    let mut input = std::fs::File::open(from).map_err(unreadable)?;
    let size = input.metadata().map_err(unreadable)?.len();
    if size == 0 {
        return Err(bad("the file is empty"));
    }
    if size > MAX_FILE {
        return Err(too_big());
    }
    let mut head = Vec::new();
    (&mut input)
        .take(16)
        .read_to_end(&mut head)
        .map_err(unreadable)?;
    if !is_of_type(n.ext, &head) {
        return Err(bad(format!(
            "the content of the file is not {}: save it as a real png, jpg, gif, webp, webm or mp4 file with the matching extension",
            n.ext
        )));
    }
    let dir = task_dir(ctx, &n.task.id);
    crate::mkdir_private(&dir).map_err(|e| (500, format!("{}: {e}", dir.display())))?;
    let id = ulid(now_ms());
    let file = format!("{id}.{}", n.ext);
    let dest = dir.join(&file);
    let size = std::fs::File::create(&dest)
        .and_then(|mut out| {
            let mut all = head.as_slice().chain(input).take(MAX_FILE + 1);
            std::io::copy(&mut all, &mut out)
        })
        .map_err(|e| (500, format!("{}: {e}", dest.display())))?;
    if size > MAX_FILE {
        let _ = std::fs::remove_file(&dest);
        return Err(too_big());
    }
    let thumb = kind == "image" && make_thumb(&dest, &dir, &id);
    let at = now_ms();
    let mut v = json!({
        "id": id, "taskId": n.task.id, "name": n.name, "kind": kind, "mime": mime,
        "file": file, "size": size, "source": n.source, "createdMs": at,
        "createdAt": format_rfc3339(at),
    });
    if thumb {
        v["thumb"] = json!(true);
    }
    if let Some(note) = n.note {
        v["note"] = json!(note);
    }
    if let Some(u) = n.url {
        v["url"] = json!(u);
    }
    if let Some(c) = head_commit(n.task.worktree_path.as_deref()) {
        v["commit"] = json!(c);
    }
    let meta = dir.join(format!("{id}.json"));
    let tmp = dir.join(format!("{id}.json.tmp"));
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(v.to_string().as_bytes()))
        .and_then(|_| std::fs::rename(&tmp, &meta))
        .map_err(|e| {
            let _ = std::fs::remove_file(&dest);
            remove_thumbs(&dir, &id);
            (500, format!("{}: {e}", meta.display()))
        })?;
    evict(&dir);
    changed(ctx, n.task);
    Ok(v)
}

fn file_url(p: &Path) -> String {
    let mut out = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn thumb_page(img: &Path) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><body><pre id=o></pre><script>\
var i=new Image();i.onload=function(){{var W={THUMB_W},H={THUMB_H},c=document.createElement('canvas');c.width=W;c.height=H;\
var x=c.getContext('2d'),s=Math.max(W/i.width,H/i.height),w=i.width*s,h=i.height*s;\
x.fillStyle='#000';x.fillRect(0,0,W,H);x.drawImage(i,(W-w)/2,(H-h)/2,w,h);\
var u='',q=[0.7,0.5,0.35,0.2,0.1];for(var k=0;k<q.length;k++){{u=c.toDataURL('image/jpeg',q[k]);if(u.length<={THUMB_DATA_URL_MAX})break}}\
document.getElementById('o').textContent='OVERSEER-THUMB:'+u}};\
i.onerror=function(){{document.getElementById('o').textContent='ERR'}};i.src='{}'</script>",
        file_url(img)
    )
}

fn thumb_png_page(img: &Path) -> String {
    format!(
        "<!doctype html><meta charset=utf-8><body style=\"margin:0;background:#000\"><img src=\"{}\" style=\"display:block;width:100vw;height:100vh;object-fit:cover\">",
        file_url(img)
    )
}

fn thumb_args(cmd: &mut Command, work: &Path) {
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
        "--disable-dev-shm-usage",
    ])
    .arg(format!("--window-size={THUMB_W},{THUMB_H}"))
    .arg(format!(
        "--user-data-dir={}",
        work.join("profile").display()
    ))
    .env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
}

pub fn thumb_from_dom(dom: &[u8]) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(dom);
    let start = text.find(THUMB_MARK)? + THUMB_MARK.len();
    let end = text[start..]
        .find(['<', '"', ' '])
        .map_or(text.len(), |n| start + n);
    let bytes = crate::chat::base64(&text[start..end])?;
    (bytes.starts_with(&[0xFF, 0xD8]) && bytes.len() as u64 <= THUMB_MAX).then_some(bytes)
}

enum Jpeg {
    Got(Vec<u8>),
    Unreadable,
    Failed,
}

fn jpeg_thumb(bin: &Path, work: &Path, page: &Path) -> Jpeg {
    let mut cmd = Command::new(bin);
    thumb_args(&mut cmd, work);
    cmd.arg("--allow-file-access-from-files")
        .arg("--virtual-time-budget=5000")
        .arg("--dump-dom")
        .arg(file_url(page));
    match crate::exec::run_within(&mut cmd, THUMB_LIMIT) {
        Ok(out) if out.status.success() => {
            thumb_from_dom(&out.stdout).map_or(Jpeg::Unreadable, Jpeg::Got)
        }
        _ => Jpeg::Failed,
    }
}

fn png_thumb(bin: &Path, work: &Path, page: &Path, dest: &Path) -> bool {
    let shot = work.join(THUMB_PNG);
    let mut cmd = Command::new(bin);
    thumb_args(&mut cmd, work);
    cmd.arg(format!("--screenshot={}", shot.display()))
        .arg(file_url(page));
    crate::exec::run_within(&mut cmd, THUMB_LIMIT).is_ok_and(|o| o.status.success())
        && std::fs::metadata(&shot).is_ok_and(|m| m.len() > 0 && m.len() <= THUMB_INLINE_MAX * 4)
        && std::fs::rename(&shot, dest).is_ok()
}

fn make_thumb(src: &Path, dir: &Path, id: &str) -> bool {
    let Some(bin) = browser() else {
        return false;
    };
    let work = root_of(dir).join(format!(".capture-{}", ulid(now_ms())));
    if crate::mkdir_private(&work).is_err() {
        return false;
    }
    let page = work.join("thumb.html");
    let png_page = work.join("thumb-png.html");
    let ok = std::fs::write(&page, thumb_page(src)).is_ok()
        && match jpeg_thumb(&bin, &work, &page) {
            Jpeg::Got(bytes) => {
                std::fs::write(dir.join(format!("{id}.{THUMB_JPEG}")), bytes).is_ok()
            }
            Jpeg::Unreadable => {
                std::fs::write(&png_page, thumb_png_page(src)).is_ok()
                    && png_thumb(
                        &bin,
                        &work,
                        &png_page,
                        &dir.join(format!("{id}.{THUMB_PNG}")),
                    )
            }
            Jpeg::Failed => false,
        };
    let _ = std::fs::remove_dir_all(&work);
    ok
}

fn root_of(dir: &Path) -> PathBuf {
    dir.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn changed(ctx: &Ctx, t: &crate::tasks::Task) {
    crate::tasks::published(t, &ctx.config.station_id);
}

fn name_of(body: &Value, fallback: &str) -> String {
    clean_text(&body["name"], 80).unwrap_or_else(|| fallback.to_string())
}

pub fn attach(ctx: &Ctx, task: &str, body: &Value) -> Res<Value> {
    let t = task_exists(ctx, task)?;
    let raw = body["path"]
        .as_str()
        .filter(|p| !p.is_empty())
        .ok_or_else(|| bad("path required"))?;
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(bad("path must be absolute"));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if mime_of(&ext).is_none() {
        return Err(bad("a proof is a png, jpg, gif, webp, webm or mp4 file"));
    }
    if !path.is_file() {
        return Err(bad(format!("{raw}: no such file")));
    }
    let real = attachable(ctx, &t, path)?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("proof")
        .to_string();
    let _g = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    record(
        ctx,
        New {
            task: &t,
            name: name_of(body, &stem),
            note: clean_text(&body["note"], 500),
            ext: &ext,
            source: "attach",
            url: None,
        },
        &real,
    )
}

pub fn browser() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OVERSEER_PROOF_BROWSER").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    for d in std::env::split_paths(&path) {
        for b in BROWSERS {
            let p = d.join(b);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    MAC_BROWSERS
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .or_else(playwright_browser)
}

fn playwright_browser() -> Option<PathBuf> {
    let root = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::home().join(".cache/ms-playwright"));
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("chromium-"))
        })
        .collect();
    dirs.sort();
    dirs.iter().rev().find_map(|d| {
        ["chrome-linux64/chrome", "chrome-linux/chrome"]
            .iter()
            .map(|r| d.join(r))
            .find(|p| p.is_file())
    })
}

pub fn loopback_target(url: &str) -> Res<(String, u16)> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| bad("url must start with http:// or https://"))?;
    let port_default = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return Err(bad("url must start with http:// or https://")),
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or("");
    if auth.contains('@') {
        return Err(bad("url may not carry credentials"));
    }
    let (host, port) = if let Some(r) = auth.strip_prefix('[') {
        let (h, tail) = r.split_once(']').ok_or_else(|| bad("invalid url"))?;
        (h.to_string(), tail.strip_prefix(':'))
    } else {
        match auth.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (auth.to_string(), None),
        }
    };
    let port = match port {
        Some(p) => p.parse::<u16>().map_err(|_| bad("invalid port in url"))?,
        None => port_default,
    };
    if !host
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'))
    {
        return Err(bad("invalid host in url"));
    }
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host == "::1"
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|a| a.is_loopback());
    if !local {
        return Err(bad(
            "a proof captures the app you are developing: use a localhost url",
        ));
    }
    Ok((host, port))
}

fn dim(body: &Value, key: &str, lo: u64, hi: u64, def: u64) -> Res<u64> {
    match &body[key] {
        Value::Null => Ok(def),
        v => v
            .as_u64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(|| bad(format!("{key} must be between {lo} and {hi}"))),
    }
}

pub fn capture(ctx: &Ctx, task: &str, body: &Value) -> Res<Value> {
    let t = task_exists(ctx, task)?;
    let url = body["url"]
        .as_str()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| bad("url required"))?;
    let (host, port) = loopback_target(url)?;
    let width = dim(body, "width", 200, 3840, 1280)?;
    let height = dim(body, "height", 200, 4000, 800)?;
    let wait = dim(body, "waitMs", 0, 10_000, 1000)?;
    let scheme = match body["theme"].as_str() {
        None | Some("light") => "0",
        Some("dark") => "1",
        Some(_) => return Err(bad("theme must be light or dark")),
    };
    let up = (host.as_str(), port)
        .to_socket_addrs()
        .map(|mut a| a.any(|a| TcpStream::connect_timeout(&a, CONNECT_LIMIT).is_ok()))
        .unwrap_or(false);
    if !up {
        return Err((
            424,
            format!("nothing is listening on {host}:{port}: start the dev server first"),
        ));
    }
    let bin = browser().ok_or_else(|| {
        (
            424,
            "no Chromium-based browser found on this host: install Chromium or Chrome, or set OVERSEER_PROOF_BROWSER".to_string(),
        )
    })?;
    let _g = CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    let work = root(&ctx.state_dir).join(format!(".capture-{}", ulid(now_ms())));
    crate::mkdir_private(&work).map_err(|e| (500, format!("{}: {e}", work.display())))?;
    let shot = work.join("shot.png");
    let mut cmd = Command::new(&bin);
    cmd.args([
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-extensions",
    ])
    .arg(format!("--window-size={width},{height}"))
    .arg(format!("--virtual-time-budget={}", wait + 4000))
    .arg(format!("--blink-settings=preferredColorScheme={scheme}"))
    .arg(format!(
        "--user-data-dir={}",
        work.join("profile").display()
    ))
    .arg(format!("--screenshot={}", shot.display()))
    .arg("--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1, EXCLUDE [::1], EXCLUDE *.localhost")
    .arg("--disable-dev-shm-usage")
    .arg(url)
    .env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
    let limit = std::env::var("OVERSEER_PROOF_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(CAPTURE_LIMIT);
    let out = crate::exec::run_within(&mut cmd, limit);
    let result = match out {
        Err(crate::exec::RunError::Spawn(e)) => Err((500, format!("{}: {e}", bin.display()))),
        Err(crate::exec::RunError::TimedOut(_)) => Err((
            504,
            "the browser timed out: the page never finished loading".into(),
        )),
        Err(crate::exec::RunError::Wait(e)) => Err((500, e.to_string())),
        Ok(o) if !o.status.success() || !shot.is_file() => {
            let err = String::from_utf8_lossy(&o.stderr);
            let first = err
                .lines()
                .map(str::trim)
                .rfind(|l| l.contains("Page load failed"))
                .or_else(|| err.lines().map(str::trim).rfind(|l| !l.is_empty()))
                .unwrap_or("it produced no screenshot");
            Err((
                502,
                crate::dlog::redact(&format!("the browser failed: {first}")),
            ))
        }
        Ok(_) => record(
            ctx,
            New {
                task: &t,
                name: name_of(body, url),
                note: clean_text(&body["note"], 500),
                ext: "png",
                source: "capture",
                url: Some(url.to_string()),
            },
            &shot,
        ),
    };
    let _ = std::fs::remove_dir_all(&work);
    result
}

pub fn file(ctx: &Ctx, task: &str, id: &str) -> Res<Value> {
    task_exists(ctx, task)?;
    if !plain_id(id) {
        return Err((404, "no such proof".into()));
    }
    let dir = task_dir(ctx, task);
    let meta: Value = std::fs::read_to_string(dir.join(format!("{id}.json")))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or((404, "no such proof".to_string()))?;
    let name = meta["file"].as_str().filter(|f| plain_name(f));
    let mut bytes = Vec::new();
    name.and_then(|f| std::fs::File::open(dir.join(f)).ok())
        .and_then(|f| f.take(MAX_FILE).read_to_end(&mut bytes).ok())
        .ok_or((410, "the proof file is gone".to_string()))?;
    Ok(json!({
        "id": id, "mime": meta["mime"], "kind": meta["kind"], "data": base64(&bytes),
    }))
}

pub fn thumb(ctx: &Ctx, task: &str, id: &str) -> Res<Value> {
    task_exists(ctx, task)?;
    if !plain_id(id) {
        return Err((404, "no such proof".into()));
    }
    let dir = task_dir(ctx, task);
    let meta: Value = std::fs::read_to_string(dir.join(format!("{id}.json")))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or((404, "no such proof".to_string()))?;
    let own = [(THUMB_JPEG, "image/jpeg"), (THUMB_PNG, "image/png")]
        .into_iter()
        .map(|(ext, mime)| (dir.join(format!("{id}.{ext}")), mime.to_string()))
        .find(|(p, _)| p.is_file());
    let (path, mime) = if let Some(own) = own {
        own
    } else if meta["kind"] == "image"
        && meta["size"].as_u64().unwrap_or(u64::MAX) <= THUMB_INLINE_MAX
    {
        let f = meta["file"].as_str().filter(|f| plain_name(f));
        (
            dir.join(f.ok_or((404, "no such proof".to_string()))?),
            meta["mime"].as_str().unwrap_or("image/png").to_string(),
        )
    } else {
        return Ok(json!({"id": id, "none": true}));
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(THUMB_INLINE_MAX * 4).read_to_end(&mut bytes))
        .map_err(|_| (410, "the proof file is gone".to_string()))?;
    Ok(json!({"id": id, "mime": mime, "kind": "image", "data": base64(&bytes)}))
}

pub fn delete(ctx: &Ctx, task: &str, id: &str) -> Res<Value> {
    task_exists(ctx, task)?;
    if !plain_id(id) || !task_dir(ctx, task).join(format!("{id}.json")).is_file() {
        return Err((404, "no such proof".into()));
    }
    remove_proof(&task_dir(ctx, task), id);
    if let Ok(t) = task_exists(ctx, task) {
        changed(ctx, &t);
    }
    Ok(json!({"deleted": id}))
}

pub fn purge(ctx: &Ctx, task: &str) {
    if plain_id(task) {
        let _ = std::fs::remove_dir_all(task_dir(ctx, task));
    }
}

const PR_IMAGES_KEY: &str = "proofImagesInPr";
pub const PROOF_BRANCH: &str = "overseer-proofs";
const PUBLISH_LIMIT: Duration = Duration::from_secs(15);
const CLEANUP_LIMIT: Duration = Duration::from_secs(2);

fn left(until: Instant) -> Option<Duration> {
    until
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
}

fn lock_until(m: &'static Mutex<()>, until: Instant) -> Option<MutexGuard<'static, ()>> {
    loop {
        match m.try_lock() {
            Ok(g) => return Some(g),
            Err(TryLockError::Poisoned(e)) => return Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(left(until)?.min(Duration::from_millis(50)))
            }
        }
    }
}

static APPROVING: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub struct Approving(String);

pub fn approving(task: &str) -> Res<Approving> {
    let mut g = APPROVING.lock().unwrap_or_else(|e| e.into_inner());
    if g.iter().any(|t| t == task) {
        return Err((409, "an approval of this task is already running".into()));
    }
    g.push(task.to_string());
    Ok(Approving(task.to_string()))
}

impl Drop for Approving {
    fn drop(&mut self) {
        APPROVING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|t| t != &self.0);
    }
}

pub fn pr_images(reg: &crate::registry::Registry) -> bool {
    matches!(reg.get(PR_IMAGES_KEY), Ok(Some(v)) if v == "true")
}

pub fn set_pr_images(reg: &crate::registry::Registry, value: &Value) -> Res<bool> {
    let on = value
        .as_bool()
        .ok_or_else(|| bad("value must be a boolean"))?;
    reg.put(PR_IMAGES_KEY, if on { "true" } else { "false" })
        .map_err(|e| (500, e))?;
    Ok(on)
}

pub fn raw_base(remote: &str) -> Option<String> {
    if let Some(b) = std::env::var("OVERSEER_PROOF_RAW_BASE")
        .ok()
        .filter(|b| !b.is_empty())
    {
        return Some(b.trim_end_matches('/').to_string());
    }
    let r = remote.trim().trim_end_matches('/');
    let path = r
        .strip_prefix("git@github.com:")
        .or_else(|| r.strip_prefix("ssh://git@github.com/"))
        .or_else(|| r.strip_prefix("https://github.com/"))
        .or_else(|| r.strip_prefix("http://github.com/"))?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    let plain = |x: &str| {
        !x.is_empty()
            && x.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (plain(owner) && plain(repo))
        .then(|| format!("https://raw.githubusercontent.com/{owner}/{repo}/{PROOF_BRANCH}"))
}

fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-C")
        .arg(dir)
        .args(crate::git::own_settings(args))
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args);
    c
}

fn git_in(dir: &Path, args: &[&str], until: Instant) -> Result<String, String> {
    let mut c = git_command(dir, args);
    crate::git::git_env(&mut c);
    let out = crate::exec::output_within(&mut c, left(until).ok_or("no time left")?)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(crate::dlog::redact(
            String::from_utf8_lossy(&out.stderr).trim(),
        ))
    }
}

fn write_meta(dir: &Path, v: &Value) -> bool {
    let id = v["id"].as_str().unwrap_or("");
    let tmp = dir.join(format!("{id}.json.tmp"));
    std::fs::write(&tmp, v.to_string())
        .and_then(|_| std::fs::rename(&tmp, dir.join(format!("{id}.json"))))
        .is_ok()
}

static PUBLISH: Mutex<()> = Mutex::new(());

const PRIVATE_TEXT: &str = "the repository is private, so images pushed to a branch would not show in the pull request; the proof stays text only";
const UNPUBLISHED_TEXT: &str = "some proof images are not published: Overseer publishes them when the reviewer approves the task with Approve the PR or Merge the PR";
const CHECKING_TEXT: &str = "Overseer is still checking whether the repository is private, which decides if the proof images can be published: list the proofs again in a few seconds";
const PRIVATE_TTL: Duration = Duration::from_secs(600);
const UNKNOWN_TTL: Duration = Duration::from_secs(300);
const CHECK_LIMIT: Duration = Duration::from_secs(60);
const PRIVATE_LIMIT: Duration = Duration::from_secs(5);

type PrivacyCache = std::collections::HashMap<String, (Option<bool>, Instant)>;

static PRIVACY: Mutex<Option<PrivacyCache>> = Mutex::new(None);

fn proof_repo(t: &crate::tasks::Task) -> String {
    t.worktree_path
        .as_deref()
        .filter(|p| Path::new(p).is_dir())
        .unwrap_or(&t.project)
        .to_string()
}

pub fn parse_is_private(out: &str) -> Option<bool> {
    match out.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn ask_gh_private(repo: &str, limit: Duration) -> Option<bool> {
    let mut cmd = Command::new("gh");
    crate::git::gh_env(cmd.args(["repo", "view", "--json", "isPrivate", "-q", ".isPrivate"]))
        .current_dir(repo);
    let out = crate::exec::run_within(&mut cmd, limit).ok()?;
    out.status
        .success()
        .then(|| parse_is_private(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

fn fresh_privacy(repo: &str) -> Option<Option<bool>> {
    let g = PRIVACY.lock().unwrap_or_else(|e| e.into_inner());
    let (v, at) = g.as_ref()?.get(repo)?;
    let ttl = if v.is_some() {
        PRIVATE_TTL
    } else {
        UNKNOWN_TTL
    };
    (Instant::now().duration_since(*at) < ttl).then_some(*v)
}

fn store_privacy(repo: &str, v: Option<bool>) {
    PRIVACY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(repo.to_string(), (v, Instant::now()));
}

static ASKING: Mutex<()> = Mutex::new(());

fn repo_private(repo: &str, until: Instant) -> Option<bool> {
    if let Some(v) = fresh_privacy(repo) {
        return v;
    }
    let _g = lock_until(&ASKING, until)?;
    if let Some(v) = fresh_privacy(repo) {
        return v;
    }
    let v = ask_gh_private(repo, left(until)?.min(PRIVATE_LIMIT));
    if v.is_some() || left(until).is_some() {
        store_privacy(repo, v);
    }
    v
}

static REFRESHING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn repo_private_soon(t: &crate::tasks::Task, station: &str) -> Option<Option<bool>> {
    let repo = proof_repo(t);
    let known = fresh_privacy(&repo);
    if known.is_some() {
        return known;
    }
    {
        let mut run = REFRESHING.lock().unwrap_or_else(|e| e.into_inner());
        if run.contains(&repo) {
            return None;
        }
        run.push(repo.clone());
    }
    let (t, station) = (t.clone(), station.to_string());
    std::thread::spawn(move || {
        let v = repo_private(&repo, Instant::now() + CHECK_LIMIT);
        REFRESHING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|r| r != &repo);
        if v == Some(true) {
            crate::tasks::published(&t, &station);
        }
    });
    None
}

fn task_repo_private(ctx: &Ctx, task: &str) -> Option<Option<bool>> {
    let t = task_exists(ctx, task).ok()?;
    repo_private_soon(&t, &ctx.config.station_id)
}

fn publish_images(ctx: &Ctx, task: &str, until: Instant) -> Res<()> {
    let t = task_exists(ctx, task)?;
    let repo = proof_repo(&t);
    let remote = git_in(Path::new(&repo), &["remote", "get-url", "origin"], until)
        .map(|s| s.trim().to_string())
        .map_err(|_| {
            (
                424,
                "the project has no origin remote to publish proof images to".to_string(),
            )
        })?;
    let base = raw_base(&remote).ok_or_else(|| {
        (
            424,
            "proof images can only be published to a github.com remote".to_string(),
        )
    })?;
    if repo_private(&repo, until) == Some(true) {
        return Err((423, PRIVATE_TEXT.to_string()));
    }
    let dir = task_dir(ctx, task);
    let _g = lock_until(&PUBLISH, until)
        .ok_or_else(|| (504, "other proof images are being published".to_string()))?;
    let mut proofs = meta_files(&dir);
    let fresh: Vec<usize> = (0..proofs.len())
        .filter(|&i| proofs[i]["kind"] == "image" && proofs[i]["published"] != true)
        .collect();
    if !fresh.is_empty() {
        let work = root(&ctx.state_dir).join(format!(".publish-{}", ulid(now_ms())));
        crate::mkdir_private(&work).map_err(|e| (500, format!("{}: {e}", work.display())))?;
        let result = push_images(Path::new(&repo), &work, &dir, task, &proofs, &fresh, until);
        let _ = std::fs::remove_dir_all(&work);
        result.map_err(|e| (502, format!("could not publish the proof images: {e}")))?;
        for i in fresh {
            proofs[i]["published"] = json!(true);
        }
    }
    for p in proofs.iter_mut().filter(|p| p["published"] == true) {
        if let (Some(f), true) = (p["file"].as_str(), plain_id(task)) {
            let url = json!(format!("{base}/{task}/{f}"));
            if p["rawUrl"] != url {
                p["rawUrl"] = url;
                write_meta(&dir, p);
            }
        }
    }
    Ok(())
}

fn git_env_in(repo: &Path, index: &Path, args: &[&str], until: Instant) -> Result<String, String> {
    let mut c = git_command(repo, args);
    crate::git::git_env(&mut c)
        .env("GIT_INDEX_FILE", index)
        .env("GIT_AUTHOR_NAME", "Overseer")
        .env("GIT_AUTHOR_EMAIL", "overseer@localhost")
        .env("GIT_COMMITTER_NAME", "Overseer")
        .env("GIT_COMMITTER_EMAIL", "overseer@localhost");
    let out = crate::exec::output_within(&mut c, left(until).ok_or("no time left")?)?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let e = crate::dlog::redact(String::from_utf8_lossy(&out.stderr).trim());
        Err(if e.is_empty() {
            format!("git {} failed", args.first().unwrap_or(&""))
        } else {
            e
        })
    }
}

fn push_images(
    repo: &Path,
    work: &Path,
    dir: &Path,
    task: &str,
    proofs: &[Value],
    fresh: &[usize],
    until: Instant,
) -> Result<(), String> {
    let index = work.join("index");
    let tmp_ref = format!("refs/overseer/proofs-{}", ulid(now_ms()));
    let files = fresh
        .iter()
        .map(|&i| proofs[i]["file"].as_str().filter(|f| plain_name(f)))
        .collect::<Option<Vec<_>>>()
        .ok_or("a proof has no file")?;
    let push = || {
        let git = |args: &[&str]| git_env_in(repo, &index, args, until);
        let spec = format!("+refs/heads/{PROOF_BRANCH}:{tmp_ref}");
        let parent = git(&["fetch", "-q", "--no-tags", "origin", &spec])
            .and_then(|_| git(&["rev-parse", "--verify", &tmp_ref]))
            .ok();
        let _ = std::fs::remove_file(&index);
        if let Some(p) = &parent {
            git(&["read-tree", p])?;
        }
        for f in &files {
            let sha = git(&[
                "hash-object",
                "-w",
                "--no-filters",
                "--",
                &dir.join(f).to_string_lossy(),
            ])?;
            let entry = format!("100644,{sha},{task}/{f}");
            git(&["update-index", "--add", "--cacheinfo", &entry])?;
        }
        let tree = git(&["write-tree"])?;
        if let Some(p) = &parent {
            if git(&["rev-parse", &format!("{p}^{{tree}}")])? == tree {
                return Ok(());
            }
        }
        let msg = format!("proof images of task {task}");
        let mut args = vec!["commit-tree", "--no-gpg-sign", &tree, "-m", &msg];
        if let Some(p) = &parent {
            args.extend(["-p", p]);
        }
        let commit = git(&args)?;
        let to = format!("{commit}:refs/heads/{PROOF_BRANCH}");
        git(&["push", "-q", "--no-verify", "origin", &to]).map(|_| ())
    };
    let pushed = push().or_else(|_| push());
    let _ = git_env_in(
        repo,
        &index,
        &["update-ref", "-d", &tmp_ref],
        Instant::now() + CLEANUP_LIMIT,
    );
    pushed
}

pub fn markdown(proofs: &[Value]) -> String {
    let mut out = String::from("## Visual proof\n");
    for p in proofs {
        let name = p["name"].as_str().unwrap_or("proof");
        out.push_str(&format!("\n- **{name}**"));
        if let Some(c) = p["commit"].as_str() {
            out.push_str(&format!(" at `{c}`"));
        }
        if let Some(u) = p["url"].as_str() {
            out.push_str(&format!(", captured from {u}"));
        }
        if let Some(n) = p["note"].as_str() {
            out.push_str(&format!(": {n}"));
        }
        if let Some(u) = p["rawUrl"].as_str() {
            out.push_str(&format!("\n\n  ![{name}]({u})"));
        }
    }
    out.push('\n');
    out
}

pub fn sweep(state: &Path, now: std::time::SystemTime) {
    let Ok(rd) = std::fs::read_dir(root(state)) else {
        return;
    };
    let reg = crate::registry::Registry::open(state).ok();
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let stale = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > STALE);
        let orphan = !name.starts_with('.')
            && reg
                .as_ref()
                .is_some_and(|r| matches!(crate::tasks::get(r, &name), Err((404, _))));
        if ((name.starts_with(".capture-") || name.starts_with(".publish-")) && stale) || orphan {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(A[(n >> 18) as usize & 63] as char);
        s.push(A[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            A[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            A[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbnail_is_read_from_the_dumped_page() {
        let dom = b"<pre id=\"o\">OVERSEER-THUMB:data:image/jpeg;base64,/9j/4AAQ</pre>";
        assert_eq!(
            thumb_from_dom(dom),
            Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10])
        );
        assert_eq!(thumb_from_dom(b"<pre id=\"o\">ERR</pre>"), None);
        assert_eq!(thumb_from_dom(b""), None);
        assert_eq!(
            thumb_from_dom(b"OVERSEER-THUMB:data:image/jpeg;base64,AAAA</pre>"),
            None
        );
        let huge = format!(
            "{THUMB_MARK}/9j/{}</pre>",
            "A".repeat(THUMB_INLINE_MAX as usize * 2)
        );
        assert_eq!(thumb_from_dom(huge.as_bytes()), None);
        let over = format!(
            "{THUMB_MARK}/9j/{}</pre>",
            "A".repeat(THUMB_MAX as usize * 4 / 3 + 8)
        );
        assert_eq!(thumb_from_dom(over.as_bytes()), None);
    }

    #[test]
    fn the_thumbnail_page_covers_the_box_and_encodes_a_jpeg() {
        let page = thumb_page(Path::new("/tmp/a b.png"));
        assert!(page.contains("file:///tmp/a%20b.png"));
        assert!(page.contains("image/jpeg"));
        assert!(page.contains("W=480") && page.contains("H=304"));
    }

    #[test]
    fn the_privacy_answer_is_read_strictly() {
        assert_eq!(parse_is_private("true\n"), Some(true));
        assert_eq!(parse_is_private(" false "), Some(false));
        assert_eq!(parse_is_private(""), None);
        assert_eq!(parse_is_private("[]"), None);
        assert_eq!(parse_is_private("TRUE"), None);
    }

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"hello"), "aGVsbG8=");
    }

    #[test]
    fn only_loopback_http_urls_are_captured() {
        assert_eq!(
            loopback_target("http://localhost:5173/a?b=1").unwrap(),
            ("localhost".into(), 5173)
        );
        assert_eq!(
            loopback_target("https://127.0.0.1/").unwrap(),
            ("127.0.0.1".into(), 443)
        );
        assert_eq!(
            loopback_target("http://[::1]:3000").unwrap(),
            ("::1".into(), 3000)
        );
        assert_eq!(loopback_target("http://app.localhost:80").unwrap().1, 80);
        for u in [
            "http://example.com",
            "ftp://localhost",
            "localhost:3000",
            "http://u:p@localhost/",
            "http://localhost:99999",
            "http://127.0.0.1.evil.com",
            "http://evil.com\\.localhost:8080/",
            "file:///etc/passwd",
        ] {
            assert!(loopback_target(u).is_err(), "{u}");
        }
    }

    #[test]
    fn markdown_lists_each_proof() {
        let m = markdown(&[
            json!({"name": "home", "commit": "abc123", "url": "http://localhost:1", "note": "ok"}),
            json!({"name": "bare"}),
        ]);
        assert!(m.starts_with("## Visual proof\n"));
        assert!(m.contains("- **home** at `abc123`, captured from http://localhost:1: ok"));
        assert!(m.contains("- **bare**\n"));
    }

    #[test]
    fn a_file_type_is_read_from_its_first_bytes() {
        let real: [(&str, &[u8]); 7] = [
            ("png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"),
            ("jpg", &[0xFF, 0xD8, 0xFF, 0xE0]),
            ("jpeg", &[0xFF, 0xD8, 0xFF, 0xDB]),
            ("gif", b"GIF89a"),
            ("webp", b"RIFF\x10\0\0\0WEBPVP8 "),
            ("webm", &[0x1A, 0x45, 0xDF, 0xA3]),
            ("mp4", b"\0\0\0\x20ftypisom"),
        ];
        for (ext, head) in real {
            assert!(mime_of(ext).is_some() && is_of_type(ext, head), "{ext}");
            assert!(!is_of_type(ext, b"plain text file"), "{ext}");
            assert!(!is_of_type(ext, b""), "{ext}");
        }
        assert!(!is_of_type("png", &[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(!is_of_type("webp", b"RIFF\x10\0\0\0WAVE"));
    }

    #[test]
    fn mime_covers_images_and_videos() {
        assert_eq!(mime_of("png"), Some(("image/png", "image")));
        assert_eq!(mime_of("mp4"), Some(("video/mp4", "video")));
        assert_eq!(mime_of("exe"), None);
    }

    #[test]
    fn ids_and_names_are_plain() {
        assert!(plain_id("01ABC-d"));
        assert!(!plain_id("../x") && !plain_id("") && !plain_id("a/b"));
        assert!(plain_name("a.png") && !plain_name("../a") && !plain_name(".."));
    }

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("proof-unit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn seed(dir: &Path, id: &str, size: u64, at: i64) {
        std::fs::write(dir.join(format!("{id}.png")), b"x").unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            json!({"id": id, "file": format!("{id}.png"), "size": size, "createdMs": at})
                .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn eviction_drops_the_oldest_by_bytes_but_keeps_the_newest() {
        let d = tmp("bytes");
        seed(&d, "a", MAX_BYTES / 2 + 1, 1);
        seed(&d, "b", MAX_BYTES / 2 + 1, 2);
        seed(&d, "c", MAX_BYTES / 2 + 1, 3);
        evict(&d);
        let left: Vec<_> = meta_files(&d).iter().map(|v| v["id"].clone()).collect();
        assert_eq!(left, vec![json!("c")]);
        assert!(!d.join("a.png").exists() && !d.join("b.json").exists());
        assert!(d.join("c.png").exists());
    }

    #[test]
    fn removing_a_proof_ignores_ids_and_file_names_that_escape() {
        let d = tmp("escape");
        std::fs::write(d.join("keep.txt"), b"k").unwrap();
        std::fs::write(
            d.join("p.json"),
            json!({"id": "p", "file": "../keep.txt"}).to_string(),
        )
        .unwrap();
        remove_proof(&d, "p");
        remove_proof(&d, "../p");
        assert!(d.join("keep.txt").exists());
        assert!(!d.join("p.json").exists());
    }

    #[test]
    fn sweep_removes_orphans_and_old_capture_scratch_but_not_fresh_work() {
        let state = tmp("sweep");
        let r = root(&state);
        for n in ["orphan", ".capture-old"] {
            std::fs::create_dir_all(r.join(n)).unwrap();
        }
        sweep(&state, std::time::SystemTime::now());
        assert!(!r.join("orphan").exists());
        assert!(r.join(".capture-old").exists());
        sweep(
            &state,
            std::time::SystemTime::now() + STALE + Duration::from_secs(60),
        );
        assert!(!r.join(".capture-old").exists());
    }

    #[test]
    fn dimensions_are_bounded() {
        let b = json!({"w": 5, "ok": 300});
        assert!(dim(&b, "w", 200, 3840, 1280).is_err());
        assert_eq!(dim(&b, "ok", 200, 3840, 1280), Ok(300));
        assert_eq!(dim(&b, "missing", 200, 3840, 1280), Ok(1280));
    }
}
