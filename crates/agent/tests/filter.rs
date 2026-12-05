use std::time::{Duration, Instant, SystemTime};
use winflow_agent::filter::*;

#[test]
fn ignores_office_and_download_temp_files() {
    for n in [
        "~$rapport.docx",
        ".~lock.rapport.odt#",
        "a.tmp",
        "film.crdownload",
        "x.part",
        "x.partial",
        "desktop.ini",
        "Thumbs.db",
        "THUMBS.DB",
    ] {
        assert!(is_ignored(&std::env::temp_dir().join(n)), "{n}");
    }
    for n in ["rapport.docx", "partition.pdf", "temp.txt"] {
        assert!(!is_ignored(&std::env::temp_dir().join(n)), "{n}");
    }
}

#[test]
fn recent_writes_expire_after_ttl() {
    let p = std::env::temp_dir().join("a.txt");
    let t0 = Instant::now();
    let mut rw = RecentWrites::new(RECENT_WRITES_TTL);
    rw.record_at(&p, t0);
    assert!(rw.contains_at(&p, t0 + Duration::from_secs(9)));
    assert!(!rw.contains_at(&p, t0 + Duration::from_secs(11)));
}

#[cfg(windows)]
#[test]
fn recent_writes_are_case_insensitive_on_windows() {
    let mut rw = RecentWrites::new(RECENT_WRITES_TTL);
    rw.record(std::path::Path::new(r"C:\Entree\Scan.PDF"));
    assert!(rw.contains(std::path::Path::new(r"c:\entree\scan.pdf")));
}

#[test]
fn script_windows_cover_only_files_written_in_its_folder_during_the_run() {
    let mut w = ScriptWindows::default();
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
    let secs = |s: u64| t0 + Duration::from_secs(s);
    let dir = std::path::Path::new(r"C:\In");
    let id = w.begin(dir, t0);
    // Still running: anything written there since the start is the script's.
    assert!(w.covers(&dir.join("a.log"), secs(5), secs(6)));
    w.end(id, secs(10));
    assert!(w.covers(&dir.join("A.LOG"), secs(9), secs(11)));
    // Copied or moved in: an older modification time, still processed.
    assert!(!w.covers(
        &dir.join("old.pdf"),
        secs(0) - Duration::from_secs(3600),
        secs(11)
    ));
    // Written after the run, or in another folder.
    assert!(!w.covers(&dir.join("later.txt"), secs(30), secs(31)));
    assert!(!w.covers(std::path::Path::new(r"C:\Other\a.log"), secs(5), secs(11)));
    // The guard lapses once the grace period is over.
    assert!(!w.covers(
        &dir.join("a.log"),
        secs(5),
        secs(10) + SCRIPT_WINDOW_GRACE + Duration::from_secs(1)
    ));
}
