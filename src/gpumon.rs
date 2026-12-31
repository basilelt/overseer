use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub id: String,
    pub vendor: &'static str,
    pub name: String,
    pub util: Option<f64>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub asleep: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuProc {
    pub pid: u32,
    pub vram: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub gpus: Vec<Gpu>,
    pub procs: Vec<GpuProc>,
    /// The driver did not answer for some figures: they are the last known ones, or missing.
    pub failed: bool,
}

impl Gpu {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "vendor": self.vendor, "name": self.name,
               "util": self.util.map(|u| (u * 10.0).round() / 10.0),
               "vramUsed": self.vram_used, "vramTotal": self.vram_total,
               "asleep": self.asleep})
    }
}

pub fn totals(gpus: &[Gpu]) -> (Option<f64>, u64, u64) {
    let util = gpus
        .iter()
        .filter_map(|g| g.util)
        .fold(None, |a: Option<f64>, u| Some(a.map_or(u, |a| a.max(u))));
    let used = gpus.iter().filter_map(|g| g.vram_used).sum();
    let total = gpus
        .iter()
        .filter(|g| g.vram_used.is_some())
        .filter_map(|g| g.vram_total)
        .sum();
    (util, used, total)
}

pub trait Backend: Send {
    fn read(&mut self) -> Reading;
    fn release(&mut self) {}
}

#[derive(Default)]
pub struct Gpus {
    backends: Vec<Box<dyn Backend>>,
}

impl Gpus {
    pub fn with(backends: Vec<Box<dyn Backend>>) -> Self {
        Gpus { backends }
    }

    pub fn probe() -> Self {
        #[allow(unused_mut)]
        let mut backends: Vec<Box<dyn Backend>> = vec![];
        #[cfg(target_os = "linux")]
        let pci = nvidia_pci(Path::new("/sys/bus/pci/devices"));
        #[cfg(not(target_os = "linux"))]
        let pci: Vec<PathBuf> = vec![];
        if pci.is_empty() {
            backends.extend(open_nvidia(&[]));
        } else {
            backends.push(Box::new(Gated::new(
                pci,
                Box::new(|b: &[String]| open_nvidia(b)),
            )));
        }
        #[cfg(target_os = "linux")]
        {
            let s = Sysfs::detect(Path::new("/sys/class/drm"));
            if !s.cards.is_empty() {
                backends.push(Box::new(s));
            }
        }
        #[cfg(target_os = "macos")]
        {
            let m = Ioreg::detect();
            if let Some(m) = m {
                backends.push(Box::new(m));
            }
        }
        Gpus { backends }
    }

    pub fn is_empty(&self) -> bool {
        self.backends.is_empty()
    }

    pub fn release(&mut self) {
        for b in &mut self.backends {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.release()));
        }
    }

    pub fn read(&mut self) -> Reading {
        let mut out = Reading::default();
        for b in &mut self.backends {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| b.read()))
                .unwrap_or_default();
            out.gpus.extend(r.gpus);
            out.procs.extend(r.procs);
        }
        out
    }
}

enum Ask {
    Read,
    Release,
}

/// How long the last figures stand in for a read that takes its time or fails.
const KEEP: Duration = Duration::from_secs(10);

struct Kept<T> {
    last: Option<(Instant, T)>,
    keep: Duration,
}

impl<T: Clone + Default> Kept<T> {
    fn new(keep: Duration) -> Self {
        Kept { last: None, keep }
    }

    fn note(&mut self, at: Instant, v: &T) {
        self.last = Some((at, v.clone()));
    }

    fn recent(&self) -> T {
        self.last
            .as_ref()
            .filter(|(at, _)| at.elapsed() < self.keep)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    }
}

// Reads the GPUs on a thread of its own, so that a hung driver costs the GPU figures and nothing else.
pub struct Reader {
    ask: Sender<Ask>,
    got: Receiver<Reading>,
    asked: Option<Instant>,
    kept: Kept<Reading>,
}

impl Reader {
    pub fn new(make: impl FnOnce() -> Gpus + Send + 'static) -> Self {
        let (ask, asks) = channel();
        let (out, got) = channel();
        let _ = std::thread::Builder::new()
            .name("gpumon".into())
            .spawn(move || {
                let mut gpus = make();
                for a in asks {
                    match a {
                        Ask::Read => {
                            if out.send(gpus.read()).is_err() {
                                return;
                            }
                        }
                        Ask::Release => gpus.release(),
                    }
                }
            });
        Reader {
            ask,
            got,
            asked: None,
            kept: Kept::new(KEEP),
        }
    }

    pub fn read(&mut self, wait: Duration) -> Reading {
        if let Some(at) = self.asked {
            match self.got.try_recv() {
                Ok(r) => {
                    self.asked = None;
                    if at.elapsed() < self.kept.keep {
                        self.kept.note(at, &r);
                        return r;
                    }
                }
                Err(_) => return self.kept.recent(),
            }
        }
        let at = Instant::now();
        if self.ask.send(Ask::Read).is_err() {
            return Reading::default();
        }
        match self.got.recv_timeout(wait) {
            Ok(r) => {
                self.kept.note(at, &r);
                r
            }
            Err(_) => {
                self.asked = Some(at);
                self.kept.recent()
            }
        }
    }

    pub fn release(&self) {
        let _ = self.ask.send(Ask::Release);
    }

    pub fn shared() -> std::sync::MutexGuard<'static, Reader> {
        static SHARED: OnceLock<Mutex<Reader>> = OnceLock::new();
        SHARED
            .get_or_init(|| Mutex::new(Reader::new(Gpus::probe)))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

fn num(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn text(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

pub fn runtime_asleep(dev: &Path) -> bool {
    text(&dev.join("power/runtime_status")).as_deref() == Some("suspended")
}

/// A card with a screen on stays awake whatever its power setting says.
fn drives_display(dev: &Path) -> bool {
    let list = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten();
    let says = |port: &Path, file, v| text(&port.join(file)).as_deref() == Some(v);
    list(&dev.join("drm"))
        .flat_map(|card| list(&card.path()))
        .map(|port| port.path())
        .any(|port| says(&port, "enabled", "enabled") && !says(&port, "dpms", "Off"))
}

const REST: Duration = Duration::from_secs(30);

// Reading a card counts as use and holds off its power saving, so an idle card that may
// sleep is left alone for a while and keeps its last figures.
struct Rests {
    every: Duration,
    last: Vec<Option<(Instant, Gpu)>>,
}

impl Rests {
    fn new(cards: usize, every: Duration) -> Self {
        Rests {
            every,
            last: vec![None; cards],
        }
    }

    fn at_rest(&self, i: usize) -> Option<&Gpu> {
        let (at, g) = self.last[i].as_ref()?;
        (at.elapsed() < self.every).then_some(g)
    }

    fn note(&mut self, i: usize, dev: &Path, g: &Gpu) {
        let idle = g.util.is_none_or(|u| u < 1.0);
        let may_sleep =
            text(&dev.join("power/control")).as_deref() == Some("auto") && !drives_display(dev);
        self.last[i] = (idle && may_sleep).then(|| (Instant::now(), g.clone()));
    }
}

pub fn nvidia_pci(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return vec![];
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|d| {
            text(&d.join("vendor")).as_deref().and_then(pci_vendor) == Some(0x10de)
                && text(&d.join("class")).is_some_and(|c| c.starts_with("0x03"))
                && std::fs::read_link(d.join("driver"))
                    .is_ok_and(|l| l.file_name().is_some_and(|n| n == "nvidia"))
        })
        .collect();
    out.sort();
    out
}

pub fn open_nvidia(bus: &[String]) -> Option<Box<dyn Backend>> {
    #[cfg(unix)]
    if let Some(n) = nvml::Nvml::open(bus) {
        return Some(Box::new(n));
    }
    Smi::detect(bus).map(|s| Box::new(s) as Box<dyn Backend>)
}

const RETRY_TICKS: u32 = 30;
// By then the last known figures are gone too: a card that never answers must not keep the others awake.
const GIVE_UP: u32 = 5;

type Opener = Box<dyn FnMut(&[String]) -> Option<Box<dyn Backend>> + Send>;

pub struct Gated {
    devs: Vec<PathBuf>,
    open: Opener,
    inner: Option<Box<dyn Backend>>,
    open_set: Vec<usize>,
    wait: u32,
    failed: u32,
    names: Vec<Option<String>>,
    rests: Rests,
    procs: Vec<GpuProc>,
}

impl Gated {
    pub fn new(devs: Vec<PathBuf>, open: Opener) -> Self {
        let names = vec![None; devs.len()];
        let rests = Rests::new(devs.len(), REST);
        Gated {
            rests,
            devs,
            open,
            inner: None,
            open_set: vec![],
            wait: 0,
            failed: 0,
            names,
            procs: vec![],
        }
    }

    fn bus_id(&self, i: usize) -> String {
        self.devs[i]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn sleeping(&self, i: usize) -> Gpu {
        Gpu {
            id: format!("nvidia{i}"),
            vendor: "nvidia",
            name: self.names[i]
                .clone()
                .unwrap_or_else(|| "NVIDIA GPU".to_string()),
            util: Some(0.0),
            asleep: true,
            ..Gpu::default()
        }
    }
}

impl Backend for Gated {
    fn read(&mut self) -> Reading {
        let awake: Vec<usize> = (0..self.devs.len())
            .filter(|&i| !runtime_asleep(&self.devs[i]))
            .collect();
        // One handle reads every card and lists the processes of all, so the cards rest together.
        let resting: Vec<Gpu> = awake
            .iter()
            .map(|&i| self.rests.at_rest(i).cloned())
            .collect::<Option<_>>()
            .unwrap_or_default();
        let (known, awake) = if resting.is_empty() {
            (vec![], awake)
        } else {
            (awake, vec![])
        };
        let mut kept = resting.into_iter();
        if self.inner.is_some() && self.open_set != awake {
            self.inner = None;
            self.open_set.clear();
        }
        if self.inner.is_none() && !awake.is_empty() {
            if self.wait == 0 {
                let bus: Vec<String> = awake.iter().map(|&i| self.bus_id(i)).collect();
                match (self.open)(&bus) {
                    Some(b) => {
                        self.inner = Some(b);
                        self.open_set = awake.clone();
                    }
                    None => self.wait = RETRY_TICKS,
                }
            }
            self.wait = self.wait.saturating_sub(1);
        }
        let mut inner = match self.inner.as_mut() {
            Some(b) => b.read(),
            None => Reading::default(),
        };
        if self.inner.is_some() && inner.gpus.len() != self.open_set.len() {
            self.inner = None;
            self.open_set.clear();
            self.wait = RETRY_TICKS;
            inner = Reading::default();
        }
        if self.inner.is_some() {
            self.failed = if inner.failed { self.failed + 1 } else { 0 };
        }
        for (g, &i) in inner.gpus.iter_mut().zip(&self.open_set) {
            g.id = format!("nvidia{i}");
            self.names[i] = Some(g.name.clone());
            if self.failed == 0 || self.failed >= GIVE_UP {
                self.rests.note(i, &self.devs[i], g);
            }
        }
        if (0..self.devs.len()).all(|i| !awake.contains(&i) || self.rests.at_rest(i).is_some()) {
            self.release();
        }
        let mut gpus = vec![];
        let mut live = inner.gpus.into_iter();
        for i in 0..self.devs.len() {
            if awake.contains(&i) {
                gpus.extend(live.next());
            } else if known.contains(&i) {
                gpus.extend(kept.next());
            } else {
                gpus.push(self.sleeping(i));
            }
        }
        gpus.extend(live);
        if known.is_empty() {
            self.procs = inner.procs;
        }
        Reading {
            gpus,
            procs: self.procs.clone(),
            failed: inner.failed,
        }
    }

    fn release(&mut self) {
        self.inner = None;
        self.open_set.clear();
    }
}

pub fn card_index(name: &str) -> Option<u32> {
    name.strip_prefix("card")?.parse().ok()
}

pub fn pci_vendor(text: &str) -> Option<u32> {
    u32::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok()
}

pub struct SysfsCard {
    pub id: String,
    pub dir: PathBuf,
    pub vendor: &'static str,
    pub name: String,
}

pub struct Sysfs {
    pub cards: Vec<SysfsCard>,
    rests: Rests,
    busy: fn(&Path) -> std::io::Result<String>,
}

impl Sysfs {
    pub fn detect(root: &Path) -> Self {
        let cards = Self::cards(root);
        let rests = Rests::new(cards.len(), REST);
        Sysfs {
            cards,
            rests,
            busy: |p| std::fs::read_to_string(p),
        }
    }

    fn cards(root: &Path) -> Vec<SysfsCard> {
        let mut cards = vec![];
        let Ok(rd) = std::fs::read_dir(root) else {
            return cards;
        };
        let mut names: Vec<(u32, String)> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().into_string().ok()?;
                Some((card_index(&n)?, n))
            })
            .collect();
        names.sort();
        for (_, n) in names {
            let dir = root.join(&n);
            let dev = dir.join("device");
            let vendor = match text(&dev.join("vendor")).as_deref().and_then(pci_vendor) {
                Some(0x1002) => "amd",
                Some(0x8086) => "intel",
                _ => continue,
            };
            let label = if vendor == "amd" { "AMD" } else { "Intel" };
            let name =
                text(&dev.join("product_name")).unwrap_or_else(|| format!("{label} GPU ({n})"));
            cards.push(SysfsCard {
                id: n,
                dir,
                vendor,
                name,
            });
        }
        cards
    }
}

/// The load, or none when the card has no such figure.
fn amd_load(read: std::io::Result<String>) -> Result<Option<f64>, ()> {
    // Older cards have the file but answer EOPNOTSUPP or EINVAL each time.
    const NEVER: [Option<i32>; 2] = [Some(95), Some(22)];
    match read {
        Ok(s) => s
            .trim()
            .parse()
            .map(|v: u64| Some(v.min(100) as f64))
            .map_err(drop),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if NEVER.contains(&e.raw_os_error()) => Ok(None),
        Err(_) => Err(()),
    }
}

impl Backend for Sysfs {
    fn read(&mut self) -> Reading {
        let (rests, busy) = (&mut self.rests, self.busy);
        let gpus = self
            .cards
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let dev = c.dir.join("device");
                if runtime_asleep(&dev) {
                    return Gpu {
                        id: c.id.clone(),
                        vendor: c.vendor,
                        name: c.name.clone(),
                        util: Some(0.0),
                        asleep: true,
                        ..Gpu::default()
                    };
                }
                if let Some(g) = rests.at_rest(i) {
                    return g.clone();
                }
                let mut failed = false;
                let (util, used, total) = if c.vendor == "amd" {
                    let busy = amd_load(busy(&dev.join("gpu_busy_percent")));
                    failed = busy.is_err();
                    (
                        busy.unwrap_or_default(),
                        num(&dev.join("mem_info_vram_used")),
                        num(&dev.join("mem_info_vram_total")),
                    )
                } else {
                    let total = num(&c.dir.join("lmem_total_bytes"));
                    let avail = num(&c.dir.join("lmem_avail_bytes"));
                    (
                        None,
                        total.zip(avail).map(|(t, a)| t.saturating_sub(a)),
                        total,
                    )
                };
                let g = Gpu {
                    id: c.id.clone(),
                    vendor: c.vendor,
                    name: c.name.clone(),
                    util,
                    vram_used: used,
                    vram_total: total,
                    asleep: false,
                };
                if !failed {
                    rests.note(i, &dev, &g);
                }
                g
            })
            .collect();
        Reading {
            gpus,
            procs: vec![],
            failed: false,
        }
    }
}

pub fn parse_smi_gpus(text: &str) -> Vec<Gpu> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            if f.len() < 5 {
                return None;
            }
            let mib = |v: &str| v.parse::<u64>().ok().map(|m| m * 1024 * 1024);
            Some(Gpu {
                id: format!("nvidia{}", f[0]),
                vendor: "nvidia",
                name: f[1].to_string(),
                util: f[2].parse::<f64>().ok().map(|u| u.min(100.0)),
                vram_used: mib(f[3]),
                vram_total: mib(f[4]),
                asleep: false,
            })
        })
        .collect()
}

pub fn parse_smi_procs(text: &str) -> Vec<GpuProc> {
    let mut out: Vec<GpuProc> = vec![];
    for l in text.lines() {
        let mut it = l.split(',').map(str::trim);
        let (Some(pid), Some(mem)) = (it.next(), it.next()) else {
            continue;
        };
        let (Ok(pid), Ok(mib)) = (pid.parse::<u32>(), mem.parse::<u64>()) else {
            continue;
        };
        let vram = mib * 1024 * 1024;
        match out.iter_mut().find(|o| o.pid == pid) {
            Some(o) => o.vram += vram,
            None => out.push(GpuProc { pid, vram }),
        }
    }
    out
}

const TOOL_LIMIT: Duration = Duration::from_secs(5);

pub struct Smi {
    bus: Vec<String>,
    tool: PathBuf,
    limit: Duration,
    skip: u32,
    skip_procs: u32,
    kept: Kept<Vec<Gpu>>,
    kept_procs: Kept<Vec<GpuProc>>,
}

impl Smi {
    fn new(bus: &[String], tool: PathBuf, limit: Duration) -> Self {
        Smi {
            bus: bus.to_vec(),
            tool,
            limit,
            skip: 0,
            skip_procs: 0,
            kept: Kept::new(KEEP),
            kept_procs: Kept::new(KEEP),
        }
    }

    fn run(&self, args: &[&str]) -> Option<String> {
        let mut c = std::process::Command::new(&self.tool);
        if !self.bus.is_empty() {
            c.arg("-i").arg(self.bus.join(","));
        }
        crate::exec::stdout_ok(c.args(args), self.limit)
    }

    fn gpus(&self) -> Vec<Gpu> {
        self.run(&[
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .map(|t| parse_smi_gpus(&t))
        .unwrap_or_default()
    }

    pub fn detect(bus: &[String]) -> Option<Self> {
        let s = Smi::new(bus, "nvidia-smi".into(), TOOL_LIMIT);
        (!s.gpus().is_empty()).then_some(s)
    }
}

impl Smi {
    fn procs(&mut self) -> Vec<GpuProc> {
        if self.skip_procs > 0 {
            self.skip_procs -= 1;
            return self.kept_procs.recent();
        }
        let at = Instant::now();
        let Some(t) = self.run(&[
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader,nounits",
        ]) else {
            self.skip_procs = RETRY_TICKS;
            return self.kept_procs.recent();
        };
        let procs = parse_smi_procs(&t);
        self.kept_procs.note(at, &procs);
        procs
    }
}

impl Backend for Smi {
    fn read(&mut self) -> Reading {
        let mut gpus = vec![];
        if self.skip > 0 {
            self.skip -= 1;
        } else {
            let at = Instant::now();
            gpus = self.gpus();
            if gpus.is_empty() {
                self.skip = RETRY_TICKS;
            } else {
                self.kept.note(at, &gpus);
            }
        }
        if gpus.is_empty() {
            gpus = self.kept.recent();
            let procs = if gpus.is_empty() {
                vec![]
            } else {
                self.kept_procs.recent()
            };
            return Reading {
                failed: true,
                gpus,
                procs,
            };
        }
        Reading {
            gpus,
            procs: self.procs(),
            failed: false,
        }
    }
}

fn ioreg_int(body: &str, key: &str) -> Option<u64> {
    let pat = format!("\"{key}\"=");
    let i = body.find(&pat)? + pat.len();
    let digits: String = body[i..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn ioreg_str(body: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\" = \"");
    let i = body.find(&pat)? + pat.len();
    let end = body[i..].find('"')?;
    Some(body[i..i + end].to_string())
}

pub fn parse_ioreg(text: &str) -> Vec<Gpu> {
    let mut out = vec![];
    for (n, chunk) in text.split("+-o ").skip(1).enumerate() {
        let compact: String = chunk.chars().filter(|c| *c != ' ').collect();
        let util = ioreg_int(&compact, "DeviceUtilization%").map(|v| v.min(100) as f64);
        let used = ioreg_int(&compact, "vramUsedBytes")
            .or_else(|| ioreg_int(&compact, "Inusesystemmemory"));
        if util.is_none() && used.is_none() {
            continue;
        }
        let name = ioreg_str(chunk, "model").unwrap_or_else(|| "GPU".to_string());
        let class = chunk.split_whitespace().next().unwrap_or("");
        let vendor = ioreg_vendor(class, &name);
        let total = ioreg_int(&compact, "vramFreeBytes")
            .zip(ioreg_int(&compact, "vramUsedBytes"))
            .map(|(f, u)| f + u);
        out.push(Gpu {
            id: format!("gpu{n}"),
            vendor,
            name,
            util,
            vram_used: used,
            vram_total: total,
            asleep: false,
        });
    }
    out
}

fn ioreg_vendor(class: &str, name: &str) -> &'static str {
    let any = |keys: &[&str]| keys.iter().any(|k| class.contains(k) || name.contains(k));
    if any(&["Intel"]) {
        "intel"
    } else if any(&["AMD", "Radeon"]) {
        "amd"
    } else if any(&["NVIDIA", "GeForce"]) {
        "nvidia"
    } else if name.starts_with("Apple") || class.starts_with("AGX") || class.starts_with("Apple") {
        "apple"
    } else {
        "unknown"
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
pub struct Ioreg {
    tool: PathBuf,
    limit: Duration,
    skip: u32,
    kept: Kept<Vec<Gpu>>,
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl Ioreg {
    fn new(tool: PathBuf, limit: Duration) -> Self {
        Ioreg {
            tool,
            limit,
            skip: 0,
            kept: Kept::new(KEEP),
        }
    }

    fn run(&self) -> Option<String> {
        let mut c = std::process::Command::new(&self.tool);
        c.args(["-r", "-d", "1", "-w0", "-c", "IOAccelerator"]);
        crate::exec::stdout_ok(&mut c, self.limit)
    }

    #[cfg(target_os = "macos")]
    pub fn detect() -> Option<Self> {
        let m = Ioreg::new("ioreg".into(), TOOL_LIMIT);
        (!parse_ioreg(&m.run()?).is_empty()).then_some(m)
    }
}

#[cfg(any(target_os = "macos", all(test, unix)))]
impl Backend for Ioreg {
    fn read(&mut self) -> Reading {
        let mut out = None;
        let at = Instant::now();
        if self.skip > 0 {
            self.skip -= 1;
        } else {
            out = self.run();
            if out.is_none() {
                self.skip = RETRY_TICKS;
            }
        }
        let failed = out.is_none();
        let gpus = match out {
            Some(t) => {
                let gpus = parse_ioreg(&t);
                self.kept.note(at, &gpus);
                gpus
            }
            None => self.kept.recent(),
        };
        Reading {
            failed,
            gpus,
            procs: vec![],
        }
    }
}

#[cfg(unix)]
mod nvml {
    use super::*;
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Util {
        gpu: c_uint,
        memory: c_uint,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct Mem {
        total: u64,
        free: u64,
        used: u64,
    }

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct MemV2 {
        version: c_uint,
        total: u64,
        reserved: u64,
        free: u64,
        used: u64,
    }

    const MEM_V2_VERSION: c_uint = (std::mem::size_of::<MemV2>() as c_uint) | (2 << 24);
    // Not supported, no permission, function not found, version mismatch: asking again gives the same.
    const NEVER: [c_int; 4] = [3, 4, 13, 25];
    const INSUFFICIENT_SIZE: c_int = 7;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct ProcInfo {
        pid: c_uint,
        used: u64,
        gpu_instance: c_uint,
        compute_instance: c_uint,
    }

    type Init = unsafe extern "C" fn() -> c_int;
    type Count = unsafe extern "C" fn(*mut c_uint) -> c_int;
    type Handle = unsafe extern "C" fn(c_uint, *mut *mut c_void) -> c_int;
    type Name = unsafe extern "C" fn(*mut c_void, *mut c_char, c_uint) -> c_int;
    type Rates = unsafe extern "C" fn(*mut c_void, *mut Util) -> c_int;
    type MemInfo = unsafe extern "C" fn(*mut c_void, *mut Mem) -> c_int;
    type MemInfo2 = unsafe extern "C" fn(*mut c_void, *mut MemV2) -> c_int;
    type Procs = unsafe extern "C" fn(*mut c_void, *mut c_uint, *mut ProcInfo) -> c_int;
    type ByBus = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int;
    type Shutdown = unsafe extern "C" fn() -> c_int;

    struct Dev {
        h: *mut c_void,
        id: String,
        name: String,
        util: Kept<Option<f64>>,
        vram: Kept<Option<(u64, u64)>>,
        compute: Kept<Option<Vec<ProcInfo>>>,
        graphics: Kept<Option<Vec<ProcInfo>>>,
    }

    pub struct Nvml {
        lib: *mut c_void,
        devs: Vec<Dev>,
        rates: Rates,
        mem: MemInfo,
        mem2: Option<MemInfo2>,
        compute: Option<Procs>,
        graphics: Option<Procs>,
        shutdown: Option<Shutdown>,
    }

    unsafe impl Send for Nvml {}

    unsafe fn sym<T: Copy>(lib: *mut c_void, name: &str) -> Option<T> {
        let c = CString::new(name).ok()?;
        let p = libc::dlsym(lib, c.as_ptr());
        (!p.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, T>(&p))
    }

    impl Nvml {
        pub fn open(bus: &[String]) -> Option<Self> {
            for name in ["libnvidia-ml.so.1", "libnvidia-ml.so", "libnvidia-ml.dylib"] {
                let c = CString::new(name).ok()?;
                let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                if lib.is_null() {
                    continue;
                }
                if let Some(n) = unsafe { Self::init(lib, bus) } {
                    return Some(n);
                }
                unsafe { libc::dlclose(lib) };
            }
            None
        }

        unsafe fn init(lib: *mut c_void, bus: &[String]) -> Option<Self> {
            let init: Init = sym(lib, "nvmlInit_v2").or_else(|| sym(lib, "nvmlInit"))?;
            let count: Count = sym(lib, "nvmlDeviceGetCount_v2")?;
            let handle: Handle = sym(lib, "nvmlDeviceGetHandleByIndex_v2")?;
            let name: Name = sym(lib, "nvmlDeviceGetName")?;
            let rates: Rates = sym(lib, "nvmlDeviceGetUtilizationRates")?;
            let mem: MemInfo = sym(lib, "nvmlDeviceGetMemoryInfo")?;
            let shutdown: Option<Shutdown> = sym(lib, "nvmlShutdown");
            let by_bus: Option<ByBus> = sym(lib, "nvmlDeviceGetHandleByPciBusId_v2");
            if !bus.is_empty() && by_bus.is_none() {
                return None;
            }
            if init() != 0 {
                return None;
            }
            let mut n: c_uint = 0;
            let mut devs = vec![];
            if bus.is_empty() && count(&mut n) == 0 {
                n = n.min(16);
            } else {
                n = bus.len().min(16) as c_uint;
            }
            if n > 0 {
                for i in 0..n {
                    let mut h: *mut c_void = std::ptr::null_mut();
                    let rc = match (by_bus, bus.get(i as usize)) {
                        (Some(f), Some(b)) => match CString::new(b.as_str()) {
                            Ok(c) => f(c.as_ptr(), &mut h),
                            Err(_) => continue,
                        },
                        _ => handle(i, &mut h),
                    };
                    if rc != 0 || h.is_null() {
                        continue;
                    }
                    let mut buf = [0 as c_char; 96];
                    let label = if name(h, buf.as_mut_ptr(), buf.len() as c_uint) == 0 {
                        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
                    } else {
                        format!("NVIDIA GPU {i}")
                    };
                    devs.push(Dev {
                        h,
                        id: format!("nvidia{i}"),
                        name: label,
                        util: Kept::new(KEEP),
                        vram: Kept::new(KEEP),
                        compute: Kept::new(KEEP),
                        graphics: Kept::new(KEEP),
                    });
                }
            }
            if devs.is_empty() {
                if let Some(s) = shutdown {
                    s();
                }
                return None;
            }
            Some(Nvml {
                lib,
                devs,
                rates,
                mem,
                mem2: sym(lib, "nvmlDeviceGetMemory_v2")
                    .or_else(|| sym(lib, "nvmlDeviceGetMemoryInfo_v2")),
                compute: sym(lib, "nvmlDeviceGetComputeRunningProcesses_v3"),
                graphics: sym(lib, "nvmlDeviceGetGraphicsRunningProcesses_v3"),
                shutdown,
            })
        }

        fn procs(f: Option<Procs>, h: *mut c_void) -> Option<Vec<ProcInfo>> {
            let f = f?;
            fetch_procs(|n, buf| unsafe { f(h, n, buf) })
        }
    }

    fn fetch_procs(
        mut call: impl FnMut(&mut c_uint, *mut ProcInfo) -> c_int,
    ) -> Option<Vec<ProcInfo>> {
        let mut cap = 64usize;
        for _ in 0..4 {
            let mut buf = vec![ProcInfo::default(); cap];
            let mut n = cap as c_uint;
            match call(&mut n, buf.as_mut_ptr()) {
                0 => {
                    buf.truncate((n as usize).min(cap));
                    return Some(buf);
                }
                INSUFFICIENT_SIZE => cap = ((n as usize).max(cap) + 16).min(65536),
                _ => return None,
            }
        }
        None
    }

    fn add_device_procs(out: &mut Vec<GpuProc>, lists: &[&[ProcInfo]]) {
        let mut per: Vec<GpuProc> = vec![];
        for p in lists
            .iter()
            .flat_map(|l| l.iter())
            .filter(|p| p.used != u64::MAX)
        {
            match per.iter_mut().find(|o| o.pid == p.pid) {
                Some(o) => o.vram = o.vram.max(p.used),
                None => per.push(GpuProc {
                    pid: p.pid,
                    vram: p.used,
                }),
            }
        }
        for p in per {
            match out.iter_mut().find(|o| o.pid == p.pid) {
                Some(o) => o.vram += p.vram,
                None => out.push(p),
            }
        }
    }

    /// The figure, or none when the card has no such figure.
    fn answer<T>(code: c_int, v: T) -> Result<Option<T>, ()> {
        match code {
            0 => Ok(Some(v)),
            c if NEVER.contains(&c) => Ok(None),
            _ => Err(()),
        }
    }

    fn pick_mem(
        v2: Option<&dyn Fn(&mut MemV2) -> c_int>,
        v1: &dyn Fn(&mut Mem) -> c_int,
    ) -> Result<Option<(u64, u64)>, ()> {
        if let Some(f) = v2 {
            let mut m = MemV2 {
                version: MEM_V2_VERSION,
                ..MemV2::default()
            };
            if f(&mut m) == 0 {
                return Ok(Some((m.used, m.total)));
            }
        }
        let mut m = Mem::default();
        let code = v1(&mut m);
        answer(code, (m.used, m.total))
    }

    impl<T: Clone> Kept<Option<T>> {
        /// The answer, or the last one while it is recent.
        fn or_last(&mut self, at: Instant, r: Result<Option<T>, ()>) -> Option<T> {
            match r {
                Ok(v) => {
                    self.note(at, &v);
                    v
                }
                Err(()) => self.recent(),
            }
        }
    }

    impl Backend for Nvml {
        fn read(&mut self) -> Reading {
            let mut r = Reading::default();
            for d in &mut self.devs {
                let (at, h) = (Instant::now(), d.h);
                let mut u = Util::default();
                let code = unsafe { (self.rates)(h, &mut u) };
                let util = answer(code, u.gpu as f64);
                let v2 = self.mem2.map(|f| move |m: &mut MemV2| unsafe { f(h, m) });
                let mem = pick_mem(
                    v2.as_ref().map(|f| f as &dyn Fn(&mut MemV2) -> c_int),
                    &|m| unsafe { (self.mem)(h, m) },
                );
                let c = Self::procs(self.compute, h);
                let g = Self::procs(self.graphics, h);
                r.failed |= util.is_err() || mem.is_err();
                let util = d.util.or_last(at, util);
                let mem = d.vram.or_last(at, mem);
                r.gpus.push(Gpu {
                    id: d.id.clone(),
                    vendor: "nvidia",
                    name: d.name.clone(),
                    util,
                    vram_used: mem.map(|m| m.0),
                    vram_total: mem.map(|m| m.1),
                    asleep: false,
                });
                let c = d
                    .compute
                    .or_last(at, c.map(Some).ok_or(()))
                    .unwrap_or_default();
                let g = d
                    .graphics
                    .or_last(at, g.map(Some).ok_or(()))
                    .unwrap_or_default();
                add_device_procs(&mut r.procs, &[&c, &g]);
            }
            r
        }
    }

    impl Drop for Nvml {
        fn drop(&mut self) {
            unsafe {
                if let Some(s) = self.shutdown {
                    s();
                }
                libc::dlclose(self.lib);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn pi(pid: u32, used: u64) -> ProcInfo {
            ProcInfo {
                pid,
                used,
                ..ProcInfo::default()
            }
        }

        #[test]
        fn process_on_two_gpus_sums_but_compute_and_graphics_do_not_double_count() {
            let mut out = vec![];
            add_device_procs(&mut out, &[&[pi(1, 100), pi(2, 5)], &[pi(1, 100)]]);
            add_device_procs(&mut out, &[&[pi(1, 30)], &[pi(3, u64::MAX)]]);
            assert_eq!(
                out,
                vec![GpuProc { pid: 1, vram: 130 }, GpuProc { pid: 2, vram: 5 }]
            );
        }

        #[test]
        fn more_than_64_processes_grow_the_buffer() {
            let mut calls = 0;
            let got = fetch_procs(|n, buf| {
                calls += 1;
                let want = 200u32;
                if *n < want {
                    *n = want;
                    return INSUFFICIENT_SIZE;
                }
                for i in 0..want {
                    unsafe { *buf.add(i as usize) = pi(i, 1) };
                }
                *n = want;
                0
            });
            assert_eq!(got.unwrap().len(), 200);
            assert_eq!(calls, 2);
        }

        #[test]
        fn other_errors_and_endless_growth_return_nothing() {
            assert!(fetch_procs(|_, _| 3).is_none());
            assert!(fetch_procs(|n, _| {
                *n += 1;
                INSUFFICIENT_SIZE
            })
            .is_none());
        }

        static BROKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

        fn rc() -> c_int {
            BROKEN.load(std::sync::atomic::Ordering::SeqCst) as c_int
        }

        unsafe extern "C" fn rates(_: *mut c_void, u: *mut Util) -> c_int {
            (*u).gpu = 7;
            rc()
        }

        unsafe extern "C" fn memory(_: *mut c_void, m: *mut Mem) -> c_int {
            (*m).used = 10;
            (*m).total = 20;
            rc()
        }

        unsafe extern "C" fn running(_: *mut c_void, n: *mut c_uint, p: *mut ProcInfo) -> c_int {
            *n = 1;
            *p = pi(42, 9);
            rc()
        }

        #[test]
        fn figures_outlive_a_library_that_returns_errors_for_a_while_only() {
            let mut n = Nvml {
                lib: unsafe { libc::dlopen(std::ptr::null(), libc::RTLD_NOW) },
                devs: vec![Dev {
                    h: std::ptr::null_mut(),
                    id: "nvidia0".into(),
                    name: "GTX".into(),
                    util: Kept::new(KEEP),
                    vram: Kept::new(KEEP),
                    compute: Kept::new(KEEP),
                    graphics: Kept::new(KEEP),
                }],
                rates,
                mem: memory,
                mem2: None,
                compute: Some(running),
                graphics: None,
                shutdown: None,
            };
            let good = n.read();
            let g = &good.gpus[0];
            assert_eq!(
                (g.util, g.vram_used, g.vram_total),
                (Some(7.0), Some(10), Some(20))
            );
            assert_eq!((good.procs.len(), good.failed), (1, false));
            BROKEN.store(true, std::sync::atomic::Ordering::SeqCst);
            let old = Reading {
                failed: true,
                ..good.clone()
            };
            assert_eq!((n.read(), n.read()), (old.clone(), old));
            let d = &mut n.devs[0];
            d.util.keep = Duration::ZERO;
            d.vram.keep = Duration::ZERO;
            d.compute.keep = Duration::ZERO;
            let none = n.read();
            let g = &none.gpus[0];
            assert_eq!(
                (g.util, g.vram_used, none.procs.len(), none.failed),
                (None, None, 0, true)
            );
            BROKEN.store(false, std::sync::atomic::Ordering::SeqCst);
            assert_eq!(n.read(), good);
        }

        #[test]
        fn memory_prefers_v2_used_which_excludes_reserved() {
            let v2 = |m: &mut MemV2| {
                assert_eq!(m.version >> 24, 2);
                m.total = 4096;
                m.used = 1516;
                0
            };
            let v1 = |m: &mut Mem| {
                m.total = 4096;
                m.used = 1580;
                0
            };
            assert_eq!(pick_mem(Some(&v2), &v1), Ok(Some((1516, 4096))));
            assert_eq!(pick_mem(None, &v1), Ok(Some((1580, 4096))));
            assert_eq!(pick_mem(Some(&|_| 3), &v1), Ok(Some((1580, 4096))));
            assert_eq!(pick_mem(Some(&|_| 3), &|_| 3), Ok(None));
            assert_eq!(pick_mem(Some(&|_| 3), &|_| 9), Err(()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn card(root: &Path, name: &str, vendor: &str, files: &[(&str, &str)]) {
        let dev = root.join(name).join("device");
        fs::create_dir_all(&dev).unwrap();
        fs::write(dev.join("vendor"), format!("{vendor}\n")).unwrap();
        for (f, v) in files {
            let p = root.join(name).join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, v).unwrap();
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gpumon-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn amd_sysfs_reads_busy_and_vram() {
        let r = tmp("amd");
        card(
            &r,
            "card1",
            "0x1002",
            &[
                ("device/gpu_busy_percent", "37\n"),
                ("device/mem_info_vram_used", "2147483648\n"),
                ("device/mem_info_vram_total", "8589934592\n"),
                ("device/product_name", "Radeon RX 7600\n"),
            ],
        );
        fs::create_dir_all(r.join("card1-HDMI-A-1")).unwrap();
        fs::create_dir_all(r.join("renderD128")).unwrap();
        let mut s = Sysfs::detect(&r);
        assert_eq!(s.cards.len(), 1);
        let g = &s.read().gpus[0];
        assert_eq!(g.vendor, "amd");
        assert_eq!(g.name, "Radeon RX 7600");
        assert_eq!(g.util, Some(37.0));
        assert_eq!(g.vram_used, Some(2147483648));
        assert_eq!(g.vram_total, Some(8589934592));
    }

    #[test]
    fn amd_without_counters_reports_nulls_and_default_name() {
        let r = tmp("amd-null");
        card(&r, "card0", "0x1002", &[]);
        let mut s = Sysfs::detect(&r);
        let g = &s.read().gpus[0];
        assert_eq!(g.name, "AMD GPU (card0)");
        assert_eq!((g.util, g.vram_used, g.vram_total), (None, None, None));
    }

    #[test]
    fn intel_reports_lmem_but_no_utilisation() {
        let r = tmp("intel");
        card(
            &r,
            "card0",
            "0x8086",
            &[
                ("gt_act_freq_mhz", "300\n"),
                ("gt_max_freq_mhz", "1200\n"),
                ("lmem_total_bytes", "1000\n"),
                ("lmem_avail_bytes", "400\n"),
            ],
        );
        let g = Sysfs::detect(&r).read().gpus.remove(0);
        assert_eq!(g.vendor, "intel");
        assert_eq!(g.util, None);
        assert_eq!((g.vram_used, g.vram_total), (Some(600), Some(1000)));
    }

    #[test]
    fn nvidia_and_unknown_vendors_are_left_to_nvml() {
        let r = tmp("nv");
        card(&r, "card0", "0x10de", &[]);
        card(&r, "card1", "0x1af4", &[]);
        assert!(Sysfs::detect(&r).cards.is_empty());
    }

    #[test]
    fn smi_csv_parses_gpus_and_aggregates_processes() {
        let g = parse_smi_gpus(
            "0, NVIDIA GeForce RTX 4090, 12, 1024, 24564\n1, Tesla T4, [N/A], 0, 15360\nbad\n",
        );
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].id, "nvidia0");
        assert_eq!(g[0].util, Some(12.0));
        assert_eq!(g[0].vram_used, Some(1024 * 1048576));
        assert_eq!(g[1].util, None);
        let p = parse_smi_procs("123, 500\n123, 100\n77, [N/A]\nx, 1\n");
        assert_eq!(
            p,
            vec![GpuProc {
                pid: 123,
                vram: 600 * 1048576
            }]
        );
        assert!(parse_smi_gpus("").is_empty());
    }

    #[test]
    fn missing_drm_root_is_silent() {
        assert!(Sysfs::detect(Path::new("/nonexistent/drm"))
            .cards
            .is_empty());
    }

    #[test]
    fn card_names_and_vendor_ids_parse() {
        assert_eq!(card_index("card12"), Some(12));
        assert_eq!(card_index("card0-DP-1"), None);
        assert_eq!(card_index("renderD128"), None);
        assert_eq!(pci_vendor("0x10de\n"), Some(0x10de));
        assert_eq!(pci_vendor("zz"), None);
    }

    const IOREG: &str = r#"+-o AGXAcceleratorG14G  <class AGXAcceleratorG14G, id 0x100000a1c, registered, matched, active, busy 0 (0 ms), retain 22>
    {
      "model" = "Apple M2 Pro"
      "PerformanceStatistics" = {"Device Utilization %"=42,"Renderer Utilization %"=40,"In use system memory"=1073741824,"Alloc system memory"=2147483648}
    }
"#;

    #[test]
    fn ioreg_apple_silicon_utilisation_and_memory() {
        let g = parse_ioreg(IOREG);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].vendor, "apple");
        assert_eq!(g[0].name, "Apple M2 Pro");
        assert_eq!(g[0].util, Some(42.0));
        assert_eq!(g[0].vram_used, Some(1073741824));
        assert_eq!(g[0].vram_total, None);
    }

    #[test]
    fn ioreg_discrete_amd_has_vram_total() {
        let t = r#"+-o AMDRadeonX6000_AMDNavi10Graphics  <class X>
    {
      "model" = "AMD Radeon Pro 5500M"
      "PerformanceStatistics" = {"Device Utilization %"=7,"vramUsedBytes"=1000,"vramFreeBytes"=3000}
    }
"#;
        let g = parse_ioreg(t);
        assert_eq!(g[0].vendor, "amd");
        assert_eq!((g[0].vram_used, g[0].vram_total), (Some(1000), Some(4000)));
    }

    #[test]
    fn ioreg_garbage_and_empty_yield_nothing() {
        assert!(parse_ioreg("").is_empty());
        assert!(parse_ioreg("+-o Foo\n { \"x\" = 1 }").is_empty());
    }

    #[test]
    fn totals_use_max_util_and_sum_vram() {
        let g = |u, used, total| Gpu {
            util: u,
            vram_used: used,
            vram_total: total,
            ..Gpu::default()
        };
        let (u, used, total) = totals(&[
            g(Some(10.0), Some(5), Some(10)),
            g(Some(60.0), Some(1), Some(2)),
            g(None, None, None),
        ]);
        assert_eq!((u, used, total), (Some(60.0), 6, 12));
        assert_eq!(totals(&[]), (None, 0, 0));
    }

    struct Fake(std::sync::Arc<std::sync::atomic::AtomicUsize>, bool);
    impl Backend for Fake {
        fn read(&mut self) -> Reading {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.1 {
                panic!("driver blew up");
            }
            Reading {
                gpus: vec![Gpu {
                    id: "g".into(),
                    ..Gpu::default()
                }],
                procs: vec![GpuProc { pid: 1, vram: 2 }],
                failed: false,
            }
        }
    }

    #[test]
    fn a_panicking_backend_does_not_poison_the_others() {
        let n: std::sync::Arc<std::sync::atomic::AtomicUsize> = Default::default();
        let mut g = Gpus::with(vec![
            Box::new(Fake(n.clone(), true)),
            Box::new(Fake(n.clone(), false)),
        ]);
        let r = g.read();
        assert_eq!(r.gpus.len(), 1);
        assert_eq!(r.procs.len(), 1);
    }

    #[test]
    fn json_rounds_util_and_keeps_nulls() {
        let j = Gpu {
            id: "a".into(),
            vendor: "amd",
            name: "n".into(),
            util: Some(12.345),
            vram_used: None,
            vram_total: None,
            asleep: true,
        }
        .to_json();
        assert_eq!(j["asleep"], true);
        assert_eq!(j["util"], 12.3);
        assert!(j["vramUsed"].is_null());
    }

    #[test]
    fn suspended_amd_card_is_not_read() {
        let r = tmp("amd-asleep");
        card(
            &r,
            "card0",
            "0x1002",
            &[
                ("device/power/runtime_status", "suspended\n"),
                ("device/gpu_busy_percent", "99\n"),
                ("device/mem_info_vram_used", "5\n"),
            ],
        );
        let g = Sysfs::detect(&r).read().gpus.remove(0);
        assert!(g.asleep);
        assert_eq!((g.util, g.vram_used, g.vram_total), (Some(0.0), None, None));
        fs::write(r.join("card0/device/power/runtime_status"), "active\n").unwrap();
        let g = Sysfs::detect(&r).read().gpus.remove(0);
        assert!(!g.asleep);
        assert_eq!(g.util, Some(99.0));
    }

    fn pci(root: &Path, addr: &str, vendor: &str, class: &str, status: &str) -> PathBuf {
        pci_drv(root, addr, vendor, class, status, "nvidia")
    }

    fn pci_drv(
        root: &Path,
        addr: &str,
        vendor: &str,
        class: &str,
        status: &str,
        driver: &str,
    ) -> PathBuf {
        let d = root.join(addr);
        fs::create_dir_all(d.join("power")).unwrap();
        fs::write(d.join("vendor"), vendor).unwrap();
        fs::write(d.join("class"), class).unwrap();
        fs::write(d.join("power/runtime_status"), status).unwrap();
        let drv = root.join("drivers").join(driver);
        fs::create_dir_all(&drv).unwrap();
        let _ = std::os::unix::fs::symlink(&drv, d.join("driver"));
        d
    }

    #[test]
    fn nvidia_pci_lists_only_display_functions() {
        let r = tmp("pci");
        pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        pci(&r, "0000:01:00.1", "0x10de\n", "0x040300\n", "active\n");
        pci(&r, "0000:00:02.0", "0x8086\n", "0x030000\n", "active\n");
        assert_eq!(nvidia_pci(&r), vec![r.join("0000:01:00.0")]);
        assert!(nvidia_pci(Path::new("/nonexistent/pci")).is_empty());
    }

    struct Count(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl Backend for Count {
        fn read(&mut self) -> Reading {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Reading {
                gpus: vec![Gpu {
                    id: "nvidia0".into(),
                    vendor: "nvidia",
                    name: "GTX".into(),
                    util: Some(40.0),
                    ..Gpu::default()
                }],
                procs: vec![],
                failed: false,
            }
        }
    }

    #[test]
    fn suspended_nvidia_is_neither_opened_nor_read_until_it_wakes() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::Arc;
        let r = tmp("gate");
        let d = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "suspended\n");
        let opens = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(AtomicUsize::new(0));
        let (o, rd) = (opens.clone(), reads.clone());
        let mut g = Gated::new(
            vec![d.clone()],
            Box::new(move |_b: &[String]| {
                o.fetch_add(1, SeqCst);
                Some(Box::new(Count(rd.clone())) as Box<dyn Backend>)
            }),
        );
        for _ in 0..3 {
            let x = g.read().gpus.remove(0);
            assert!(x.asleep);
            assert_eq!((x.vendor, x.util, x.vram_used), ("nvidia", Some(0.0), None));
        }
        assert_eq!((opens.load(SeqCst), reads.load(SeqCst)), (0, 0));
        fs::write(d.join("power/runtime_status"), "active\n").unwrap();
        let x = g.read().gpus.remove(0);
        assert!(!x.asleep);
        assert_eq!(x.util, Some(40.0));
        g.read();
        assert_eq!((opens.load(SeqCst), reads.load(SeqCst)), (1, 2));
        fs::write(d.join("power/runtime_status"), "suspended\n").unwrap();
        let x = g.read().gpus.remove(0);
        assert_eq!((x.asleep, x.name.as_str()), (true, "GTX"));
        assert_eq!(reads.load(SeqCst), 2);
    }

    struct Tracked {
        live: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        shut: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        names: Vec<String>,
    }
    impl Backend for Tracked {
        fn read(&mut self) -> Reading {
            Reading {
                gpus: self
                    .names
                    .iter()
                    .map(|n| Gpu {
                        id: "x".into(),
                        vendor: "nvidia",
                        name: n.clone(),
                        util: Some(10.0),
                        vram_used: Some(1),
                        vram_total: Some(2),
                        ..Gpu::default()
                    })
                    .collect(),
                procs: vec![],
                failed: false,
            }
        }
    }
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.live.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            self.shut.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    type Opened = std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>>;

    fn tracked_gate(
        devs: Vec<PathBuf>,
    ) -> (
        Gated,
        Opened,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::{Arc, Mutex};
        let opened: Opened = Arc::new(Mutex::new(vec![]));
        let live = Arc::new(AtomicUsize::new(0));
        let shut = Arc::new(AtomicUsize::new(0));
        let (o, l, sh) = (opened.clone(), live.clone(), shut.clone());
        let g = Gated::new(
            devs,
            Box::new(move |b: &[String]| {
                o.lock().unwrap().push(b.to_vec());
                l.fetch_add(1, SeqCst);
                Some(Box::new(Tracked {
                    live: l.clone(),
                    shut: sh.clone(),
                    names: b.iter().map(|x| format!("card {x}")).collect(),
                }) as Box<dyn Backend>)
            }),
        );
        (g, opened, shut)
    }

    #[test]
    fn a_suspended_gpu_is_skipped_while_its_awake_sibling_is_queried_by_bus_id() {
        let r = tmp("gate2");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "suspended\n");
        let b = pci(&r, "0000:02:00.0", "0x10de\n", "0x030200\n", "active\n");
        let (mut g, opened, _) = tracked_gate(vec![a, b]);
        for _ in 0..3 {
            let x = g.read().gpus;
            assert_eq!(x.len(), 2);
            assert!((x[0].id.as_str(), x[0].asleep) == ("nvidia0", true));
            assert!((x[1].id.as_str(), x[1].asleep) == ("nvidia1", false));
            assert_eq!(x[1].name, "card 0000:02:00.0");
            assert_eq!(x[1].util, Some(10.0));
        }
        assert_eq!(
            *opened.lock().unwrap(),
            vec![vec!["0000:02:00.0".to_string()]]
        );
    }

    #[test]
    fn a_card_falling_asleep_closes_the_handle_and_reopens_without_it() {
        use std::sync::atomic::Ordering::SeqCst;
        let r = tmp("gate4");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        let b = pci(&r, "0000:02:00.0", "0x10de\n", "0x030200\n", "active\n");
        let (mut g, opened, shut) = tracked_gate(vec![a.clone(), b.clone()]);
        assert!(g.read().gpus.iter().all(|x| !x.asleep));
        assert_eq!(opened.lock().unwrap()[0].len(), 2);
        fs::write(a.join("power/runtime_status"), "suspended\n").unwrap();
        let x = g.read().gpus;
        assert!(x[0].asleep && !x[1].asleep);
        assert_eq!(shut.load(SeqCst), 1);
        assert_eq!(opened.lock().unwrap()[1], vec!["0000:02:00.0".to_string()]);
        fs::write(b.join("power/runtime_status"), "suspended\n").unwrap();
        assert!(g.read().gpus.iter().all(|x| x.asleep));
        assert_eq!(shut.load(SeqCst), 2);
        assert_eq!(opened.lock().unwrap().len(), 2);
        fs::write(b.join("power/runtime_status"), "active\n").unwrap();
        assert!(!g.read().gpus[1].asleep);
        assert_eq!(opened.lock().unwrap().len(), 3);
    }

    #[test]
    fn release_closes_the_handle_and_the_next_awake_read_reopens_it() {
        use std::sync::atomic::Ordering::SeqCst;
        let r = tmp("gate5");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        let (mut g, opened, shut) = tracked_gate(vec![a]);
        g.read();
        g.read();
        assert_eq!((opened.lock().unwrap().len(), shut.load(SeqCst)), (1, 0));
        g.release();
        assert_eq!(shut.load(SeqCst), 1);
        g.release();
        assert_eq!(shut.load(SeqCst), 1);
        assert!(!g.read().gpus[0].asleep);
        assert_eq!(opened.lock().unwrap().len(), 2);
    }

    #[test]
    fn a_backend_missing_a_card_is_closed_and_retried_instead_of_misattributed() {
        use std::sync::atomic::Ordering::SeqCst;
        let r = tmp("gate6");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        let b = pci(&r, "0000:02:00.0", "0x10de\n", "0x030200\n", "active\n");
        let (mut g, opened, shut) = tracked_gate(vec![a, b]);
        g.open = {
            let mut real = std::mem::replace(&mut g.open, Box::new(|_| None));
            Box::new(move |bus: &[String]| real(&bus[..1]))
        };
        assert!(g.read().gpus.is_empty());
        assert_eq!(shut.load(SeqCst), 1);
        for _ in 0..3 {
            g.read();
        }
        assert_eq!(opened.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_idle_card_that_may_sleep_is_left_alone_for_a_while() {
        use std::sync::atomic::Ordering::SeqCst;
        let r = tmp("gate-rest");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        let b = pci(&r, "0000:02:00.0", "0x10de\n", "0x030200\n", "active\n");
        fs::write(a.join("power/control"), "auto\n").unwrap();
        fs::write(b.join("power/control"), "on\n").unwrap();
        let (mut g, opened, shut) = tracked_gate(vec![a.clone(), b]);
        g.read();
        g.read();
        assert_eq!(opened.lock().unwrap().len(), 1, "a busy card is still read");

        let c = pci(&r, "0000:03:00.0", "0x10de\n", "0x030200\n", "active\n");
        fs::write(c.join("power/control"), "auto\n").unwrap();
        let (mut g, opened, _) = tracked_gate(vec![a.clone(), c]);
        g.open = idle_open(std::mem::replace(&mut g.open, Box::new(|_| None)));
        g.read();
        g.rests.last[1] = None;
        let r2 = g.read();
        assert_eq!((r2.gpus.len(), r2.procs.len()), (2, 1));
        assert_eq!(
            opened.lock().unwrap().len(),
            2,
            "both are read again together"
        );
        assert!(g.rests.last[1].is_some());

        let (mut g, opened, shut2) = tracked_gate(vec![a.clone()]);
        g.open = idle_open(std::mem::replace(&mut g.open, Box::new(|_| None)));
        for _ in 0..5 {
            let mut r = g.read();
            let x = r.gpus.remove(0);
            assert_eq!((x.util, x.asleep, x.vram_used), (Some(0.0), false, Some(1)));
            assert_eq!(r.procs, [GpuProc { pid: 9, vram: 1 }]);
        }
        assert_eq!((opened.lock().unwrap().len(), shut2.load(SeqCst)), (1, 1));
        fs::write(a.join("power/runtime_status"), "suspended\n").unwrap();
        let r = g.read();
        assert!(r.gpus[0].asleep && r.procs.is_empty());
        fs::write(a.join("power/runtime_status"), "active\n").unwrap();
        g.rests.every = Duration::ZERO;
        g.read();
        assert_eq!(opened.lock().unwrap().len(), 2);
        assert_eq!(shut.load(SeqCst), 0);
    }

    #[test]
    fn a_failed_read_does_not_let_the_card_rest() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::sync::Arc;
        let r = tmp("gate-kept");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        fs::create_dir_all(a.join("power")).unwrap();
        fs::write(a.join("power/control"), "auto\n").unwrap();
        struct Failing(Arc<AtomicBool>, Option<f64>);
        impl Backend for Failing {
            fn read(&mut self) -> Reading {
                Reading {
                    gpus: vec![Gpu {
                        util: self.1,
                        ..Gpu::default()
                    }],
                    procs: vec![],
                    failed: self.0.load(SeqCst),
                }
            }
        }
        for util in [Some(0.0), None] {
            let failing = Arc::new(AtomicBool::new(true));
            let f = failing.clone();
            let open: Opener =
                Box::new(move |_| Some(Box::new(Failing(f.clone(), util)) as Box<dyn Backend>));
            let mut g = Gated::new(vec![a.clone()], open);
            for _ in 1..GIVE_UP {
                assert!(g.read().failed);
                assert!(g.rests.at_rest(0).is_none());
            }
            failing.store(false, SeqCst);
            assert!(!g.read().failed);
            assert!(g.rests.at_rest(0).is_some());
            failing.store(true, SeqCst);
            g.rests.last = vec![None];
            for n in 1..=GIVE_UP {
                assert!(g.read().failed);
                assert_eq!(g.rests.at_rest(0).is_some(), n == GIVE_UP);
            }
            g.rests.last = vec![None];
            g.read();
            assert!(g.rests.at_rest(0).is_some());
        }
    }

    struct Idle(Box<dyn Backend>);
    impl Backend for Idle {
        fn read(&mut self) -> Reading {
            let mut r = self.0.read();
            r.gpus.iter_mut().for_each(|g| g.util = Some(0.0));
            r.procs = vec![GpuProc { pid: 9, vram: 1 }];
            r
        }
    }

    fn idle_open(mut real: Opener) -> Opener {
        Box::new(move |bus| Some(Box::new(Idle(real(bus)?)) as Box<dyn Backend>))
    }

    #[test]
    fn an_idle_amd_card_that_may_sleep_keeps_its_last_figures() {
        let r = tmp("amd-rest");
        let busy = r.join("card0/device/gpu_busy_percent");
        card(
            &r,
            "card0",
            "0x1002",
            &[
                ("device/power/control", "auto\n"),
                ("device/gpu_busy_percent", "40\n"),
                ("device/mem_info_vram_used", "5\n"),
            ],
        );
        let mut s = Sysfs::detect(&r);
        let mut read = |v: &str| {
            fs::write(&busy, v).unwrap();
            s.read().gpus.remove(0).util
        };
        assert_eq!((read(""), read("40\n")), (None, Some(40.0)));
        assert_eq!(read("0\n"), Some(0.0));
        assert_eq!(read("90\n"), Some(0.0));
        s.rests.every = Duration::ZERO;
        assert_eq!(s.read().gpus.remove(0).util, Some(90.0));
        s.rests.every = REST;
        for (busy, rests) in [
            (
                (|_| Err(std::io::Error::from_raw_os_error(95))) as fn(&Path) -> _,
                true,
            ),
            (|_| Err(std::io::Error::from_raw_os_error(22)), true),
            (|_| Err(std::io::Error::from_raw_os_error(2)), true),
            (|_| Err(std::io::Error::from_raw_os_error(16)), false),
            (|_| Err(std::io::Error::from_raw_os_error(1)), false),
            (|_| Ok(String::new()), false),
        ] {
            s.rests.last = vec![None];
            s.busy = busy;
            assert_eq!(s.read().gpus[0].util, None);
            assert_eq!(s.rests.at_rest(0).is_some(), rests);
        }
        s.busy = |p| fs::read_to_string(p);
        fs::write(r.join("card0/device/power/control"), "on\n").unwrap();
        s.rests.every = REST;
        fs::write(&busy, "0\n").unwrap();
        s.rests.last = vec![None];
        s.read();
        fs::write(&busy, "70\n").unwrap();
        assert_eq!(s.read().gpus.remove(0).util, Some(70.0));
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_nvidia_smi_is_stopped_and_not_started_again_at_once() {
        let d = tmp("smi-hang");
        let tool = d.join("nvidia-smi");
        let runs = d.join("runs");
        script(
            &tool,
            &format!("#!/bin/sh\necho x >> {}\nexec sleep 60\n", runs.display()),
        );
        let mut s = Smi::new(&[], tool, Duration::from_millis(1500));
        let start = Instant::now();
        for _ in 0..RETRY_TICKS {
            assert_eq!(
                s.read(),
                Reading {
                    failed: true,
                    ..Reading::default()
                }
            );
        }
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_process_list_that_hangs_costs_no_gpu_figures_and_is_not_asked_again_at_once() {
        let d = tmp("smi-procs-hang");
        let tool = d.join("nvidia-smi");
        let runs = d.join("runs");
        script(
            &tool,
            &format!(
                "#!/bin/sh\ncase \"$*\" in *compute*) echo x >> {}; exec sleep 60;; esac\necho '0, GTX, 5, 10, 20'\n",
                runs.display()
            ),
        );
        let mut s = Smi::new(&[], tool, Duration::from_millis(1500));
        for _ in 0..RETRY_TICKS {
            assert_eq!(s.read().gpus.len(), 1);
        }
        assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 1);
    }

    // Written by another process: a child forked meanwhile by another test would hold the file open and fail its start.
    #[cfg(unix)]
    fn script(path: &Path, body: &str) {
        let done = std::process::Command::new("/bin/sh")
            .args(["-c", "printf %s \"$2\" > \"$1\" && chmod 755 \"$1\"", "sh"])
            .arg(path)
            .arg(body)
            .status()
            .unwrap();
        assert!(done.success());
    }

    #[cfg(unix)]
    #[test]
    fn figures_outlive_a_tool_that_stops_answering_for_a_while_only() {
        let d = tmp("smi-kept");
        let tool = d.join("nvidia-smi");
        let broken = d.join("broken");
        script(
            &tool,
            &format!(
                "#!/bin/sh\n[ -e {} ] && exit 1\ncase \"$*\" in *compute*) echo '42, 10';; *) echo '0, GTX, 5, 10, 20';; esac\n",
                broken.display()
            ),
        );
        let mut s = Smi::new(&[], tool, Duration::from_secs(10));
        let good = s.read();
        assert_eq!((good.gpus.len(), good.procs.len()), (1, 1));
        fs::write(&broken, "").unwrap();
        for _ in 0..3 {
            let old = s.read();
            assert_eq!((&old.gpus, &old.procs), (&good.gpus, &good.procs));
            assert!(old.failed && !good.failed);
        }
        s.kept.keep = Duration::ZERO;
        assert_eq!(
            s.read(),
            Reading {
                failed: true,
                ..Reading::default()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn ioreg_figures_outlive_a_failing_ioreg_for_a_while_only() {
        let d = tmp("ioreg-kept");
        let (tool, broken, runs) = (d.join("ioreg"), d.join("broken"), d.join("runs"));
        fs::write(d.join("out"), IOREG).unwrap();
        script(
            &tool,
            &format!(
                "#!/bin/sh\necho \"$*\" >> {}\n[ -e {} ] && exit 1\ncat {}\n",
                runs.display(),
                broken.display(),
                d.join("out").display()
            ),
        );
        let mut m = Ioreg::new(tool, Duration::from_secs(10));
        let good = m.read();
        assert_eq!(good.gpus, parse_ioreg(IOREG));
        assert!(!good.gpus.is_empty());
        fs::write(&broken, "").unwrap();
        for _ in 0..3 {
            let old = m.read();
            assert_eq!(old.gpus, good.gpus);
            assert!(old.failed && !good.failed);
        }
        let asked = fs::read_to_string(&runs).unwrap();
        assert_eq!(asked, "-r -d 1 -w0 -c IOAccelerator\n".repeat(2));
        m.kept.keep = Duration::ZERO;
        assert_eq!(
            m.read(),
            Reading {
                failed: true,
                ..Reading::default()
            }
        );
        m.kept.keep = KEEP;
        m.skip = 0;
        fs::remove_file(&broken).unwrap();
        assert_eq!(m.read(), good);
    }

    struct Steps(std::sync::mpsc::Receiver<f64>);

    impl Backend for Steps {
        fn read(&mut self) -> Reading {
            Reading {
                gpus: vec![Gpu {
                    util: self.0.recv().ok(),
                    ..Gpu::default()
                }],
                procs: vec![],
                failed: false,
            }
        }
    }

    fn util(r: Reading) -> Option<f64> {
        r.gpus.first().and_then(|g| g.util)
    }

    #[test]
    fn a_slow_read_shows_the_last_figures_until_they_are_too_old() {
        let (go, gate) = channel();
        let mut r = Reader::new(move || Gpus::with(vec![Box::new(Steps(gate))]));
        go.send(1.0).unwrap();
        assert_eq!(util(r.read(Duration::from_secs(5))), Some(1.0));
        assert_eq!(util(r.read(Duration::from_millis(1))), Some(1.0));
        assert_eq!(util(r.read(Duration::from_millis(1))), Some(1.0));
        r.kept.keep = Duration::ZERO;
        assert_eq!(util(r.read(Duration::from_millis(1))), None);
        go.send(2.0).unwrap();
        go.send(3.0).unwrap();
        let next = std::iter::repeat_with(|| util(r.read(Duration::from_secs(5))));
        let next = next.inspect(|_| std::thread::sleep(Duration::from_millis(1)));
        assert_eq!(next.take(5000).flatten().next(), Some(3.0));
    }

    #[test]
    fn a_card_with_a_screen_on_is_read_every_time() {
        let d = tmp("rest-screen");
        fs::create_dir_all(d.join("power")).unwrap();
        fs::write(d.join("power/control"), "auto\n").unwrap();
        let port = d.join("drm/card0/card0-DP-1");
        fs::create_dir_all(&port).unwrap();
        fs::write(port.join("enabled"), "disabled\n").unwrap();
        let mut rests = Rests::new(1, REST);
        rests.note(0, &d, &Gpu::default());
        assert!(rests.at_rest(0).is_some());
        fs::write(port.join("enabled"), "enabled\n").unwrap();
        rests.note(0, &d, &Gpu::default());
        assert!(rests.at_rest(0).is_none());
        fs::write(port.join("dpms"), "Off\n").unwrap();
        rests.note(0, &d, &Gpu::default());
        assert!(rests.at_rest(0).is_some());
    }

    #[test]
    fn a_stuck_driver_costs_one_short_wait_and_recovers() {
        struct Stuck(std::sync::mpsc::Receiver<()>);
        impl Backend for Stuck {
            fn read(&mut self) -> Reading {
                let _ = self.0.recv();
                Reading {
                    gpus: vec![Gpu::default()],
                    procs: vec![],
                    failed: false,
                }
            }
        }
        let (go, gate) = channel();
        let mut r = Reader::new(move || Gpus::with(vec![Box::new(Stuck(gate))]));
        let start = Instant::now();
        for _ in 0..50 {
            assert!(r.read(Duration::from_millis(100)).gpus.is_empty());
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(go);
        let mut seen = false;
        for _ in 0..200 {
            seen |= !r.read(Duration::from_millis(50)).gpus.is_empty();
            if seen {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(seen);
    }

    #[test]
    fn a_failed_open_is_retried_later_and_then_works() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::Arc;
        let r = tmp("gate3");
        let a = pci(&r, "0000:01:00.0", "0x10de\n", "0x030200\n", "active\n");
        let opens = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(AtomicUsize::new(0));
        let (o, rd) = (opens.clone(), reads.clone());
        let mut g = Gated::new(
            vec![a],
            Box::new(move |_b: &[String]| {
                if o.fetch_add(1, SeqCst) == 0 {
                    None
                } else {
                    Some(Box::new(Count(rd.clone())) as Box<dyn Backend>)
                }
            }),
        );
        for _ in 0..RETRY_TICKS {
            assert!(g.read().gpus.is_empty());
        }
        assert_eq!(opens.load(SeqCst), 1);
        assert_eq!(g.read().gpus[0].name, "GTX");
        assert_eq!(opens.load(SeqCst), 2);
        g.read();
        assert_eq!(opens.load(SeqCst), 2);
    }

    #[test]
    fn nvidia_cards_on_another_driver_are_not_gated() {
        let r = tmp("pci-nouveau");
        pci_drv(
            &r,
            "0000:01:00.0",
            "0x10de\n",
            "0x030000\n",
            "suspended\n",
            "nouveau",
        );
        assert!(nvidia_pci(&r).is_empty());
    }

    #[test]
    fn intel_mac_accelerator_without_a_model_is_not_amd() {
        let t = r#"+-o IntelAccelerator  <class IntelAccelerator, id 0x1>
    {
      "PerformanceStatistics" = {"Device Utilization %"=3,"In use system memory"=1000}
    }
+-o Mystery  <class Mystery, id 0x2>
    {
      "PerformanceStatistics" = {"Device Utilization %"=4}
    }
"#;
        let g = parse_ioreg(t);
        assert_eq!(g[0].vendor, "intel");
        assert_eq!(g[1].vendor, "unknown");
        assert_eq!(ioreg_vendor("AMDRadeonX6000", ""), "amd");
        assert_eq!(ioreg_vendor("AGXAcceleratorG14G", ""), "apple");
        assert_eq!(ioreg_vendor("X", "Apple M1"), "apple");
    }
}
