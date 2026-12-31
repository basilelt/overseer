use overseer::procs::{identity, System};
use std::process::{Command, Stdio};

fn child() -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_overseer"))
        .args(["enroll", "--api", "http://127.0.0.1:1"])
        .env("OVERSEER_STATE_DIR", env!("CARGO_TARGET_TMPDIR"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn a_process_has_an_identity_of_its_own_until_it_ends() {
    let me = identity(&System, std::process::id()).unwrap();
    assert_ne!(me, 0);
    assert_eq!(identity(&System, std::process::id()), Some(me));
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut c = child();
    let its = identity(&System, c.id()).unwrap();
    assert!(its != 0 && its != me);
    c.kill().unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    // Not waited for yet: on Unix it is a zombie.
    while identity(&System, c.id()).is_some() {
        assert!(std::time::Instant::now() < end, "still seen as running");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    c.wait().unwrap();
}
