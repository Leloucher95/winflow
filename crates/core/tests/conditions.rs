mod common;

use winflow_core::{
    conditions::{self, *},
    Check, Condition as C, MatchMode, Rule, RuleV1,
};

fn matches(mode: MatchMode, conditions: &[C], facts: &FileFacts) -> bool {
    let checks: Vec<Check> = conditions.iter().cloned().map(Check::from).collect();
    conditions::matches(mode, &checks, facts)
}

fn f(name: &str, size: u64) -> FileFacts {
    FileFacts::new(std::env::temp_dir().join(name), size)
}

#[test]
fn facts_split_name() {
    let x = f("Rapport.Final.DOCX", 1);
    assert_eq!(
        (x.stem.as_str(), x.extension.as_deref()),
        ("Rapport.Final", Some("docx"))
    );
    assert_eq!(f("Makefile", 1).extension, None);
}

#[test]
fn extension_is_case_insensitive() {
    let docx = [C::Extension {
        any_of: vec!["docx".into()],
    }];
    assert!(matches(MatchMode::All, &docx, &f("A.DOCX", 1)));
    assert!(!matches(MatchMode::All, &docx, &f("Makefile", 1)));
}

#[test]
fn name_contains_respects_case_flag() {
    let cs = C::NameContains {
        text: "Facture".into(),
        case_sensitive: true,
    };
    let ci = C::NameContains {
        text: "Facture".into(),
        case_sensitive: false,
    };
    assert!(!matches(MatchMode::All, &[cs], &f("facture-12.pdf", 1)));
    assert!(matches(MatchMode::All, &[ci], &f("facture-12.pdf", 1)));
}

#[test]
fn glob_matches_whole_file_name_case_insensitively() {
    assert!(matches(
        MatchMode::All,
        &[C::NameGlob {
            pattern: "scan_*.Pdf".into()
        }],
        &f("SCAN_001.pdf", 1)
    ));
    assert!(!matches(
        MatchMode::All,
        &[C::NameGlob {
            pattern: "scan_*".into()
        }],
        &f("facture.pdf", 1)
    ));
}

#[test]
fn invalid_glob_never_matches() {
    assert!(!matches(
        MatchMode::All,
        &[C::NameGlob {
            pattern: "[".into()
        }],
        &f("a", 1)
    ));
}

#[test]
fn size_bounds_are_inclusive() {
    assert!(matches(
        MatchMode::All,
        &[C::SizeAtLeast { bytes: 1024 }],
        &f("a", 1024)
    ));
    assert!(!matches(
        MatchMode::All,
        &[C::SizeAtMost { bytes: 1024 }],
        &f("a", 1025)
    ));
}

#[test]
fn empty_conditions_match_in_both_modes() {
    assert!(matches(MatchMode::All, &[], &f("a", 0)));
    assert!(matches(MatchMode::Any, &[], &f("a", 0)));
}

#[test]
fn any_vs_all() {
    let cs = [
        C::Extension {
            any_of: vec!["pdf".into()],
        },
        C::SizeAtLeast { bytes: 10 },
    ];
    assert!(!matches(MatchMode::All, &cs, &f("a.pdf", 1)));
    assert!(matches(MatchMode::Any, &cs, &f("a.pdf", 1)));
}

#[test]
fn evaluate_checks_one_condition() {
    assert!(evaluate(&C::SizeAtLeast { bytes: 10 }, &f("a", 10)));
    assert!(!evaluate(&C::SizeAtLeast { bytes: 10 }, &f("a", 9)));
    assert!(evaluate(
        &C::NameContains {
            text: "FAC".into(),
            case_sensitive: false
        },
        &f("facture.pdf", 1)
    ));
}

#[test]
fn system_rule_ignores_its_hidden_conditions() {
    let r: Rule = RuleV1 {
        trigger: winflow_core::Trigger::Idle {
            minutes: 5,
            max_network_kib_per_s: None,
            max_cpu_percent: None,
        },
        conditions: vec![C::NameGlob {
            pattern: "[".into(),
        }],
        actions: vec![winflow_core::Action::Power {
            mode: winflow_core::PowerMode::Shutdown,
            countdown_secs: 60,
        }],
        ..common::sample_v1()
    }
    .into();
    assert_eq!(r.validate(), Ok(()));
}

#[test]
fn validate_rejects_invalid_glob() {
    let r: Rule = RuleV1 {
        conditions: vec![C::NameGlob {
            pattern: "[".into(),
        }],
        ..common::sample_v1()
    }
    .into();
    let errors = r.validate().unwrap_err();
    assert!(
        errors.contains(&"Motif invalide : [".to_string()),
        "{errors:?}"
    );
}
