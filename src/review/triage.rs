use super::diff::{File, Hunk};
use super::lang::{self, Lang, Markup};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const LOW_RISK: &[&str] = &[
    "move",
    "format",
    "imports",
    "ident",
    "rename",
    "generated",
    "comment",
];
const RESIDUAL: &[&str] = &["logic", "test", "unknown"];
const CACHE_CAP: usize = 512;
const CACHE_LINES: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Tag {
    pub kind: &'static str,
    pub from: usize,
    pub to: usize,
    pub refer: Option<(String, usize)>,
    pub sig: bool,
}

impl Tag {
    pub fn to_json(&self) -> Value {
        let mut v = json!({"kind": self.kind, "from": self.from, "to": self.to});
        if let Some((path, hunk)) = &self.refer {
            v["ref"] = json!({"path": path, "hunk": hunk});
        }
        if self.sig {
            v["sig"] = json!(true);
        }
        v
    }
}

#[derive(Clone, Debug, Default)]
pub struct FileTriage {
    pub risk: u32,
    pub residual: usize,
    pub sig: usize,
    pub hunks: Vec<Vec<Tag>>,
}

impl FileTriage {
    pub fn annotate(&self, mut v: Value) -> Value {
        v["risk"] = json!(self.risk);
        v["residual"] = json!(self.residual);
        if let Some(hs) = v["hunks"].as_array_mut() {
            for (h, tags) in hs.iter_mut().zip(&self.hunks) {
                h["tags"] = tags.iter().map(Tag::to_json).collect();
            }
        }
        v
    }
}

#[derive(Clone, Debug, Default)]
pub struct Triage {
    pub files: Vec<FileTriage>,
    pub changed: usize,
    pub by_kind: BTreeMap<&'static str, usize>,
    pub low_risk_pct: u32,
}

impl Triage {
    pub fn to_json(&self) -> Value {
        json!({"changed": self.changed, "byKind": self.by_kind, "lowRiskPct": self.low_risk_pct})
    }
}

#[derive(Clone, Debug, Default)]
struct L {
    change: bool,
    add: bool,
    block: usize,
    norm: u64,
    alnum: usize,
    early: Option<&'static str>,
    late: &'static str,
    sig: bool,
    pair: Option<Box<(String, String)>>,
    annotation: [bool; 2],
}

#[derive(Debug, Default)]
struct Local {
    generated: bool,
    hunks: Vec<Vec<L>>,
}

type Cache = HashMap<String, Arc<Local>>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn norm(s: &str) -> (u64, usize) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let (mut any, mut alnum) = (false, 0);
    for b in s.bytes().filter(|b| !b.is_ascii_whitespace()) {
        any = true;
        alnum += (b.is_ascii_alphanumeric() || b >= 0x80) as usize;
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    (if any { h } else { 0 }, alnum)
}

fn tokens(s: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut end = i + c.len_utf8();
        if lang::is_ident(c) {
            while let Some(&(j, d)) = it.peek() {
                if !lang::is_ident(d) {
                    break;
                }
                end = j + d.len_utf8();
                it.next();
            }
        }
        out.push(&s[i..end]);
    }
    out
}

fn squeeze(text: &str) -> String {
    respace(text, |gap, out, c, _| {
        let glued = |c: char| "+-*/&|<>=!?.%^:".contains(c);
        !gap.is_empty() && glued(c) && out.ends_with(glued)
    })
}

fn squeeze_markup(text: &str, markup: Markup) -> String {
    respace(text, |gap, out, c, in_tag| {
        let newline = gap.contains('\n');
        let dropped = in_tag
            || out.ends_with('{')
            || c == '}'
            || (markup == Markup::Jsx
                && newline
                && (out.ends_with(['>', '}']) || matches!(c, '<' | '{')))
            || (out.ends_with("?>") && gap == "\n");
        !dropped
    })
}

fn respace(text: &str, keep: impl Fn(&str, &str, char, bool) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut gap: Option<usize> = None;
    let mut tag: Option<i32> = None;
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        if c.is_whitespace() {
            gap.get_or_insert(i);
            continue;
        }
        let words = lang::is_ident(c) && out.ends_with(lang::is_ident);
        let opens = c == '<' && (gap.is_some() || !out.ends_with(lang::is_ident));
        if let Some(from) = gap.take() {
            if !out.is_empty() && (words || keep(&text[from..i], &out, c, tag == Some(0))) {
                out.push(' ');
            }
        }
        if opens && tag.is_none() && text[i + 1..].starts_with(char::is_alphabetic) {
            tag = Some(0);
        } else if let Some(depth) = &mut tag {
            match c {
                '{' => *depth += 1,
                '}' => *depth -= 1,
                '>' if *depth == 0 && !out.ends_with('=') => tag = None,
                _ => {}
            }
        }
        if matches!(c, '"' | '\'' | '`') {
            quote = Some(c);
        }
        out.push(c);
    }
    out
}

fn same_spacing(path: &str, a: &str, b: &str) -> bool {
    let markup = lang::markup(path);
    if markup == Markup::None || (lang::statement(path, a) && lang::statement(path, b)) {
        squeeze(a) == squeeze(b)
    } else {
        squeeze_markup(a, markup) == squeeze_markup(b, markup)
    }
}

fn indent(s: &str) -> &str {
    &s[..s.len() - s.trim_start().len()]
}

fn maybe_regex(s: &str) -> bool {
    s.match_indices('/').any(|(i, _)| {
        let next = s[i + 1..].chars().next();
        let before = s[..i].trim_end();
        next.is_some_and(|c| !"/*>".contains(c))
            && (before.is_empty()
                || before.ends_with(|c| "(,=:[!&|?{};>".contains(c))
                || before.ends_with("return"))
    })
}

fn same_code(path: &str, a: &str, b: &str, strict: bool) -> bool {
    if strict && indent(a) != indent(b) {
        return false;
    }
    let exact = !lang::free_spacing(path)
        || a.trim_start().starts_with('#')
        || (matches!(lang::of(path), Lang::Ts | Lang::Svelte) && maybe_regex(a));
    if exact {
        a.trim_start() == b.trim_start()
    } else {
        same_spacing(path, a, b)
    }
}

fn rewrapped(path: &str, old: &[&str], new: &[&str]) -> bool {
    let lg = lang::of(path);
    let bound = |l: &&str| {
        let t = l.trim_end();
        let word = t.rsplit(|c| !lang::is_ident(c)).next().unwrap_or("");
        matches!(word, "return" | "break" | "continue" | "throw" | "yield")
            || ["//", "#", "--", "++"].iter().any(|m| t.contains(m))
            || (matches!(lg, Lang::Ts | Lang::Svelte) && maybe_regex(t))
    };
    let open = |ls: &[&str]| {
        let mut depth = 0i32;
        let mut tag = false;
        ls.windows(2).any(|w| {
            for c in w[0].chars() {
                match c {
                    '(' | '[' => depth += 1,
                    ')' | ']' => depth -= 1,
                    '{' | '}' => depth = 0,
                    _ => {}
                }
            }
            let (a, b) = (w[0].trim(), w[1].trim_start());
            let mut head = a.chars();
            tag |= head.next() == Some('<') && head.next().is_some_and(char::is_alphabetic);
            tag &= !a.ends_with('>') || a.ends_with("=>");
            depth <= 0
                && !tag
                && !a.ends_with(|c| "([{,;=+-*/&|?:<>.!%".contains(c))
                && !b.starts_with(|c| ")]}.,?:;&|=+-*/%<>".contains(c))
        })
    };
    let joined = matches!(lg, Lang::Rust | Lang::Dart) || (!open(old) && !open(new));
    joined
        && !old.iter().chain(new).any(bound)
        && same_spacing(path, &old.join("\n"), &new.join("\n"))
}

fn spans_lines(h: &Hunk) -> bool {
    h.lines.iter().any(|l| {
        let t = l.text.replace("\\\"", "").replace("\\`", "");
        t.contains("\"\"\"")
            || t.contains("'''")
            || t.matches('`').count() % 2 == 1
            || t.matches('"').count() % 2 == 1
    })
}

fn comments(lg: Lang, h: &Hunk, literal: bool) -> Vec<bool> {
    let whole = |i: usize| {
        let t = h.lines[i].text.trim();
        let marks: &[&str] = if lg == Lang::Python {
            &["\"\"\"", "'''"]
        } else {
            &["/*", "<!--"]
        };
        let Some(open) = marks.iter().find(|m| t.starts_with(**m)) else {
            return !t.starts_with("*/") && !t.starts_with("-->");
        };
        if lg != Lang::Python {
            return t.ends_with("*/") || t.ends_with("-->");
        }
        let l = &h.lines[i];
        let first = l.old.or(l.new) == Some(1);
        let after_def = h.lines[..i]
            .iter()
            .rev()
            .filter(|p| p.kind == l.kind || p.kind == "ctx")
            .map(|p| p.text.trim())
            .find(|p| !p.is_empty())
            .is_some_and(|p| {
                p.ends_with(':')
                    && ["def ", "async def ", "class ", ")"]
                        .iter()
                        .any(|k| p.starts_with(k))
            });
        t.len() >= 6 && t.ends_with(*open) && (first || after_def)
    };
    let mut out: Vec<bool> = h
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            lg.is_comment(&l.text)
                && whole(i)
                && !(literal && l.text.trim_start().starts_with(['#', '/']))
                && !lang::directive(&l.text)
        })
        .collect();
    if literal || lg == Lang::Python || lg == Lang::Doc || lg == Lang::Other {
        return out;
    }
    for skip in ["del", "add"] {
        let side: Vec<usize> = (0..h.lines.len())
            .filter(|&i| h.lines[i].kind != skip)
            .collect();
        let text = |i: usize| h.lines[i].text.trim();
        let inner = |i: usize| h.lines[i].kind != "ctx" || lg.in_block(text(i));
        let mut from = side
            .iter()
            .position(|&i| !lg.in_block(text(i)) || text(i).contains("*/"))
            .filter(|&k| text(side[k]).contains("*/") && !text(side[k]).starts_with("/*"))
            .map(|_| 0);
        let headless = from.is_some();
        for (k, &i) in side.iter().enumerate() {
            let t = text(i);
            let close = match from {
                None => {
                    if t.starts_with("/*") || t.starts_with("<!--") {
                        from = Some(k);
                    } else {
                        continue;
                    }
                    if t.starts_with("/*") {
                        "*/"
                    } else {
                        "-->"
                    }
                }
                Some(s) if text(side[s]).starts_with("<!--") => "-->",
                Some(_) => "*/",
            };
            let Some((_, after)) = t.split_once(close) else {
                continue;
            };
            let s = from.take().unwrap_or(k);
            let headless = headless && s == 0 && !text(side[0]).starts_with("/*");
            let body = &side[s..=k];
            let clean = after.trim().is_empty()
                && body
                    .iter()
                    .all(|&j| !lang::directive(text(j)) && (j == side[s] || j == i || inner(j)));
            for &j in body.iter().filter(|_| clean) {
                out[j] = !headless || lg.in_block(text(j)) && !text(j).contains("*/");
            }
        }
        if let Some(s) = from {
            for &j in side[s..]
                .iter()
                .take_while(|&&j| j == side[s] || lg.in_block(text(j)))
            {
                out[j] |= lg.in_block(text(j)) && h.lines[side[s]].kind == "ctx";
            }
        }
    }
    out
}

fn renamed_ident(old: &str, new: &str) -> Option<(String, String)> {
    let (a, b) = (tokens(old), tokens(new));
    if a.len() != b.len() {
        return None;
    }
    let mut diff = a.iter().zip(&b).filter(|(x, y)| x != y);
    let (x, y) = diff.next()?;
    let word = |t: &str| lang::ident(t).is_some_and(|n| n.len() == t.len());
    (diff.next().is_none() && word(x) && word(y)).then(|| (x.to_string(), y.to_string()))
}

fn local(f: &File) -> Local {
    let lg = lang::of(&f.path);
    let head: Vec<&str> = f
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.kind == "ctx" && l.old.is_some_and(|n| n <= 5))
        .map(|l| l.text.as_str())
        .collect();
    let generated = lang::generated(&f.path, &head);
    let test = lang::test_path(&f.path);
    let strict = lang::indent_matters(&f.path);
    let mut hunks = vec![];
    let mut block = 0;
    for h in &f.hunks {
        let mut ls: Vec<L> = Vec::with_capacity(h.lines.len());
        let mut prev_ctx = true;
        let literal = spans_lines(h);
        let comment = comments(lg, h, literal);
        for (l, comment) in h.lines.iter().zip(comment) {
            let change = l.kind != "ctx";
            if change && prev_ctx {
                block += 1;
            }
            prev_ctx = !change;
            let (n, alnum) = norm(&l.text);
            let late = if !change {
                ""
            } else if generated {
                "generated"
            } else if test {
                "test"
            } else if lg == Lang::Doc || comment {
                "comment"
            } else {
                "logic"
            };
            ls.push(L {
                change,
                add: l.kind == "add",
                block,
                norm: n,
                alnum,
                early: (change && n == 0 && !literal).then_some("format"),
                late,
                sig: late == "logic" && lg.def(&l.text).is_some(),
                pair: None,
                annotation: [false; 2],
            });
        }
        for side in [false, true] {
            let mut depth = 0;
            for (l, line) in ls.iter_mut().zip(&h.lines) {
                if l.change && l.add != side {
                    continue;
                }
                let marks = l.late != "comment" && lang::annotation(&f.path, &line.text);
                if depth == 0 && !marks {
                    continue;
                }
                let inside = depth > 0;
                depth = (depth + lang::open_brackets(&line.text)).max(0);
                let declares =
                    line.text.trim_end().ends_with([';', '{', '}']) && !line.text.contains("//");
                l.annotation[side as usize] = inside || depth > 0 || !declares;
            }
        }
        let changed: Vec<usize> = (0..ls.len()).filter(|&i| ls[i].change).collect();
        let only_imports = !changed.is_empty()
            && changed
                .iter()
                .all(|&i| ls[i].norm == 0 || lg.is_import(&h.lines[i].text));
        if only_imports {
            let set = |add: bool| {
                let mut v: Vec<String> = changed
                    .iter()
                    .filter(|&&i| ls[i].add == add && ls[i].norm != 0)
                    .map(|&i| {
                        let t = &h.lines[i].text;
                        let at = if strict { indent(t) } else { "" };
                        format!("{at}{}", squeeze(t))
                    })
                    .collect();
                v.sort_unstable();
                v
            };
            let dels = set(false);
            if !dels.is_empty() && dels == set(true) {
                for &i in &changed {
                    ls[i].early = Some("imports");
                }
            }
        }
        let mut i = 0;
        while i < ls.len() {
            if !ls[i].change {
                i += 1;
                continue;
            }
            let start = i;
            while i < ls.len() && ls[i].change {
                i += 1;
            }
            let dels: Vec<usize> = (start..i).filter(|&k| !ls[k].add).collect();
            let adds: Vec<usize> = (start..i).filter(|&k| ls[k].add).collect();
            let texts = |v: &[usize]| -> Vec<&str> {
                v.iter().map(|&k| h.lines[k].text.as_str()).collect()
            };
            if literal {
                continue;
            }
            if !strict
                && lang::free_spacing(&f.path)
                && !dels.is_empty()
                && !adds.is_empty()
                && rewrapped(&f.path, &texts(&dels), &texts(&adds))
            {
                for l in &mut ls[start..i] {
                    l.early.get_or_insert("format");
                }
                continue;
            }
            if dels.len() == adds.len() {
                for (&d, &a) in dels.iter().zip(&adds) {
                    let (old, new) = (&h.lines[d].text, &h.lines[a].text);
                    if ls[d].norm == ls[a].norm && same_code(&f.path, old, new, strict) {
                        ls[d].early.get_or_insert("format");
                        ls[a].early.get_or_insert("format");
                    } else if let Some(p) = renamed_ident(old, new) {
                        ls[d].pair = Some(Box::new(p.clone()));
                        ls[a].pair = Some(Box::new(p));
                    }
                }
            }
        }
        hunks.push(ls);
    }
    Local { generated, hunks }
}

fn locals(files: &[File]) -> Vec<Arc<Local>> {
    let keys: Vec<String> = files.iter().map(File::hash).collect();
    let hits: Vec<Option<Arc<Local>>> = {
        let g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        keys.iter()
            .map(|k| g.as_ref().and_then(|m| m.get(k).cloned()))
            .collect()
    };
    let out: Vec<Arc<Local>> = files
        .iter()
        .zip(hits)
        .map(|(f, h)| h.unwrap_or_else(|| Arc::new(local(f))))
        .collect();
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    let fresh: Vec<(&String, &Arc<Local>)> = keys
        .iter()
        .zip(&out)
        .filter(|(k, _)| !m.contains_key(*k))
        .collect();
    let need = fresh.iter().map(|(_, l)| l.weight()).sum::<usize>();
    let mut total = m.values().map(|l| l.weight()).sum::<usize>();
    if m.len() + fresh.len() > CACHE_CAP || total + need > CACHE_LINES {
        let live: HashSet<&String> = keys.iter().collect();
        let stale: Vec<String> = m.keys().filter(|k| !live.contains(k)).cloned().collect();
        for k in stale {
            if m.len() + fresh.len() <= CACHE_CAP && total + need <= CACHE_LINES {
                break;
            }
            if let Some(l) = m.remove(&k) {
                total -= l.weight();
            }
        }
    }
    for (k, l) in fresh {
        let w = l.weight();
        if m.len() < CACHE_CAP && total + w <= CACHE_LINES {
            m.insert(k.clone(), l.clone());
            total += w;
        }
    }
    out
}

impl Local {
    fn weight(&self) -> usize {
        1 + self.hunks.iter().map(Vec::len).sum::<usize>()
    }
}

#[cfg(test)]
fn cache_len() -> usize {
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map_or(0, HashMap::len)
}

type Loc = (usize, usize, usize);

fn moves(files: &[File], ls: &[Arc<Local>]) -> HashMap<Loc, Loc> {
    let text = |(f, h, l): Loc| files[f].hunks[h].lines[l].text.as_str();
    let strict: Vec<bool> = files
        .iter()
        .map(|f| lang::indent_matters(&f.path))
        .collect();
    let langs: Vec<Lang> = files.iter().map(|f| lang::of(&f.path)).collect();
    let remark = |(f, h, l): Loc| {
        let t = text((f, h, l)).trim_start();
        ls[f].hunks[h][l].late == "comment"
            || langs[f].is_comment(t)
            || langs[f].in_block(t)
            || (langs[f] == Lang::Other && ["//", "/*", "*"].iter().any(|m| t.starts_with(m)))
    };
    let side = |(f, h, l): Loc| ls[f].hunks[h][l].add as usize;
    let whole = |(f, h, start): Loc, last: usize| {
        let mut top = None;
        (start..=last)
            .map(|i| (f, h, i))
            .filter(|&at| {
                let l = &ls[f].hunks[h][at.2];
                l.alnum > 0 && !remark(at) && !l.annotation[side(at)]
            })
            .all(|at| {
                let l = text(at);
                let t = l.trim_start();
                let Some(top) = top else {
                    top = Some(indent(l).len());
                    return lang::movable(langs[f], l);
                };
                (indent(l).len() >= top && t.starts_with([')', '}']))
                    || t.starts_with("where")
                    || indent(l).len() > top
                    || lang::movable(langs[f], l)
            })
    };
    let unattached = |(f, h, start): Loc, last: usize| {
        let mut cut = None;
        for i in (start..=last).rev() {
            let l = &ls[f].hunks[h][i];
            if l.annotation[side((f, h, i))] {
                cut = Some(i);
            } else if l.norm != 0 && !remark((f, h, i)) {
                break;
            }
        }
        cut
    };
    const REACH: usize = 64;
    let below = |(f, h, last): Loc| -> Vec<u64> {
        let (hunk, side) = (&ls[f].hunks[h], side((f, h, last)));
        let more = (last + 1..hunk.len())
            .take_while(|&k| hunk[k].change && hunk[k].add as usize == side)
            .take(REACH);
        more.filter(|&k| hunk[k].norm != 0 && !remark((f, h, k)))
            .take_while(|&k| hunk[k].annotation[side])
            .map(|k| hunk[k].norm)
            .collect()
    };
    let left_behind = |(f, h, start): Loc, last: usize| {
        let (hunk, side) = (&ls[f].hunks[h], side((f, h, start)));
        let own = |&k: &usize| !hunk[k].change || hunk[k].add as usize == side;
        let (mut found, mut kept) = (vec![], false);
        for (n, k) in (0..start).rev().filter(own).enumerate() {
            if n == REACH {
                return true;
            }
            if hunk[k].annotation[side] {
                found.push(hunk[k].norm);
                kept |= !hunk[k].change;
            } else if hunk[k].norm != 0 && !remark((f, h, k)) {
                break;
            }
        }
        found.reverse();
        kept && found != below((f, h, last))
    };
    let step = |(f, h, l): Loc, back: bool| -> Option<Loc> {
        let hunk = &ls[f].hunks[h];
        let mut k = l;
        loop {
            k = if back { k.checked_sub(1)? } else { k + 1 };
            let x = hunk.get(k)?;
            if x.block != hunk[l].block || !x.change || x.add != hunk[l].add {
                return None;
            }
            if x.norm != 0 {
                return Some((f, h, k));
            }
        }
    };
    let same = |a: Loc, b: Loc| {
        let norm = |(f, h, l): Loc| ls[f].hunks[h][l].norm;
        norm(a) == norm(b) && same_code(&files[b.0].path, text(a), text(b), strict[b.0])
    };
    let neutral = |l: &L| l.norm == 0 || l.alnum == 0;
    let mut seen: [HashMap<u64, Vec<(Loc, usize)>>; 2] = Default::default();
    for (fi, f) in ls.iter().enumerate().filter(|(_, f)| !f.generated) {
        for (hi, h) in f.hunks.iter().enumerate() {
            for (li, l) in h
                .iter()
                .enumerate()
                .filter(|(_, l)| l.change && !neutral(l))
            {
                let v = seen[l.add as usize].entry(l.norm).or_default();
                if v.len() < 2 && v.iter().all(|&((f2, _, _), b)| (f2, b) != (fi, l.block)) {
                    v.push(((fi, hi, li), l.block));
                }
            }
        }
    }
    let mut out = HashMap::new();
    for (fi, f) in ls.iter().enumerate() {
        for (hi, h) in f.hunks.iter().enumerate() {
            let other = |li: usize| -> Option<Loc> {
                let l = &h[li];
                seen[!l.add as usize]
                    .get(&l.norm)?
                    .iter()
                    .find(|&&(loc, b)| {
                        (loc.0, b) != (fi, l.block)
                            && same_code(&files[fi].path, text(loc), text((fi, hi, li)), strict[fi])
                    })
                    .map(|&(loc, _)| loc)
            };
            let mut k = 0;
            while k < h.len() {
                if !h[k].change || neutral(&h[k]) {
                    k += 1;
                    continue;
                }
                let Some(mut from) = other(k) else {
                    k += 1;
                    continue;
                };
                let (mut start, mut last) = (k, k);
                let (mut lines, mut alnum) = (1, h[k].alnum);
                while let (Some(a), Some(b)) = (step(from, false), step((fi, hi, last), false)) {
                    if !same(a, b) {
                        break;
                    }
                    (from, last) = (a, b.2);
                    lines += !neutral(&h[last]) as usize;
                    alnum += h[last].alnum;
                }
                k = last + 1;
                if let Some(cut) = unattached((fi, hi, start), last) {
                    if cut == start {
                        continue;
                    }
                    last = cut - 1;
                    let kept = h[start..=last].iter().filter(|l| !neutral(l));
                    (lines, alnum) = kept.fold((0, 0), |(n, a), l| (n + 1, a + l.alnum));
                }
                let Some(mut first) = other(start) else {
                    continue;
                };
                if !(lines >= 3 || alnum >= 20) || (first.0 == fi && !whole((fi, hi, start), last))
                {
                    continue;
                }
                while let (Some(a), Some(b)) = (step(first, true), step((fi, hi, start), true)) {
                    if !neutral(&h[b.2]) || !same(a, b) || out.contains_key(&b) {
                        break;
                    }
                    (first, start) = (a, b.2);
                }
                if left_behind((fi, hi, start), last) {
                    continue;
                }
                let side = h[last].add;
                while h
                    .get(last + 1)
                    .is_some_and(|l| l.change && l.add == side && l.norm == 0)
                {
                    last += 1;
                }
                k = k.max(last + 1);
                for l in start..=last {
                    out.insert((fi, hi, l), first);
                }
            }
        }
    }
    out
}

pub fn analyze(files: &[File]) -> Triage {
    let ls = locals(files);
    let moved = moves(files, &ls);
    let mut pairs: HashMap<&(String, String), Vec<(usize, usize)>> = HashMap::new();
    let mut declared: HashSet<(Option<usize>, &(String, String))> = HashSet::new();
    for (fi, f) in ls.iter().enumerate() {
        for (hi, h) in f.hunks.iter().enumerate() {
            for (li, l) in h.iter().enumerate() {
                let Some(p) = l.pair.as_ref() else { continue };
                let name = if l.add { &p.1 } else { &p.0 };
                let text = &files[fi].hunks[hi].lines[li].text;
                let lg = lang::of(&files[fi].path);
                if lang::item(lg, text).is_some_and(|n| n == *name) {
                    declared.insert((None, p));
                } else if lang::declares(lg, text, name) {
                    declared.insert((Some(fi), p));
                }
                let v = pairs.entry(p).or_default();
                if !v.contains(&(fi, hi)) {
                    v.push((fi, hi));
                }
            }
        }
    }
    let left: Vec<[HashSet<&str>; 2]> = files
        .iter()
        .zip(&ls)
        .map(|(f, l)| {
            let mut sides: [HashSet<&str>; 2] = Default::default();
            if l.hunks.iter().flatten().all(|x| x.pair.is_none()) {
                return sides;
            }
            for line in f.hunks.iter().flat_map(|h| &h.lines) {
                if line.kind != "add" {
                    sides[0].extend(tokens(&line.text));
                }
                if line.kind != "del" {
                    sides[1].extend(tokens(&line.text));
                }
            }
            sides
        })
        .collect();
    let renamed = |fi: usize, p: &(String, String)| {
        (declared.contains(&(None, p)) || declared.contains(&(Some(fi), p)))
            && pairs[p].len() >= 2
            && !left[fi][0].contains(p.1.as_str())
            && !left[fi][1].contains(p.0.as_str())
    };
    let mut t = Triage::default();
    let mut raw = vec![];
    for (fi, (f, l)) in files.iter().zip(&ls).enumerate() {
        let mut ft = FileTriage::default();
        let mut bump = |kind: &'static str, n: usize, ft: &mut FileTriage| {
            *t.by_kind.entry(kind).or_default() += n;
            t.changed += n;
            if RESIDUAL.contains(&kind) {
                ft.residual += n;
            }
        };
        if f.truncated || f.binary {
            bump("unknown", (f.additions + f.deletions).max(1), &mut ft);
        } else if f.hunks.is_empty() && matches!(f.status, "renamed" | "copied") {
            bump("rename", 1, &mut ft);
        }
        for (hi, (h, lh)) in f.hunks.iter().zip(&l.hunks).enumerate() {
            let mut tags: Vec<Tag> = vec![];
            for (li, x) in lh.iter().enumerate() {
                if !x.change {
                    continue;
                }
                let mv = moved.get(&(fi, hi, li));
                let kind = if mv.is_some() {
                    "move"
                } else if let Some(k) = x.early {
                    k
                } else if x.pair.as_ref().is_some_and(|p| renamed(fi, p)) {
                    "ident"
                } else {
                    x.late
                };
                let refer = mv.map(|&(f2, h2, _)| (files[f2].path.clone(), h2));
                bump(kind, 1, &mut ft);
                if x.sig && kind == "logic" {
                    ft.sig += 1;
                }
                match tags.last_mut() {
                    Some(g) if g.to == li && g.kind == kind && g.refer == refer => {
                        g.to = li + 1;
                        g.sig |= x.sig && kind == "logic";
                    }
                    _ => tags.push(Tag {
                        kind,
                        from: li,
                        to: li + 1,
                        refer,
                        sig: x.sig && kind == "logic",
                    }),
                }
            }
            debug_assert_eq!(h.lines.len(), lh.len());
            ft.hunks.push(tags);
        }
        let weight = if l.generated {
            0.0
        } else if lang::test_path(&f.path) {
            0.2
        } else {
            1.0
        };
        raw.push(ft.residual as f64 * (1.0 + 0.5 * ft.sig as f64) * weight);
        t.files.push(ft);
    }
    let max = raw.iter().copied().fold(0.0, f64::max);
    for (ft, r) in t.files.iter_mut().zip(raw) {
        ft.risk = if max > 0.0 {
            (100.0 * r / max).ceil() as u32
        } else {
            0
        };
    }
    let low: usize = LOW_RISK.iter().filter_map(|k| t.by_kind.get(k)).sum();
    t.low_risk_pct = if t.changed > 0 {
        ((100 * low) as f64 / t.changed as f64).round() as u32
    } else {
        0
    };
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::diff::{parse_patch, Section};

    fn file(path: &str, body: &str) -> File {
        let p = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n{body}");
        let Section { binary, hunks, .. } = parse_patch(&p).remove(0);
        let count = |k: &str| {
            hunks
                .iter()
                .flat_map(|h| &h.lines)
                .filter(|l| l.kind == k)
                .count()
        };
        File {
            path: path.into(),
            old_path: path.into(),
            status: "modified",
            binary,
            additions: count("add"),
            deletions: count("del"),
            hunks,
            ..Default::default()
        }
    }

    fn kinds(t: &Triage, f: usize) -> Vec<Vec<(&'static str, usize, usize)>> {
        t.files[f]
            .hunks
            .iter()
            .map(|h| h.iter().map(|g| (g.kind, g.from, g.to)).collect())
            .collect()
    }

    #[test]
    fn detects_blocks_moved_across_files() {
        let a = file(
            "src/a.rs",
            "@@ -1,6 +1,1 @@\n fn keep() {}\n-fn helper(x: u32) -> u32 {\n-    let y = x * 2;\n-    y + 1\n-}\n-\n",
        );
        let b = file(
            "src/b.rs",
            "@@ -1,1 +1,7 @@\n fn other() {}\n+\n+fn helper(x: u32) -> u32 {\n+    let y = x * 2;\n+    y + 1\n+}\n+fn fresh() {}\n",
        );
        let t = analyze(&[a, b]);
        assert_eq!(kinds(&t, 0), [vec![("move", 1, 6)]]);
        assert_eq!(t.files[0].hunks[0][0].refer, Some(("src/b.rs".into(), 0)));
        assert_eq!(
            kinds(&t, 1),
            [vec![("format", 1, 2), ("move", 2, 6), ("logic", 6, 7)]]
        );
        assert!(t.files[1].hunks[0][2].sig);
        assert_eq!(t.files[1].residual, 1);
        assert_eq!(t.files[0].risk, 0);
        assert_eq!(t.files[1].risk, 100);
    }

    #[test]
    fn an_edited_move_stays_logic_and_short_lines_do_not_move() {
        let a = file("a.ts", "@@ -1,3 +1,0 @@\n-}\n-return x;\n-}\n");
        let b = file("b.ts", "@@ -1,0 +1,3 @@\n+}\n+return x;\n+}\n");
        let t = analyze(&[a, b]);
        assert_eq!(kinds(&t, 1), [vec![("logic", 0, 3)]]);
        let a = file(
            "a.ts",
            "@@ -1,2 +1,0 @@\n-const total = items.reduce(sum, 0);\n-return total * rate;\n",
        );
        let b = file(
            "b.ts",
            "@@ -1,0 +1,2 @@\n+const total = items.reduce(sum, 0);\n+return total * rate * 2;\n",
        );
        let t = analyze(&[a, b]);
        assert_eq!(kinds(&t, 1), [vec![("move", 0, 1), ("logic", 1, 2)]]);
    }

    #[test]
    fn whitespace_and_rewraps_are_format() {
        let f = file(
            "x.ts",
            "@@ -1,3 +1,5 @@\n a\n-call(one, two, three);\n+call(\n+  one, two,\n+  three);\n b\n",
        );
        let g = file("y.py", "@@ -1,2 +1,2 @@\n-x=1\n+x = 1\n y\n");
        let t = analyze(&[f, g]);
        assert_eq!(kinds(&t, 0), [vec![("format", 1, 5)]]);
        assert_eq!(kinds(&t, 1), [vec![("format", 0, 2)]]);
        assert_eq!(t.low_risk_pct, 100);
    }

    #[test]
    fn import_reorder_needs_the_same_set() {
        let same = file(
            "a.ts",
            "@@ -1,2 +1,2 @@\n-import { b } from './b';\n-import { a } from './a';\n+import { a } from './a';\n+import { b } from './b';\n",
        );
        let added = file(
            "b.rs",
            "@@ -1,1 +1,2 @@\n-use std::fs;\n+use std::io;\n+use std::fs;\n",
        );
        let t = analyze(&[same, added]);
        assert_eq!(kinds(&t, 0), [vec![("imports", 0, 4)]]);
        assert_eq!(kinds(&t, 1), [vec![("logic", 0, 3)]]);
    }

    #[test]
    fn identifier_renames_count_only_when_repeated() {
        let a = file(
            "a.go",
            "@@ -1,3 +1,3 @@\n-func oldName(n int) int {\n+func newName(n int) int {\n z\n@@ -9,1 +9,1 @@\n-return oldName(1)\n+return newName(1)\n",
        );
        let b = file(
            "b.go",
            "@@ -1,1 +1,1 @@\n-y := count + 1\n+y := total + 1\n",
        );
        let t = analyze(&[a, b]);
        assert_eq!(kinds(&t, 0), [vec![("ident", 0, 2)], vec![("ident", 0, 2)]]);
        assert_eq!(kinds(&t, 1), [vec![("logic", 0, 2)]]);
        let calls = file(
            "c.go",
            "@@ -1,2 +1,2 @@\n-if !strictCheck(a) {\n+if !looseCheck(a) {\n z\n@@ -9,1 +9,1 @@\n-return strictCheck(b)\n+return looseCheck(b)\n",
        );
        let t = analyze(&[calls]);
        assert_eq!(kinds(&t, 0), [vec![("logic", 0, 2)], vec![("logic", 0, 2)]]);
        let local = file(
            "d.rs",
            "@@ -1,2 +1,2 @@\n-    let total = 1;\n+    let sum = 1;\n z\n@@ -9,1 +9,1 @@\n-    total + 2\n+    sum + 2\n",
        );
        let t = analyze(&[local]);
        assert_eq!(kinds(&t, 0), [vec![("ident", 0, 2)], vec![("ident", 0, 2)]]);
    }

    fn kind_of(path: &str, body: &str) -> Vec<&'static str> {
        let f = file(path, body);
        let t = analyze(std::slice::from_ref(&f));
        t.files[0].hunks[0]
            .iter()
            .flat_map(|g| std::iter::repeat_n(g.kind, g.to - g.from))
            .collect()
    }

    #[test]
    fn code_next_to_a_comment_is_logic() {
        for (path, line) in [
            ("a.rs", "/* why */ run();"),
            ("a.rs", "*/ run();"),
            ("a.rs", "* total = 0;"),
            ("a.ts", "* values() {"),
            ("a.py", "\"\"\"doc\"\"\"; run()"),
            ("a.py", "\"\"\".format(run())"),
            ("a.svelte", "<!-- x --> <Row {...run()} />"),
            ("a.svelte", "// {@html body}"),
            ("a.svelte", "--> {run()}"),
        ] {
            let got = kind_of(path, &format!("@@ -1,0 +1,1 @@\n+{line}\n"));
            assert_eq!(got, ["logic"], "{path}: {line}");
        }
        for (path, line) in [
            ("a.rs", "/* why */"),
            ("a.rs", "    /// doc { x }"),
            ("a.py", "\"\"\"One line.\"\"\""),
            ("a.svelte", "<!-- note -->"),
        ] {
            let got = kind_of(path, &format!("@@ -1,0 +1,1 @@\n+{line}\n"));
            assert_eq!(got, ["comment"], "{path}: {line}");
        }
    }

    #[test]
    fn starred_lines_are_comments_only_inside_a_block_comment() {
        assert_eq!(
            kind_of(
                "a.ts",
                "@@ -1,0 +1,5 @@\n+/**\n+ * Adds.\n+ *\n+ */\n+* values() {\n"
            ),
            ["comment", "comment", "comment", "comment", "logic"]
        );
        assert_eq!(
            kind_of(
                "a.ts",
                "@@ -4,2 +4,3 @@\n  * Known text\n+ * more text\n  */\n"
            ),
            ["comment"]
        );
        assert_eq!(
            kind_of(
                "a.ts",
                "@@ -4,2 +4,3 @@\n   * values() {\n+  * other()\n   }\n"
            ),
            ["logic"]
        );
    }

    #[test]
    fn only_a_marker_already_in_the_base_makes_a_file_generated() {
        assert_eq!(
            kind_of(
                "src/x.rs",
                "@@ -1,1 +1,2 @@\n+// @generated\n+run();\n use a;\n"
            ),
            ["comment", "logic"]
        );
        assert_eq!(
            kind_of("src/x.rs", "@@ -1,1 +1,2 @@\n // @generated\n+run();\n"),
            ["generated"]
        );
    }

    #[test]
    fn whitespace_that_changes_meaning_is_logic() {
        for (path, body) in [
            ("a.py", "-    run()\n+run()\n"),
            ("a.yml", "-  key: 1\n+    key: 1\n"),
            ("a.ts", "-return run;\n+returnrun;\n"),
            ("a.ts", "-rm('a b')\n+rm('ab')\n"),
            ("a.ts", "-return run();\n+return\n+  run();\n"),
            ("a.ts", "-// first\n-check();\n+// first check();\n"),
        ] {
            let got = kind_of(path, &format!("@@ -1,2 +1,2 @@\n{body}"));
            assert!(got.contains(&"logic"), "{path}: {body} {got:?}");
        }
        for (path, body) in [
            ("a.ts", "-  run( a,b );\n+    run(a, b);\n"),
            ("a.py", "-    run( 1 )\n+    run(1)\n"),
        ] {
            let got = kind_of(path, &format!("@@ -1,2 +1,2 @@\n{body}"));
            assert_eq!(got, ["format", "format"], "{path}: {body}");
        }
    }

    #[test]
    fn changes_that_only_look_mechanical_are_logic() {
        for (path, body) in [
            ("a.ts", "+/*\n if (!allowed(u)) throw new Error();\n+*/\n"),
            ("a.go", "+/*\n check(u)\n+*/\n"),
            ("a.svelte", "+<!--\n {#if allowed}\n+-->\n"),
            ("a.py", "+\"\"\"\n check(u)\n+\"\"\"\n"),
            (
                "a.py",
                " cur.execute(\n-\"\"\"SELECT name FROM users\"\"\"\n+\"\"\"DELETE FROM users\"\"\"\n )\n",
            ),
            ("a.dart", "+// ignore: unawaited_futures\n"),
            ("a.go", "+// #include <stdio.h>\n"),
            ("a.py", " if DEBUG:\n-    import tools\n+import tools\n"),
            ("a.ts", "-s.match(/a  b/);\n+s.match(/a b/);\n"),
            ("a.go", "-x := a - -b\n+x := a--b\n"),
            ("a.sh", "-rm -rf a/b\n+rm -rf a /b\n"),
            ("a.conf", "-allow = a b\n+allow = ab\n"),
            ("a.go", "-x := a\n-y()\n+x := a y()\n"),
            ("a.go", "+//go:build linux\n"),
            ("a.ts", "+// @ts-ignore\n"),
            ("a.py", " x = \"\"\"\n+# not a comment\n \"\"\"\n"),
            ("a.ts", " const s = `\n-  a\n+    a\n `;\n"),
            ("a.ts", " a\n * b\n+* c()\n"),
            ("a.tsx", "-<p>{first} {last}</p>\n+<p>{first}{last}</p>\n"),
            ("a.svelte", "-<p>Hello {name}</p>\n+<p>Hello{name}</p>\n"),
            ("a.jsx", "-  Hello, world\n+  Hello,world\n"),
            ("a.svelte", "-.card .title {\n+.card.title {\n"),
            ("a.svelte", "-.a :hover {\n+.a:hover {\n"),
            ("a.svelte", "-.card\n-.title {\n+.card.title {\n"),
            ("a.tsx", "-<p>{a} {b}</p>\n+<p>\n+  {a}\n+  {b}\n+</p>\n"),
            ("a.svelte", "-<p>{a}{b}</p>\n+<p>{a}\n+  {b}</p>\n"),
            ("a.tsx", "-<p>Hello, {name}</p>\n+<p>\n+  Hello,\n+  {name}\n+</p>\n"),
            ("a.tsx", "-<p>\n-  {a} |\n-  {b}\n-</p>\n+<p>{a} | {b}</p>\n"),
            ("a.tsx", "-<p>{name} ({count} new)</p>\n+<p>\n+  {name} (\n+  {count} new)\n+</p>\n"),
            ("a.svelte", "-<p class=\"x\">Hello, world</p>\n+<p\n+  class=\"x\">Hello,world</p>\n"),
            ("a.tsx", "-<p id=\"x\">Hello, world (beta) - now</p>\n+<p\n+  id=\"x\">Hello,world(beta)-now</p>\n"),
            ("a.php", "-<?= $first ?> <?= $last ?>\n+<?= $first ?>\n+<?= $last ?>\n"),
            ("a.svelte", "-  width: calc(1px + 2px);\n+  width: calc(1px +2px);\n"),
            ("a.ts", "-.card .title {\n+.card.title {\n"),
            ("a.ts", "-  div .card,\n+  div.card,\n"),
            ("a.ts", "-.menu :hover {\n+.menu:hover {\n"),
            ("a.ts", "-  ${this.a} ${this.b}\n+  ${this.a}${this.b}\n"),
            ("a.ts", "-  Hello, <b>\n+  Hello,<b>\n"),
            (
                "a.tsx",
                "-const hi = <p id=\"a\">Hello, {first} {last}\n+const hi = <p id=\"a\">Hello, {first}{last}\n",
            ),
            ("a.svelte", "-.menu [open]:not(.x) {\n+.menu[open]:not(.x) {\n"),
            ("a.svelte", "-a *:not(.x) {\n+a*:not(.x) {\n"),
            ("a.svelte", "-  and (max-width: 600px) {\n+  and(max-width: 600px) {\n"),
            ("a.tsx", "-  Total {count} (net) {\n+  Total {count}(net) {\n"),
            ("a.svelte", "-    calc(1px + 2px);\n+    calc(1px +2px);\n"),
            ("a.ts", "-<p>{{ first }} {{ last }}</p>\n+<p>{{ first }}{{ last }}</p>\n"),
        ] {
            let got = kind_of(path, &format!("@@ -1,3 +1,3 @@\n{body}"));
            assert!(got.iter().all(|k| *k == "logic"), "{path}: {body} {got:?}");
        }
        let order = "@@ -1,4 +1,4 @@\n-  if (!allowed(user, project)) return;\n   run();\n+  if (!allowed(user, project)) return;\n";
        assert!(!kind_of("a.ts", order).contains(&"move"));
    }

    #[test]
    fn a_move_keeps_the_order_of_its_lines_and_carries_whole_definitions() {
        let moved = |path: &str, old: &str, new: &str| {
            let lines =
                |s: &str, k: &str| -> String { s.lines().map(|l| format!("{k}{l}\n")).collect() };
            let f = file(
                path,
                &format!(
                    "@@ -1,9 +1,9 @@\n{} keep();\n{}",
                    lines(old, "-"),
                    lines(new, "+")
                ),
            );
            analyze(&[f]).by_kind
        };
        for (path, body) in [
            (
                "a.ts",
                "/**\n * Adds two numbers.\n */\nfunction add(a, b) {\n  return a + b;\n}",
            ),
            (
                "a.ts",
                "const addNumbers = (a, b) => {\n  return total(a + b);\n};",
            ),
            (
                "a.ts",
                "  save(user: User): void {\n    this.store.write(user);\n  }",
            ),
            (
                "A.java",
                "  public void save(User u) {\n    store.write(u);\n  }",
            ),
            (
                "a.rs",
                "}\n\n#[test]\nfn adds() {\n    assert_eq!(add(1, 2), 3);\n",
            ),
        ] {
            let got = moved(path, body, body);
            assert_eq!(got.keys().collect::<Vec<_>>(), [&"move"], "{path} {got:?}");
        }
        for (path, old, new) in [
            (
                "a.ts",
                "function save(u) {\n  assertAllowed(u);\n  writeEverything(u);\n}",
                "function save(u) {\n  writeEverything(u);\n  assertAllowed(u);\n}",
            ),
            (
                "a.ts",
                "function f(a) {\n  if (allowed(a)) {\n    prepare(a);\n  }\n  deleteEverything(a);\n}",
                "function f(a) {\n  if (allowed(a)) {\n    prepare(a);\n  deleteEverything(a);\n  }\n}",
            ),
        ] {
            let got = moved(path, old, new);
            assert!(got.get("logic").is_some_and(|n| *n >= 2), "{got:?}");
        }
        for (path, body) in [
            (
                "a.ts",
                "requireRole(user, 'admin', () => {\n  audit(user);\n});",
            ),
            (
                "a.ts",
                "function f() {\n  g();\n}\nassertAllowed(currentUser);",
            ),
            ("A.java", "if (allowed(user)) {\n  prepareTheUser(user);\n}"),
            ("A.java", "  @PreAuthorize(\"hasRole('ADMIN')\")"),
            ("a.py", "@permission_required(\"billing.delete_invoice\")"),
            ("a.ts", "  @UseGuards(AuthGuard, RolesGuard)"),
            ("a.rs", "#[cfg(feature = \"unsafe_admin\")]"),
            (
                "a.rs",
                "    #[serde(skip_serializing_if = \"Option::is_none\")]\n    // optional\n\n",
            ),
            ("a.ts", "} else if (user.isAdministrator()) {"),
            (
                "a.ts",
                "    const onDone = () => {\n      finishTheWholeThing();\n    };\n  } else if (user.isAdministrator()) {",
            ),
            (
                "a.ts",
                "  #token = readTheToken(registry.next());\n  save(user) {\n    write(user);\n  }",
            ),
        ] {
            let got = moved(path, body, body);
            assert_eq!(got.get("move"), None, "{path} {body} {got:?}");
        }
        let body = "fn adds() {\n    assert_eq!(add(1, 2), 3);\n}\n\n#[cfg(feature = \"admin\")]";
        let got = moved("a.rs", body, body);
        assert_eq!((got["move"], got["logic"]), (8, 2), "{got:?}");
        for (path, lines) in [
            (
                "a.py",
                "@permission_required(\n    \"billing.delete_invoice\",\n    raise_exception=True,\n)",
            ),
            ("a.java", "@PreAuthorize(\"hasRole('ADMIN')\")\n// only admins"),
            ("a.swift", "@available(iOS 17.0, macOS 14.0, *)"),
            ("a.kts", "@OptIn(ExperimentalCoroutinesApi::class)"),
            ("a.cs", "[Authorize(Roles = \"Administrator\")]"),
            ("a.rs", "#[cfg(any(\n    feature = \"admin\",\n    feature = \"root\"\n))]"),
        ] {
            let ext = path.split_once('.').unwrap().1;
            let side = |k: &str| -> String { lines.lines().map(|l| format!("{k}{l}\n")).collect() };
            let a = file(path, &format!("@@ -1,9 +1,0 @@\n{}", side("-")));
            let b = file(&format!("b.{ext}"), &format!("@@ -1,0 +1,9 @@\n{}", side("+")));
            assert_eq!(analyze(&[a, b]).by_kind.get("move"), None, "{path}");
        }
        let total = "def total(rows):\n    return sum(rows) + tax(rows)";
        let body = format!("{total}\n\n@permission_required(\n    \"billing.delete_invoice\",\n)");
        let got = moved("a.py", &body, &body);
        assert_eq!((got["move"], got["logic"]), (6, 6), "{got:?}");
        let purge =
            |k: &str| format!("{k}def purge(db):\n{k}    db.purge_everything(now=True)\n{k}\n");
        let guarded = |mark: &str, end: &str| {
            let f = file(
                "a.py",
                &format!(
                    "@@ -1,9 +1,9 @@\n {mark}\n{}{end} def view(db):\n     return db.rows()\n \n{}",
                    purge("-"),
                    purge("+")
                ),
            );
            analyze(&[f]).by_kind
        };
        assert!(guarded("@admin_only", "")["logic"] >= 2);
        assert_eq!(guarded("@admin_only", "-@admin_only\n")["logic"], 1);
        let tests = |names: &[&str], k: &str| -> String {
            let one =
                |n: &&str| format!("{k}#[test]\n{k}fn {n}() {{\n{k}    check(\"{n}\");\n{k}}}\n");
            names.iter().map(one).collect()
        };
        let t = analyze(&[
            file(
                "a.rs",
                &format!("@@ -1,0 +1,9 @@\n{}", tests(&["brand_new"], "+")),
            ),
            file(
                "b.rs",
                &format!(
                    "@@ -1,9 +1,0 @@\n{}",
                    tests(&["adds_two", "subtracts_two"], "-")
                ),
            ),
            file(
                "c.rs",
                &format!(
                    "@@ -1,0 +1,9 @@\n{}",
                    tests(&["adds_two", "subtracts_two"], "+")
                ),
            ),
        ]);
        assert!(t.by_kind["move"] >= 14, "{:?}", t.by_kind);
        let clamp = |k: &str| {
            format!("{k}static int clamp_value(int value, int top) {{\n{k}  return value > top ? top : value;\n{k}}}\n")
        };
        let field = |k: &str| {
            format!(
                "{k}  renderTheWholeName() {{\n{k}    return this.name.toUpperCase();\n{k}  }}\n"
            )
        };
        let shape = |k: &str, more: &str| {
            format!("{k}#[derive(Debug{more})]\n{k}struct Rectangle {{\n{k}    width_in_pixels: u32,\n{k}}}\n")
        };
        for (path, old, new, logic) in [
            (
                "a.c",
                format!(" #include <stdio.h>\n \n{}", clamp("-")),
                format!("+#include \"clamp.h\"\n+\n{}", clamp("+")),
                1,
            ),
            (
                "a.ts",
                format!("   @Input() name: string;\n{}", field("-")),
                field("+"),
                0,
            ),
            ("a.rs", shape("-", ""), shape("+", ", Clone"), 2),
        ] {
            let ext = path.split_once('.').unwrap().1;
            let t = analyze(&[
                file(path, &format!("@@ -1,9 +1,9 @@\n{old}")),
                file(&format!("b.{ext}"), &format!("@@ -1,9 +1,9 @@\n{new}")),
            ]);
            assert_eq!(
                t.by_kind.get("logic").copied().unwrap_or(0),
                logic,
                "{path}"
            );
            assert!(t.by_kind["move"] >= 6, "{path} {:?}", t.by_kind);
        }
        let far = format!("[Conditional]\n{}", " /// note\n".repeat(70));
        for (path, start, end) in [
            ("a.py", "@admin", " def b(r):\n     pass\n @admin\n"),
            ("a.c", "#else", " int b;\n #else\n"),
            ("a.c", "# if BAR", " # endif\n"),
            ("a.c", "#pragma GCC optimize(\"O0\")", " int b;\n"),
            ("a.cs", "[Authorize] // see ticket;", " int b;\n"),
            ("a.cs", far.trim_end(), " int b;\n"),
            ("a.cpp", "[[nodiscard]]", " int b;\n"),
            ("a.php", "#[Admin]", " $b = 1;\n"),
        ] {
            let body = |k: &str| {
                if path == "a.py" {
                    format!("{k}def purge(db):\n{k}    db.purge_everything(now=True)\n{k}    return db.done\n")
                } else {
                    format!(
                        "{k}static int purge(int a) {{\n{k}  return look_up_the_thing(a);\n{k}}}\n"
                    )
                }
            };
            let f = file(
                path,
                &format!(
                    "@@ -1,99 +1,99 @@\n {start}\n{}{end}{}",
                    body("-"),
                    body("+")
                ),
            );
            let got = analyze(&[f]).by_kind;
            assert!(
                got.get("logic").is_some_and(|n| *n >= 3),
                "{path} {start} {got:?}"
            );
        }
        let define = "static int f(int a) {\n  return look_up_the_thing(a);\n}\n#define FAST 1";
        assert!(moved("a.c", define, define).get("logic").is_some());
        let guard = "@permission_required(\"billing.delete_invoice\")";
        let a = file("a.py", &format!("@@ -1,1 +1,0 @@\n-{guard}\n"));
        let b = file("b.py", &format!("@@ -1,0 +1,1 @@\n+{guard}\n"));
        assert_eq!(analyze(&[a, b]).by_kind.get("move"), None);
        let a = file("a.ts", "@@ -1,3 +1,0 @@\n-assertAllowed(user);\n-writeEverything(user);\n-notifyOwner(user);\n");
        let b = file("b.ts", "@@ -1,0 +1,3 @@\n+writeEverything(user);\n+notifyOwner(user);\n+assertAllowed(user);\n");
        let t = analyze(&[a, b]);
        assert!(t.by_kind["logic"] >= 2, "{:?}", t.by_kind);
    }

    #[test]
    fn ordinary_rewraps_and_spacing_stay_low_risk() {
        for (path, body) in [
            (
                "a.tsx",
                "-<Row a={1} b={2} />\n+<Row\n+  a={1}\n+  b={2}\n+/>\n",
            ),
            (
                "a.rs",
                "-let x = first + second;\n+let x = first\n+    + second;\n",
            ),
            ("A.java", "-total=first+second;\n+total = first + second;\n"),
            (
                "a.svelte",
                "-<Row a={1} b={2} />\n+<Row\n+  a={1}\n+  b={2}\n+/>\n",
            ),
            (
                "a.svelte",
                "-  const x = list.filter((a) => a.on).map(({ id }) => id);\n+  const x = list\n+    .filter((a) => a.on)\n+    .map(({ id }) => id);\n",
            ),
            ("a.js", "-if(a){\n+if (a) {\n"),
            ("a.js", "-}else{\n+} else {\n"),
            ("a.js", "-return a+b;\n+return a + b;\n"),
            ("a.js", "-  save(user, project) {\n+  save(\n+    user,\n+    project) {\n"),
            (
                "a.php",
                "-  public function save(User $u, Project $p) {\n+  public function save(\n+    User $u,\n+    Project $p) {\n",
            ),
            ("a.js", "-run(a);  \n+run(a);\n"),
            ("a.tsx", "-<p>{a}</p>\r\n+<p>{a}</p>\n"),
            ("a.php", "-$total=$a+$b;\n+$total = $a + $b;\n"),
            (
                "a.js",
                "-const r = client.query(sql, args).result.rows.map(toRow);\n+const r = client\n+  .query(sql, args)\n+  .result.rows.map(toRow);\n",
            ),
            (
                "a.js",
                "-export function save(user, project) {\n+export function save(\n+  user,\n+  project) {\n",
            ),
            ("a.jsx", "-run({ a, b }, c);\n+run(\n+  { a, b },\n+  c);\n"),
            ("a.tsx", "-<b>{name}</b>\n+<b>\n+  {name}\n+</b>\n"),
        ] {
            let got = kind_of(path, &format!("@@ -1,1 +1,4 @@\n{body}"));
            assert!(got.iter().all(|k| *k == "format"), "{path} {got:?}");
        }
        assert_eq!(
            kind_of("a.ts", "@@ -1,0 +1,4 @@\n+/*\n+ Free text\n+*/\n+run();\n"),
            ["comment", "comment", "comment", "logic"]
        );
    }

    #[test]
    fn a_replaced_name_is_a_rename_only_where_it_is_declared() {
        let swap = |path: &str, decl: &str| {
            let new = decl.replace("strict", "loose");
            file(path, &format!("@@ -1,2 +1,2 @@\n-{decl}\n+{new}\n z\n@@ -9,1 +9,1 @@\n-check(strict)\n+check(loose)\n"))
        };
        for decl in [
            "run(&mut strict);",
            "let p = x as *const strict;",
            "log(\"let strict\");",
            "for const strict in y {",
        ] {
            let t = analyze(&[swap("a.rs", decl)]);
            assert_eq!(t.by_kind.get("ident"), None, "{decl}");
        }
        let t = analyze(&[
            swap("a.rs", "let strict = 1;"),
            file("b.rs", "@@ -1,1 +1,1 @@\n-check(strict)\n+check(loose)\n"),
        ]);
        assert_eq!(kinds(&t, 0)[1], [("ident", 0, 2)]);
        assert_eq!(kinds(&t, 1), [vec![("logic", 0, 2)]]);
        let kept = file("c.rs", "@@ -1,3 +1,3 @@\n-let strict = 1;\n+let loose = 1;\n let old = strict;\n@@ -9,1 +9,1 @@\n-check(strict)\n+check(loose)\n");
        assert_eq!(analyze(&[kept]).by_kind.get("ident"), None);
    }

    #[test]
    fn a_shared_hash_is_not_enough_for_a_move() {
        let a = file(
            "a.ts",
            "@@ -1,1 +1,0 @@\n-const greeting = 'hello there world';\n",
        );
        let b = file(
            "b.ts",
            "@@ -1,0 +1,1 @@\n+const greeting = 'hellothere world';\n",
        );
        assert_eq!(
            norm(&a.hunks[0].lines[0].text),
            norm(&b.hunks[0].lines[0].text)
        );
        let t = analyze(&[a, b]);
        assert_eq!(kinds(&t, 1), [vec![("logic", 0, 1)]]);
    }

    #[test]
    fn plain_text_files_are_logic_not_comments() {
        let txt = file("notes/a.txt", "@@ -1,0 +1,1 @@\n+line1\n");
        let t = analyze(&[txt]);
        assert_eq!(kinds(&t, 0), [vec![("logic", 0, 1)]]);
    }

    #[test]
    fn generated_tests_and_comments_by_path_and_content() {
        let lock = file("app/pnpm-lock.yaml", "@@ -1,1 +1,1 @@\n-a: 1\n+a: 2\n");
        let gen = file(
            "src/api.rs",
            "@@ -1,1 +1,2 @@\n // @generated\n+pub fn x() {}\n",
        );
        let test = file("app/x.test.ts", "@@ -1,0 +1,1 @@\n+expect(a).toBe(1);\n");
        let doc = file(
            "src/m.rs",
            "@@ -1,1 +1,2 @@\n-// old note\n+/// new doc\n+// more\n",
        );
        let md = file("README.md", "@@ -1,0 +1,1 @@\n+Some prose\n");
        let code = file("src/c.rs", "@@ -1,0 +1,1 @@\n+let a = 1;\n");
        let t = analyze(&[lock, gen, test, doc, md, code]);
        assert_eq!(kinds(&t, 0), [vec![("generated", 0, 2)]]);
        assert_eq!(kinds(&t, 1), [vec![("generated", 1, 2)]]);
        assert_eq!(kinds(&t, 2), [vec![("test", 0, 1)]]);
        assert_eq!(kinds(&t, 3), [vec![("comment", 0, 3)]]);
        assert_eq!(kinds(&t, 4), [vec![("comment", 0, 1)]]);
        let risks: Vec<u32> = t.files.iter().map(|f| f.risk).collect();
        assert_eq!(risks, [0, 0, 20, 0, 0, 100]);
        assert_eq!(t.files[2].residual, 1);
    }

    #[test]
    fn truncated_binary_and_pure_renames() {
        let big = File {
            path: "big.rs".into(),
            status: "modified",
            additions: 4000,
            truncated: true,
            ..Default::default()
        };
        let mv = File {
            path: "new.rs".into(),
            old_path: "old.rs".into(),
            status: "renamed",
            ..Default::default()
        };
        let cp = File {
            path: "copy.rs".into(),
            status: "copied",
            ..Default::default()
        };
        let t = analyze(&[big, mv, cp]);
        assert_eq!(t.by_kind.get("unknown"), Some(&4000));
        assert_eq!(t.by_kind.get("rename"), Some(&2));
        assert_eq!(t.changed, 4002);
        assert_eq!(t.files[0].risk, 100);
        assert_eq!((t.files[1].risk, t.files[1].residual), (0, 0));
        assert_eq!(t.low_risk_pct, 0);
        assert!(analyze(&[]).files.is_empty());
    }

    #[test]
    fn local_pass_is_cached_by_hash_and_bounded() {
        let f = file(
            "cache/a.rs",
            "@@ -1,0 +1,1 @@\n+let unique_cache_probe = 1;\n",
        );
        let a = locals(std::slice::from_ref(&f));
        assert!(Arc::ptr_eq(&a[0], &locals(&[f])[0]));
        let many: Vec<File> = (0..CACHE_CAP + 5)
            .map(|i| {
                file(
                    &format!("cache/{i}.rs"),
                    &format!("@@ -1,0 +1,1 @@\n+x{i}\n"),
                )
            })
            .collect();
        let first = locals(&many);
        assert!(cache_len() <= CACHE_CAP);
        let again = locals(&many);
        let reused = first
            .iter()
            .zip(&again)
            .filter(|(a, b)| Arc::ptr_eq(a, b))
            .count();
        assert!(reused >= CACHE_CAP - 64, "{reused}");
        assert!(cache_len() <= CACHE_CAP);

        let body: String = (0..3000)
            .map(|i| format!("+let big_{i} = {i};\n"))
            .collect();
        let big: Vec<File> = (0..40)
            .map(|i| {
                file(
                    &format!("cache/big{i}.rs"),
                    &format!("@@ -1,0 +1,3000 @@\n{body}"),
                )
            })
            .collect();
        let got = locals(&big);
        assert_eq!(got.len(), 40);
        assert_eq!(got[0].hunks[0].len(), 3000);
        let weight: usize = CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |m| m.values().map(|l| l.weight()).sum());
        assert!(weight <= CACHE_LINES, "{weight}");
        assert!(weight >= CACHE_LINES / 2, "{weight}");
    }
}
