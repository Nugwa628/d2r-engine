//! A serve worker never outlives the client that started it, however the client ends.
#![cfg(target_os = "linux")]

use d2r_shader_client::rpc::{SERVE_ARG, SERVE_PARENT_ENV};
use std::os::unix::process::parent_id;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const HELPER_DIR: &str = "D2R_SERVE_PARENT_TEST_DIR";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("serve-parent-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn worker(root: &Path, parent: u32, stdin: Stdio) -> Child {
    Command::new(env!("CARGO_BIN_EXE_dxbc-shader-translator"))
        .args([SERVE_ARG.as_ref(), root.as_os_str()])
        .env(SERVE_PARENT_ENV, parent.to_string())
        .stdin(stdin)
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

/// Whether `pid` exists and is no zombie.
fn running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit_once(") ").is_some_and(|(_, r)| !r.starts_with(['Z', 'X'])))
}

fn ends(pid: u32) -> bool {
    let end = Instant::now() + Duration::from_secs(5);
    while running(pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    !running(pid)
}

/// The client of [`a_killed_client_takes_its_worker_along`]: starts a worker on the fifo and waits to be killed.
#[test]
fn helper_client() {
    let Some(dir) = std::env::var_os(HELPER_DIR).map(PathBuf::from) else { return };
    let fifo = std::fs::File::open(dir.join("in")).unwrap();
    let child = worker(&dir, std::process::id(), fifo.into());
    std::fs::write(dir.join("pid.tmp"), child.id().to_string()).unwrap();
    std::fs::rename(dir.join("pid.tmp"), dir.join("pid")).unwrap();
    std::thread::sleep(Duration::from_secs(60));
}

#[test]
fn a_killed_client_takes_its_worker_along() {
    let dir = scratch("kill");
    assert!(Command::new("mkfifo").arg(dir.join("in")).status().unwrap().success());
    let mut client = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "helper_client", "--test-threads=1"])
        .env(HELPER_DIR, &dir)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // This end stays open, so the worker never sees its input close: only the signal can end it.
    let input = std::fs::OpenOptions::new().write(true).open(dir.join("in")).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !dir.join("pid").is_file() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    let pid: u32 = std::fs::read_to_string(dir.join("pid")).unwrap().parse().unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(running(pid), "the worker waits for requests");
    client.kill().unwrap();
    client.wait().unwrap();
    assert!(ends(pid), "worker {pid} outlived its killed client");
    drop(input);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_worker_started_too_late_ends_at_once() {
    let dir = scratch("late");
    // Its real parent is this process, so the named one counts as gone; the input stays open.
    let mut child = worker(&dir, parent_id(), Stdio::piped());
    let end = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match child.try_wait().unwrap() {
            Some(s) => break Some(s),
            None if Instant::now() > end => break None,
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    };
    let _ = child.kill();
    assert_eq!(status.and_then(|s| s.code()), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}
