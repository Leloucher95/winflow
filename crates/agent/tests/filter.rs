use std::time::{Duration, Instant};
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
