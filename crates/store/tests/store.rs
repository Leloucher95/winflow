use chrono::{Duration, Local, TimeZone};
use std::path::{Path, PathBuf};
use winflow_core::engine::{RunReport, RunStatus, StepRecord};
use winflow_core::undo::UndoData;
use winflow_core::{Action, Condition, MatchMode, NodeKind, Rule, RuleV1, Trigger};
use winflow_store::*;

fn rule(name: &str) -> Rule {
    rule_v1(name).into()
}

fn rule_v1(name: &str) -> RuleV1 {
    RuleV1 {
        id: None,
        name: name.into(),
        enabled: true,
        trigger: Trigger::FileAppeared {
            folders: vec![std::env::temp_dir().join("entree")],
            recursive: false,
            changes: false,
            replace: false,
        },
        match_mode: MatchMode::All,
        conditions: vec![Condition::Extension {
            any_of: vec!["pdf".into()],
        }],
        actions: vec![Action::Move {
            destination: std::env::temp_dir().join("classes"),
        }],
    }
}

fn report(rule_id: Option<i64>, minutes: i64, status: RunStatus) -> RunReport {
    let t = Local.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap() + Duration::minutes(minutes);
    RunReport {
        rule_id,
        rule_name: "Factures".into(),
        source: PathBuf::from("a.pdf"),
        final_path: Some(PathBuf::from("b.pdf")),
        status,
        error: None,
        steps: vec![StepRecord {
            action: "move".into(),
            input: "a.pdf".into(),
            output: Some("b.pdf".into()),
            error: None,
            ..Default::default()
        }],
        produced: vec![],
        started_at: t,
        finished_at: t,
        undo: None,
    }
}

#[test]
fn open_file_db_is_wal_and_idempotent() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("w.db");
    drop(Store::open(&path).unwrap());
    drop(Store::open(&path).unwrap());
    let raw = rusqlite::Connection::open(&path).unwrap();
    let mode: String = raw
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    let version: i64 = raw
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    assert_eq!(version, 5);
}

#[test]
fn save_assigns_id_and_roundtrips() {
    let s = Store::open_in_memory().unwrap();
    let saved = s.save_rule(&rule("Factures")).unwrap();
    assert!(saved.id.is_some());
    assert_eq!(s.get_rule(saved.id.unwrap()).unwrap(), Some(saved));
}

#[test]
fn save_updates_existing() {
    let s = Store::open_in_memory().unwrap();
    let mut saved = s.save_rule(&rule("Factures")).unwrap();
    saved.name = "Scans".into();
    s.save_rule(&saved).unwrap();
    let all = s.list_rules().unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].name, "Scans");
}

#[test]
fn save_normalizes_then_validates() {
    let s = Store::open_in_memory().unwrap();
    let r: Rule = RuleV1 {
        conditions: vec![Condition::Extension {
            any_of: vec![".PDF".into()],
        }],
        ..rule_v1("A")
    }
    .into();
    let saved = s.save_rule(&r).unwrap();
    let NodeKind::Branch { cases } = &saved.flow.nodes[0].kind else {
        panic!("the converted conditions come first");
    };
    assert_eq!(
        cases[0].conditions[0].condition,
        Condition::Extension {
            any_of: vec!["pdf".into()]
        }
    );
    assert_eq!(
        s.get_rule(saved.id.unwrap()).unwrap().unwrap().flow,
        saved.flow
    );

    match s.save_rule(&rule("")) {
        Err(StoreError::Invalid(v)) => {
            assert!(v.contains(&"Le nom de la règle est obligatoire.".to_string()))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn list_rules_ordered_by_id() {
    let s = Store::open_in_memory().unwrap();
    for n in ["c", "a", "b"] {
        s.save_rule(&rule(n)).unwrap();
    }
    let names: Vec<_> = s
        .list_rules()
        .unwrap()
        .into_iter()
        .map(|r| r.name)
        .collect();
    assert_eq!(names, ["c", "a", "b"]);
}

#[test]
fn definition_is_versioned() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("w.db");
    let s = Store::open(&path).unwrap();
    let saved = s.save_rule(&rule("Factures")).unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    let def: String = raw
        .query_row("SELECT definition FROM rules", [], |r| r.get(0))
        .unwrap();
    assert!(def.contains("\"schemaVersion\":3"), "{def}");
    assert_eq!(s.get_rule(saved.id.unwrap()).unwrap(), Some(saved));
}

#[test]
fn newer_schema_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("w.db");
    let s = Store::open(&path).unwrap();
    let id = s.save_rule(&rule("Factures")).unwrap().id.unwrap();
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute(
        "UPDATE rules SET definition = json_set(definition, '$.schemaVersion', 99)",
        [],
    )
    .unwrap();
    assert!(matches!(
        s.get_rule(id),
        Err(StoreError::UnsupportedSchema(99))
    ));
}

#[test]
fn set_enabled_unknown_id_is_not_found() {
    let s = Store::open_in_memory().unwrap();
    assert!(matches!(
        s.set_enabled(42, false),
        Err(StoreError::NotFound(42))
    ));
    let id = s.save_rule(&rule("A")).unwrap().id.unwrap();
    s.set_enabled(id, false).unwrap();
    assert!(!s.get_rule(id).unwrap().unwrap().enabled);
}

#[test]
fn delete_forgets_the_schedule_state() {
    let s = Store::open_in_memory().unwrap();
    let id = s.save_rule(&rule("Nuit")).unwrap().id.unwrap();
    let other = s.save_rule(&rule("Matin")).unwrap().id.unwrap();
    s.set_agent_value(&format!("schedule:{id}"), "x").unwrap();
    s.set_agent_value(&format!("schedule:{other}"), "y")
        .unwrap();
    s.delete_rule(id).unwrap();
    assert_eq!(s.agent_value(&format!("schedule:{id}")).unwrap(), None);
    assert_eq!(
        s.agent_value(&format!("schedule:{other}"))
            .unwrap()
            .as_deref(),
        Some("y")
    );
}

#[test]
fn delete_keeps_history() {
    let s = Store::open_in_memory().unwrap();
    let id = s.save_rule(&rule("Factures")).unwrap().id.unwrap();
    s.insert_run(&report(Some(id), 0, RunStatus::Success))
        .unwrap();
    s.delete_rule(id).unwrap();
    assert!(s.get_rule(id).unwrap().is_none());
    let runs = s.list_runs(10).unwrap();
    assert_eq!(runs[0].rule_id, None);
    assert_eq!(runs[0].rule_name, "Factures");
    assert_eq!(runs[0].status, "success");
    assert_eq!(runs[0].steps.len(), 1);
}

#[test]
fn insert_run_rejects_skipped() {
    let s = Store::open_in_memory().unwrap();
    assert!(matches!(
        s.insert_run(&report(None, 0, RunStatus::Skipped)),
        Err(StoreError::SkippedRun)
    ));
}

#[test]
fn runs_newest_first_and_pruned() {
    let s = Store::open_in_memory().unwrap();
    for i in 0..1005 {
        s.insert_run(&report(None, i, RunStatus::Failed)).unwrap();
    }
    let runs = s.list_runs(2000).unwrap();
    assert_eq!(runs.len(), MAX_RUNS as usize);
    let newest = report(None, 1004, RunStatus::Failed).started_at;
    assert_eq!(
        chrono::DateTime::parse_from_rfc3339(&runs[0].started_at).unwrap(),
        newest
    );
}

#[test]
fn data_dir_prefers_env() {
    assert_eq!(data_dir_from(Some("X".into())), PathBuf::from("X"));
    assert!(data_dir_from(None).ends_with("Winflow"));
    assert_eq!(default_db_path().file_name().unwrap(), "winflow.db");
}

fn undo_data() -> UndoData {
    UndoData {
        produced: vec![],
        fingerprints: vec![(PathBuf::from("b.pdf"), "f".into())],
        source: None,
    }
}

#[test]
fn run_undo_round_trip() {
    let s = Store::open_in_memory().unwrap();
    let mut r = report(None, 0, RunStatus::Success);
    r.undo = Some(undo_data());
    let id = s.insert_run(&r).unwrap();
    let (steps, data, undone) = s.run_undo(id).unwrap().unwrap();
    assert_eq!(steps, r.steps);
    assert_eq!(data, undo_data());
    assert_eq!(undone, None);
    let row = &s.list_runs(10).unwrap()[0];
    assert!(row.can_undo);
    assert_eq!(row.undone_at, None);
}

#[test]
fn old_runs_are_not_undoable() {
    let s = Store::open_in_memory().unwrap();
    let id = s.insert_run(&report(None, 0, RunStatus::Success)).unwrap();
    assert!(s.run_undo(id).unwrap().is_none());
    assert!(s.run_undo(id + 99).unwrap().is_none());
    assert!(!s.list_runs(10).unwrap()[0].can_undo);
}

#[test]
fn mark_run_undone_hides_the_button() {
    let s = Store::open_in_memory().unwrap();
    let mut r = report(None, 0, RunStatus::Success);
    r.undo = Some(undo_data());
    let id = s.insert_run(&r).unwrap();
    let now = chrono::Utc.with_ymd_and_hms(2026, 3, 5, 11, 0, 0).unwrap();
    s.mark_run_undone(id, now).unwrap();
    let row = &s.list_runs(10).unwrap()[0];
    assert!(!row.can_undo);
    assert!(row.undone_at.is_some());
    assert!(s.run_undo(id).unwrap().unwrap().2.is_some());
}

#[test]
fn mark_run_undone_keeps_the_first_timestamp() {
    let s = Store::open_in_memory().unwrap();
    let mut r = report(None, 0, RunStatus::Success);
    r.undo = Some(undo_data());
    let id = s.insert_run(&r).unwrap();
    let t1 = chrono::Utc.with_ymd_and_hms(2026, 3, 5, 11, 0, 0).unwrap();
    s.mark_run_undone(id, t1).unwrap();
    let first = s.run_undo(id).unwrap().unwrap().2;
    s.mark_run_undone(id, t1 + chrono::Duration::hours(1))
        .unwrap();
    assert_eq!(s.run_undo(id).unwrap().unwrap().2, first);
}

#[test]
fn malformed_undo_json_only_disables_its_row() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("w.db");
    let s = Store::open(&path).unwrap();
    let mut r = report(None, 0, RunStatus::Success);
    r.undo = Some(undo_data());
    let good = s.insert_run(&r).unwrap();
    let bad = s.insert_run(&r).unwrap();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute("UPDATE runs SET undo = '{oops' WHERE id = ?1", [bad])
        .unwrap();
    let rows = s.list_runs(10).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().find(|r| r.id == good).unwrap().can_undo);
    assert!(!rows.iter().find(|r| r.id == bad).unwrap().can_undo);
}

#[test]
fn active_job_detected() {
    let s = Store::open_in_memory().unwrap();
    let t = chrono::Utc.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap();
    assert!(!s.has_active_job_on(&[PathBuf::from("a.pdf")]).unwrap());
    s.enqueue_job(std::path::Path::new("a.pdf"), "f", t)
        .unwrap();
    assert!(s
        .has_active_job_on(&[PathBuf::from("x.pdf"), PathBuf::from("a.pdf")])
        .unwrap());
    assert!(!s.has_active_job_on(&[PathBuf::from("x.pdf")]).unwrap());
    assert!(!s.has_active_job_on(&[]).unwrap());
}

/// A database holding `names` as v0.3 wrote them.
fn v03_database(dir: &Path, names: &[&str]) -> PathBuf {
    let db = dir.join("winflow.db");
    Store::open(&db).unwrap();
    let raw = rusqlite::Connection::open(&db).unwrap();
    for name in names {
        raw.execute(
            "INSERT INTO rules (name, enabled, definition, created_at, updated_at) VALUES (?1, 1, ?2, 't', 't')",
            [
                name,
                r#"{"schemaVersion":1,"trigger":{"type":"fileAppeared","folder":"C:\\in","recursive":false},
                "matchMode":"any","conditions":[{"type":"extension","anyOf":["pdf"]}],
                "actions":[{"type":"notify","title":"t","body":"b"}]}"#,
            ],
        )
        .unwrap();
    }
    db
}

fn definitions(db: &Path) -> Vec<String> {
    let raw = rusqlite::Connection::open(db).unwrap();
    let mut stmt = raw
        .prepare("SELECT definition FROM rules ORDER BY id")
        .unwrap();
    let all = stmt.query_map([], |r| r.get(0)).unwrap();
    all.map(|d| d.unwrap()).collect()
}

/// A rule of [`v03_database`], valid on the test machine whatever its system.
fn editable(s: &Store) -> Rule {
    Rule {
        trigger: rule("x").trigger,
        ..s.list_rules().unwrap().remove(0)
    }
}

const COPY: &str = "winflow-avant-0.4.db";

#[test]
fn v1_definition_reads_as_a_flow_and_is_not_rewritten() {
    let d = tempfile::tempdir().unwrap();
    let db = v03_database(d.path(), &["A"]);
    let before = definitions(&db);
    let s = Store::open(&db).unwrap();
    let r = s.list_rules().unwrap().remove(0);
    assert_eq!(r.flow.nodes.len(), 2);
    assert!(matches!(&r.flow.nodes[0].kind, NodeKind::Branch { cases }
        if cases[0].match_mode == MatchMode::Any && cases[0].label == "Correspond"));
    s.set_enabled(r.id.unwrap(), false).unwrap();
    assert_eq!(definitions(&db), before);
    assert!(!d.path().join(COPY).exists());
}

#[test]
fn first_save_over_v1_rules_copies_the_database_once() {
    let d = tempfile::tempdir().unwrap();
    let db = v03_database(d.path(), &["A", "B"]);
    let before = definitions(&db);
    let s = Store::open(&db).unwrap();
    let mut r = editable(&s);
    r.name = "A2".into();
    s.save_rule(&r).unwrap();
    assert!(definitions(&db)[0].contains("\"schemaVersion\":3"));
    let copy = d.path().join(COPY);
    assert_eq!(definitions(&copy), before);

    // « B » is still a v0.3 rule: the copy must not be made again over the first one.
    let bytes = std::fs::read(&copy).unwrap();
    r.name = "A3".into();
    s.save_rule(&r).unwrap();
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
}

#[test]
fn no_copy_without_v1_rules() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(&d.path().join("winflow.db")).unwrap();
    s.save_rule(&rule("A")).unwrap();
    s.save_rule(&rule("B")).unwrap();
    assert!(!d.path().join(COPY).exists());
}

#[test]
fn a_v2_rule_is_read_and_copied_before_the_first_save_in_format_3() {
    let d = tempfile::tempdir().unwrap();
    let db = d.path().join("winflow.db");
    let s = Store::open(&db).unwrap();
    // As 0.4 wrote it: a single folder.
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO rules (name, enabled, definition, created_at, updated_at) VALUES ('A', 1, ?1, 't', 't')",
            [r#"{"schemaVersion":2,"trigger":{"type":"fileAppeared","folder":"C:\\in","recursive":true},
                "flow":{"triggerPosition":null,"nodes":[],"edges":[]}}"#],
        )
        .unwrap();
    let old = s.list_rules().unwrap().remove(0);
    assert_eq!(
        old.trigger,
        Trigger::FileAppeared {
            folders: vec!["C:\\in".into()],
            recursive: true,
            changes: false,
            replace: false
        }
    );
    s.save_rule(&rule("B")).unwrap();
    assert!(!d.path().join(COPY).exists());
    assert_eq!(definitions(&d.path().join("winflow-avant-0.5.db")).len(), 1);
}

#[test]
fn failed_backup_refuses_the_save() {
    let d = tempfile::tempdir().unwrap();
    let db = v03_database(d.path(), &["A"]);
    let before = definitions(&db);
    std::fs::create_dir(d.path().join(format!("{COPY}.tmp"))).unwrap();
    let s = Store::open(&db).unwrap();
    let e = s.save_rule(&editable(&s)).unwrap_err();
    assert!(matches!(e, StoreError::Backup(_)));
    assert!(e
        .to_string()
        .starts_with("Copie de sauvegarde impossible : "));
    assert_eq!(definitions(&db), before);
}

#[test]
fn leftover_of_an_interrupted_copy_is_replaced() {
    let d = tempfile::tempdir().unwrap();
    let db = v03_database(d.path(), &["A"]);
    std::fs::write(d.path().join(format!("{COPY}.tmp")), "moitié").unwrap();
    let s = Store::open(&db).unwrap();
    s.save_rule(&editable(&s)).unwrap();
    assert_eq!(definitions(&d.path().join(COPY)).len(), 1);
}

#[test]
fn last_runs_gives_one_row_per_rule() {
    let s = Store::open_in_memory().unwrap();
    let a = s.save_rule(&rule("A")).unwrap().id;
    let b = s.save_rule(&rule("B")).unwrap().id;
    s.save_rule(&rule("jamais")).unwrap();
    s.insert_run(&report(a, 1, RunStatus::Success)).unwrap();
    s.insert_run(&report(b, 2, RunStatus::Success)).unwrap();
    s.insert_run(&report(a, 3, RunStatus::Failed)).unwrap();
    s.insert_run(&report(None, 4, RunStatus::Success)).unwrap();
    let mut last: Vec<_> = s
        .last_runs()
        .unwrap()
        .into_iter()
        .map(|r| (Some(r.rule_id), r.status))
        .collect();
    last.sort();
    assert_eq!(last, [(a, "failed".into()), (b, "success".into())]);
}
