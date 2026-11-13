use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use winflow_agent::stability::*;

fn opts(timeout_ms: u64) -> StabilityOpts {
    StabilityOpts {
        poll: Duration::from_millis(50),
        stable_polls: 2,
        timeout: Duration::from_millis(timeout_ms),
        max_wait: Duration::from_secs(5),
    }
}

/// Appends 1 KB every 30 ms for `duration`, reopening the file each time, then optionally deletes it.
fn spawn_writer(
    path: PathBuf,
    duration: Duration,
    delete_after: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < duration {
            let mut f = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            f.write_all(&[b'x'; 1024]).unwrap();
            drop(f);
            std::thread::sleep(Duration::from_millis(30));
        }
        if delete_after {
            std::fs::remove_file(&path).unwrap();
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn stable_file_returns_quickly() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.txt");
    std::fs::write(&p, "x").unwrap();
    let start = Instant::now();
    assert_eq!(wait_until_stable(&p, &opts(2000)).await, Ok(()));
    assert!(
        start.elapsed() < Duration::from_millis(300),
        "{:?}",
        start.elapsed()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn growing_file_waits_until_writer_stops() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("big.bin");
    std::fs::write(&p, "").unwrap();
    let start = Instant::now();
    let writer = spawn_writer(p.clone(), Duration::from_millis(400), false);
    assert_eq!(wait_until_stable(&p, &opts(2000)).await, Ok(()));
    assert!(
        start.elapsed() >= Duration::from_millis(400),
        "{:?}",
        start.elapsed()
    );
    writer.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn vanished_file_is_gone() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("gone.bin");
    std::fs::write(&p, "").unwrap();
    let writer = spawn_writer(p.clone(), Duration::from_millis(150), true);
    assert_eq!(
        wait_until_stable(&p, &opts(2000)).await,
        Err(StabilityError::Gone)
    );
    writer.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn never_stable_hits_the_hard_cap() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("endless.bin");
    std::fs::write(&p, "").unwrap();
    let writer = spawn_writer(p.clone(), Duration::from_millis(700), false);
    let capped = StabilityOpts {
        max_wait: Duration::from_millis(300),
        ..opts(2000)
    };
    assert_eq!(
        wait_until_stable(&p, &capped).await,
        Err(StabilityError::Timeout)
    );
    writer.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn slow_copy_longer_than_the_timeout_is_still_processed() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("usb.bin");
    std::fs::write(&p, "").unwrap();
    let start = Instant::now();
    let writer = spawn_writer(p.clone(), Duration::from_millis(600), false);
    // No progress for 300 ms would time out, but the file keeps growing for 600 ms.
    assert_eq!(wait_until_stable(&p, &opts(300)).await, Ok(()));
    assert!(start.elapsed() >= Duration::from_millis(600));
    writer.join().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn firefox_placeholder_waits_for_the_part_file() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("doc.pdf");
    let part = d.path().join("doc.pdf.part");
    std::fs::write(&p, "").unwrap();
    std::fs::write(&part, "x").unwrap();
    let start = Instant::now();
    let remover = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        std::fs::remove_file(part).unwrap();
    });
    assert_eq!(wait_until_stable(&p, &opts(2000)).await, Ok(()));
    assert!(start.elapsed() >= Duration::from_millis(300));
    remover.join().unwrap();
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn an_open_reader_does_not_block() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("viewed.pdf");
    std::fs::write(&p, "x").unwrap();
    let _reader = std::fs::File::open(&p).unwrap();
    assert_eq!(wait_until_stable(&p, &opts(300)).await, Ok(()));
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_writer_holding_the_file_times_out() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("held.bin");
    std::fs::write(&p, "x").unwrap();
    let _writer = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
    assert_eq!(
        wait_until_stable(&p, &opts(300)).await,
        Err(StabilityError::Timeout)
    );
}
