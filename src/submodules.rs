use crate::git::{git, git_dirs};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

const MAX_CACHED: usize = 512;
const MAX_DECLARED: usize = 256;
const MAX_BYTES: u64 = 1 << 20;

type Stat = Option<(SystemTime, u64)>;

#[derive(Debug, Default)]
pub struct Declared {
    pub paths: Vec<String>,
    pub gitlinks: Vec<String>,
}

type Cache = HashMap<String, ((Stat, Stat), Arc<Declared>)>;
static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

fn stat(p: &Path) -> Stat {
    let m = std::fs::symlink_metadata(p).ok().filter(|m| m.is_file())?;
    Some((m.modified().ok()?, m.len()))
}

fn plain(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn read(wt: &str) -> Option<Declared> {
    let args = [
        "config",
        "-z",
        "-f",
        ".gitmodules",
        "--get-regexp",
        r"^submodule\..*\.path$",
    ];
    let mut paths: Vec<String> = vec![];
    let mut seen = std::collections::HashSet::new();
    for p in git(wt, &args)?
        .split('\0')
        .filter_map(|e| Some(e.split_once('\n')?.1.trim_end_matches('/')))
    {
        if plain(p) && seen.insert(p.to_string()) {
            paths.push(p.to_string());
        }
        if paths.len() == MAX_DECLARED {
            break;
        }
    }
    if paths.is_empty() {
        return Some(Declared::default());
    }
    let mut args = vec!["--literal-pathspecs", "ls-files", "-s", "-z", "--"];
    args.extend(paths.iter().map(String::as_str));
    let index = git(wt, &args)?;
    let links: Vec<&str> = index
        .split('\0')
        .filter(|e| e.starts_with("160000 "))
        .filter_map(|e| Some(e.split_once('\t')?.1))
        .collect();
    let gitlinks = paths
        .iter()
        .filter(|p| links.contains(&p.as_str()))
        .cloned()
        .collect();
    Some(Declared { paths, gitlinks })
}

pub fn declared(wt: &str) -> Arc<Declared> {
    let modules = stat(&Path::new(wt).join(".gitmodules")).filter(|m| m.1 <= MAX_BYTES);
    if modules.is_none() {
        return Arc::default();
    }
    let index = git_dirs(wt).and_then(|(gd, _)| stat(&gd.join("index")));
    let stamp = (modules, index);
    let hit = CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(wt))
        .filter(|c| c.0 == stamp)
        .map(|c| c.1.clone());
    if let Some(d) = hit {
        return d;
    }
    let Some(d) = read(wt).map(Arc::new) else {
        return Arc::default();
    };
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    if m.len() >= MAX_CACHED {
        m.clear();
    }
    m.insert(wt.to_string(), (stamp, d.clone()));
    d
}

pub fn checkout(wt: &str, path: &str) -> Option<String> {
    if !plain(path) {
        return None;
    }
    let mut at = PathBuf::from(wt);
    for c in Path::new(path).components() {
        at.push(c);
        if !std::fs::symlink_metadata(&at).ok()?.is_dir() {
            return None;
        }
    }
    if std::fs::symlink_metadata(at.join(".git"))
        .ok()?
        .is_symlink()
    {
        return None;
    }
    let dir = format!("{wt}/{path}");
    let (gd, common) = git_dirs(&dir)?;
    (gd.join("HEAD").exists() && common.join("objects").is_dir()).then_some(dir)
}

pub fn registered(wt: &str, path: &str) -> Option<String> {
    let known = declared(wt).gitlinks.iter().any(|p| p == path);
    known.then(|| checkout(wt, path)).flatten()
}

pub fn list(wt: &str) -> Vec<(String, String)> {
    declared(wt)
        .gitlinks
        .iter()
        .filter_map(|p| Some((p.clone(), checkout(wt, p)?)))
        .collect()
}

pub fn gitdir(dir: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in git_dirs(dir)?.0.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{counting, fixture};

    fn repo(dir: &Path) -> String {
        std::fs::create_dir_all(dir).unwrap();
        fixture::run(dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        fixture::run(dir, &["add", "-A"]);
        fixture::run(dir, &["commit", "-q", "-m", "init"]);
        dir.to_string_lossy().into_owned()
    }

    fn setup(tag: &str) -> (PathBuf, String, String) {
        let d = std::env::temp_dir().join(format!("sb-subs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap();
        let (lib, sup) = (repo(&d.join("lib")), repo(&d.join("sup")));
        for at in ["vendor/a", "vendor/b"] {
            fixture::run(&d.join("sup"), &["submodule", "add", "-q", &lib, at]);
        }
        fixture::run(&d.join("sup"), &["commit", "-q", "-m", "subs"]);
        (d, sup, lib)
    }

    fn names(wt: &str) -> Vec<String> {
        list(wt).into_iter().map(|(p, _)| p).collect()
    }

    #[test]
    fn only_registered_checkouts_are_listed() {
        let (d, sup, lib) = setup("list");
        assert_eq!(names(&sup), ["vendor/a", "vendor/b"]);
        assert_eq!(
            gitdir(&format!("{sup}/vendor/a")),
            Some(d.join("sup/.git/modules/vendor/a"))
        );

        repo(&d.join("sup/tools/own"));
        let file = d.join("sup/.gitmodules");
        let mut text = std::fs::read_to_string(&file).unwrap();
        for p in ["tools/own", "../lib", "/etc", ".", "a.txt"] {
            text.push_str(&format!("[submodule \"{p}\"]\n\tpath = {p}\n\turl = x\n"));
        }
        std::fs::write(&file, format!("{text}#{}", "x".repeat(1 << 20))).unwrap();
        assert!(names(&sup).is_empty(), "a huge file is not read");
        std::fs::write(&file, text).unwrap();
        let known = declared(&sup);
        assert_eq!(known.gitlinks, ["vendor/a", "vendor/b"]);
        assert_eq!(known.paths.len(), 4);

        std::fs::remove_dir_all(d.join("sup/vendor/a")).unwrap();
        assert_eq!(names(&sup), ["vendor/b"]);
        std::fs::create_dir(d.join("sup/vendor/a")).unwrap();
        assert_eq!(names(&sup), ["vendor/b"]);
        #[cfg(unix)]
        {
            std::fs::remove_dir(d.join("sup/vendor/a")).unwrap();
            std::os::unix::fs::symlink(&lib, d.join("sup/vendor/a")).unwrap();
            assert_eq!(names(&sup), ["vendor/b"]);
            std::fs::rename(d.join("sup/vendor"), d.join("moved")).unwrap();
            std::os::unix::fs::symlink(d.join("moved"), d.join("sup/vendor")).unwrap();
            assert!(names(&sup).is_empty());
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_huge_list_is_cut_and_a_repeated_path_counts_once() {
        let (d, sup, _) = setup("caps");
        let file = d.join("sup/.gitmodules");
        let own = std::fs::read_to_string(&file).unwrap();
        let entry = |i: usize, p: &str| format!("[submodule \"x{i}\"]\n\tpath = {p}\n\turl = x\n");
        let twice: String = (0..500).map(|i| entry(i, "vendor/a")).collect();
        std::fs::write(&file, format!("{own}{twice}")).unwrap();
        let (list, runs) = counting::dirs(|| names(&sup));
        assert_eq!((list.len(), runs.len()), (2, 2));
        let many: String = (0..500).map(|i| entry(i, &format!("n{i}"))).collect();
        std::fs::write(&file, format!("{own}{many}")).unwrap();
        assert_eq!(names(&sup), ["vendor/a", "vendor/b"]);
        assert_eq!(declared(&sup).paths.len(), MAX_DECLARED);
        std::fs::write(&file, format!("{own}{}", "#\n".repeat(600_000))).unwrap();
        assert!(names(&sup).is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_list_follows_the_index_and_costs_nothing_when_unchanged() {
        let (d, sup, _) = setup("cache");
        assert_eq!(counting::dirs(|| names(&sup)).1.len(), 2);
        assert!(counting::dirs(|| names(&sup)).1.is_empty());
        fixture::run(&d.join("sup"), &["rm", "-q", "-f", "vendor/b"]);
        assert_eq!(names(&sup), ["vendor/a"]);
        assert!(counting::dirs(|| names(&d.join("lib").to_string_lossy()))
            .1
            .is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}
