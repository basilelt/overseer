use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gpu {
    pub id: String,
    pub vendor: &'static str,
    pub name: String,
    pub util: Option<f64>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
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
}

impl Gpu {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "vendor": self.vendor, "name": self.name,
               "util": self.util.map(|u| (u * 10.0).round() / 10.0),
               "vramUsed": self.vram_used, "vramTotal": self.vram_total})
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
        #[cfg(unix)]
        let native = nvml::Nvml::open().map(|n| Box::new(n) as Box<dyn Backend>);
        #[cfg(not(unix))]
        let native: Option<Box<dyn Backend>> = None;
        match native {
            Some(n) => backends.push(n),
            None => backends.extend(Smi::detect().map(|s| Box::new(s) as Box<dyn Backend>)),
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

    pub fn shared() -> &'static Mutex<Gpus> {
        static SHARED: OnceLock<Mutex<Gpus>> = OnceLock::new();
        SHARED.get_or_init(|| Mutex::new(Gpus::probe()))
    }

    pub fn read_shared() -> Reading {
        Self::shared()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .read()
    }

    pub fn is_empty(&self) -> bool {
        self.backends.is_empty()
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

fn num(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn text(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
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
}

impl Sysfs {
    pub fn detect(root: &Path) -> Self {
        let mut cards = vec![];
        let Ok(rd) = std::fs::read_dir(root) else {
            return Sysfs { cards };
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
        Sysfs { cards }
    }
}

impl Backend for Sysfs {
    fn read(&mut self) -> Reading {
        let gpus = self
            .cards
            .iter()
            .map(|c| {
                let dev = c.dir.join("device");
                let (util, used, total) = if c.vendor == "amd" {
                    (
                        num(&dev.join("gpu_busy_percent")).map(|v| v.min(100) as f64),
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
                Gpu {
                    id: c.id.clone(),
                    vendor: c.vendor,
                    name: c.name.clone(),
                    util,
                    vram_used: used,
                    vram_total: total,
                }
            })
            .collect();
        Reading {
            gpus,
            procs: vec![],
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

pub struct Smi;

impl Smi {
    fn run(args: &[&str]) -> Option<String> {
        let o = std::process::Command::new("nvidia-smi")
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn gpus() -> Vec<Gpu> {
        Self::run(&[
            "--query-gpu=index,name,utilization.gpu,memory.used,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .map(|t| parse_smi_gpus(&t))
        .unwrap_or_default()
    }

    pub fn detect() -> Option<Self> {
        (!Self::gpus().is_empty()).then_some(Smi)
    }
}

impl Backend for Smi {
    fn read(&mut self) -> Reading {
        let procs = Self::run(&[
            "--query-compute-apps=pid,used_memory",
            "--format=csv,noheader,nounits",
        ])
        .map(|t| parse_smi_procs(&t))
        .unwrap_or_default();
        Reading {
            gpus: Self::gpus(),
            procs,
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
        let vendor = if name.starts_with("Apple") {
            "apple"
        } else if name.contains("Intel") {
            "intel"
        } else {
            "amd"
        };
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
        });
    }
    out
}

#[cfg(target_os = "macos")]
pub struct Ioreg;

#[cfg(target_os = "macos")]
impl Ioreg {
    fn run() -> String {
        std::process::Command::new("ioreg")
            .args(["-r", "-d", "1", "-w0", "-c", "IOAccelerator"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }

    pub fn detect() -> Option<Self> {
        (!parse_ioreg(&Self::run()).is_empty()).then_some(Ioreg)
    }
}

#[cfg(target_os = "macos")]
impl Backend for Ioreg {
    fn read(&mut self) -> Reading {
        Reading {
            gpus: parse_ioreg(&Self::run()),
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
    type Procs = unsafe extern "C" fn(*mut c_void, *mut c_uint, *mut ProcInfo) -> c_int;
    type Shutdown = unsafe extern "C" fn() -> c_int;

    struct Dev {
        h: *mut c_void,
        id: String,
        name: String,
    }

    pub struct Nvml {
        lib: *mut c_void,
        devs: Vec<Dev>,
        rates: Rates,
        mem: MemInfo,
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
        pub fn open() -> Option<Self> {
            for name in ["libnvidia-ml.so.1", "libnvidia-ml.so", "libnvidia-ml.dylib"] {
                let c = CString::new(name).ok()?;
                let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                if lib.is_null() {
                    continue;
                }
                if let Some(n) = unsafe { Self::init(lib) } {
                    return Some(n);
                }
                unsafe { libc::dlclose(lib) };
            }
            None
        }

        unsafe fn init(lib: *mut c_void) -> Option<Self> {
            let init: Init = sym(lib, "nvmlInit_v2").or_else(|| sym(lib, "nvmlInit"))?;
            let count: Count = sym(lib, "nvmlDeviceGetCount_v2")?;
            let handle: Handle = sym(lib, "nvmlDeviceGetHandleByIndex_v2")?;
            let name: Name = sym(lib, "nvmlDeviceGetName")?;
            let rates: Rates = sym(lib, "nvmlDeviceGetUtilizationRates")?;
            let mem: MemInfo = sym(lib, "nvmlDeviceGetMemoryInfo")?;
            let shutdown: Option<Shutdown> = sym(lib, "nvmlShutdown");
            if init() != 0 {
                return None;
            }
            let mut n: c_uint = 0;
            let mut devs = vec![];
            if count(&mut n) == 0 {
                for i in 0..n.min(16) {
                    let mut h: *mut c_void = std::ptr::null_mut();
                    if handle(i, &mut h) != 0 || h.is_null() {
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
                compute: sym(lib, "nvmlDeviceGetComputeRunningProcesses_v3"),
                graphics: sym(lib, "nvmlDeviceGetGraphicsRunningProcesses_v3"),
                shutdown,
            })
        }

        fn procs(f: Option<Procs>, h: *mut c_void, out: &mut Vec<GpuProc>) {
            let Some(f) = f else { return };
            let mut buf = [ProcInfo::default(); 64];
            let mut n: c_uint = buf.len() as c_uint;
            if unsafe { f(h, &mut n, buf.as_mut_ptr()) } != 0 {
                return;
            }
            for p in buf[..(n as usize).min(buf.len())]
                .iter()
                .filter(|p| p.used != u64::MAX)
            {
                if let Some(o) = out.iter_mut().find(|o| o.pid == p.pid) {
                    o.vram = o.vram.max(p.used);
                } else {
                    out.push(GpuProc {
                        pid: p.pid,
                        vram: p.used,
                    });
                }
            }
        }
    }

    impl Backend for Nvml {
        fn read(&mut self) -> Reading {
            let mut r = Reading::default();
            for d in &self.devs {
                let mut u = Util::default();
                let mut m = Mem::default();
                let util = (unsafe { (self.rates)(d.h, &mut u) } == 0).then_some(u.gpu as f64);
                let mem = unsafe { (self.mem)(d.h, &mut m) } == 0;
                r.gpus.push(Gpu {
                    id: d.id.clone(),
                    vendor: "nvidia",
                    name: d.name.clone(),
                    util,
                    vram_used: mem.then_some(m.used),
                    vram_total: mem.then_some(m.total),
                });
                Self::procs(self.compute, d.h, &mut r.procs);
                Self::procs(self.graphics, d.h, &mut r.procs);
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
        }
        .to_json();
        assert_eq!(j["util"], 12.3);
        assert!(j["vramUsed"].is_null());
    }
}
