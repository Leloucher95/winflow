#![cfg(windows)]

use std::process::{Child, Command, Stdio};
use std::time::Duration;
use winflow_platform::stop_process;

/// A harmless program that lasts about 30 s.
fn sleeper() -> Child {
    Command::new("ping")
        .args(["-n", "30", "127.0.0.1"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn stop_process_ends_the_named_process() {
    let mut child = sleeper();
    stop_process(child.id(), "Ping.exe").unwrap();
    // Already over when the call returns: a new agent must find the socket free.
    assert!(child.try_wait().unwrap().is_some());
}

#[test]
fn stop_process_refuses_another_program() {
    let mut child = sleeper();
    let e = stop_process(child.id(), "winflow-agent.exe").unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::PermissionDenied);
    std::thread::sleep(Duration::from_millis(100));
    assert!(child.try_wait().unwrap().is_none(), "it must still run");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn stopping_a_process_already_gone_is_fine() {
    let mut child = sleeper();
    let pid = child.id();
    child.kill().unwrap();
    child.wait().unwrap();
    drop(child);
    stop_process(pid, "ping.exe").unwrap();
}
