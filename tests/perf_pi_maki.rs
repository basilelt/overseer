use overseer::follow::{Digest, Follow};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

static LINES: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Default)]
struct Count;

impl Digest for Count {
    fn begun(&self) -> bool {
        true
    }

    fn line(&mut self, _: &[u8]) {
        LINES.fetch_add(1, Ordering::SeqCst);
    }
}

fn work(n: usize) -> (usize, usize, usize) {
    static SEEN: Follow<Count> = Follow::new();
    let p = std::env::temp_dir().join(format!("ov-perf-follow-{}-{n}", std::process::id()));
    std::fs::write(&p, "{\"t\":\"msg\"}\n".repeat(n)).unwrap();
    let scan = || {
        LINES.store(0, Ordering::SeqCst);
        let m = std::fs::metadata(&p).unwrap();
        SEEN.read(&p, &m, overseer::follow::millis(&m)).unwrap();
        LINES.load(Ordering::SeqCst)
    };
    let (cold, idle) = (scan(), scan());
    let mut f = std::fs::File::options().append(true).open(&p).unwrap();
    f.write_all(b"{\"t\":\"msg\"}\n").unwrap();
    let one = scan();
    std::fs::remove_file(&p).unwrap();
    (cold, idle, one)
}

#[test]
fn a_scan_reads_only_what_a_session_file_gained() {
    assert_eq!(work(100), (100, 0, 1));
    assert_eq!(work(1000), (1000, 0, 1));
}
