mod common;

use common::*;
use winflow_core::*;

#[test]
fn rule_json_roundtrip_uses_camel_case_tags() {
    let json = serde_json::to_string(&sample_rule()).unwrap();
    assert!(json.contains(r#""type":"fileAppeared""#));
    assert!(json.contains(r#""matchMode":"all""#));
    assert!(json.contains(r#""anyOf":["pdf"]"#));
    assert_eq!(serde_json::from_str::<Rule>(&json).unwrap(), sample_rule());
}

#[test]
fn validate_accepts_sample() {
    assert_eq!(sample_rule().validate(), Ok(()));
}

#[test]
fn validate_rejects_blank_name() {
    let r = Rule {
        name: "   ".into(),
        ..sample_rule()
    };
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Le nom de la règle est obligatoire.".to_string()));
}

#[test]
fn validate_rejects_relative_folder() {
    let r = Rule {
        trigger: Trigger::FileAppeared {
            folder: "relatif".into(),
            recursive: false,
        },
        ..sample_rule()
    };
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Le dossier surveillé doit être un chemin absolu.".to_string()));
}

#[test]
fn validate_requires_an_action() {
    let r = Rule {
        actions: vec![],
        ..sample_rule()
    };
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Ajoutez au moins une action.".to_string()));
}

#[test]
fn validate_rejects_relative_destination() {
    let r = Rule {
        actions: vec![Action::Copy {
            destination: "drive".into(),
        }],
        ..sample_rule()
    };
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"La destination doit être un chemin absolu.".to_string()));
}

#[test]
fn validate_rejects_two_pdf_conversions() {
    let c = Action::ConvertToPdf { keep_source: true };
    let r = Rule {
        actions: vec![c.clone(), c],
        ..sample_rule()
    };
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Une seule conversion PDF par règle.".to_string()));
}

#[test]
fn validate_collects_all_errors() {
    let r = Rule {
        name: "".into(),
        actions: vec![],
        ..sample_rule()
    };
    assert_eq!(r.validate().unwrap_err().len(), 2);
}

#[test]
fn normalized_strips_dots_and_lowercases_extensions() {
    let r = Rule {
        conditions: vec![Condition::Extension {
            any_of: vec![".DOCX".into(), " Pdf ".into()],
        }],
        ..sample_rule()
    };
    assert_eq!(
        r.normalized().conditions,
        vec![Condition::Extension {
            any_of: vec!["docx".into(), "pdf".into()]
        }]
    );
}

#[test]
fn action_kinds_are_stable() {
    assert_eq!(
        Action::ConvertToPdf { keep_source: true }.kind(),
        "convertToPdf"
    );
    assert_eq!(
        Action::Notify {
            title: "".into(),
            body: "".into()
        }
        .kind(),
        "notify"
    );
}

#[test]
fn validate_rejects_bad_template() {
    let r = Rule {
        actions: vec![Action::Rename {
            template: "{oops}".into(),
        }],
        ..sample_rule()
    };
    let errors = r.validate().unwrap_err();
    assert!(
        errors.iter().any(|e| e.starts_with("Gabarit invalide : ")),
        "{errors:?}"
    );
}

fn with_ext(e: &str) -> Rule {
    Rule {
        actions: vec![Action::ChangeExtension {
            extension: e.into(),
        }],
        ..sample_rule()
    }
}

#[test]
fn normalized_cleans_target_extension() {
    assert_eq!(
        with_ext(" .CBZ ").normalized().actions,
        vec![Action::ChangeExtension {
            extension: "cbz".into()
        }]
    );
}

#[test]
fn validate_rejects_empty_extension() {
    let errors = with_ext(" . ").normalized().validate().unwrap_err();
    assert!(
        errors.contains(&"Indiquez la nouvelle extension.".to_string()),
        "{errors:?}"
    );
}

#[test]
fn validate_rejects_bad_extension() {
    let errors = with_ext("c/z").validate().unwrap_err();
    assert!(
        errors.contains(&"Extension invalide : c/z".to_string()),
        "{errors:?}"
    );
}

#[test]
fn change_extension_kind_and_json() {
    let a = Action::ChangeExtension {
        extension: "cbz".into(),
    };
    assert_eq!(a.kind(), "changeExtension");
    assert_eq!(
        serde_json::to_string(&a).unwrap(),
        r#"{"type":"changeExtension","extension":"cbz"}"#
    );
}

#[test]
fn normalized_strips_space_after_leading_dot() {
    assert_eq!(
        with_ext(". cbz").normalized().actions,
        vec![Action::ChangeExtension {
            extension: "cbz".into()
        }]
    );
}

fn with_trigger(trigger: Trigger, actions: Vec<Action>) -> Rule {
    Rule {
        trigger,
        actions,
        ..sample_rule()
    }
}

fn at_time(time: &str, date: Option<&str>) -> Trigger {
    Trigger::AtTime {
        time: time.into(),
        days: vec![],
        date: date.map(Into::into),
        folder: None,
        recursive: false,
    }
}

fn idle(minutes: u32, cpu: Option<u32>) -> Trigger {
    Trigger::Idle {
        minutes,
        max_network_kib_per_s: None,
        max_cpu_percent: cpu,
    }
}

fn power(secs: u32) -> Action {
    Action::Power {
        mode: PowerMode::Shutdown,
        countdown_secs: secs,
    }
}

fn errors(rule: &Rule) -> Vec<String> {
    rule.validate().unwrap_err()
}

#[test]
fn at_time_json_round_trip() {
    let json = r#"{"type":"atTime","time":"22:00","days":["mon"],"date":null,"folder":null,"recursive":false}"#;
    let t: Trigger = serde_json::from_str(json).unwrap();
    assert_eq!(
        t,
        Trigger::AtTime {
            time: "22:00".into(),
            days: vec![Day::Mon],
            date: None,
            folder: None,
            recursive: false
        }
    );
    assert_eq!(serde_json::to_string(&t).unwrap(), json);
}

#[test]
fn idle_json_round_trip() {
    let json = r#"{"type":"idle","minutes":10,"maxNetworkKibPerS":500,"maxCpuPercent":null}"#;
    let t: Trigger = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&t).unwrap(), json);
    assert!(t.is_system());
    assert_eq!(t.folder(), None);
}

#[test]
fn power_kind_and_json() {
    let json = r#"{"type":"power","mode":"shutdown","countdownSecs":60}"#;
    let a: Action = serde_json::from_str(json).unwrap();
    assert_eq!(a, power(60));
    assert_eq!(a.kind(), "power");
    assert!(!a.needs_file());
    assert_eq!(serde_json::to_string(&a).unwrap(), json);
}

#[test]
fn validate_rejects_bad_time() {
    for t in ["25:00", "12:60", "9:00", "ab:cd", ""] {
        assert!(errors(&with_trigger(at_time(t, None), vec![power(60)]))
            .contains(&"Heure invalide : utilisez HH:MM.".to_string()));
    }
    assert_eq!(
        with_trigger(at_time("23:59", None), vec![power(60)]).validate(),
        Ok(())
    );
}

#[test]
fn validate_rejects_bad_date() {
    let r = with_trigger(at_time("22:00", Some("2026-13-01")), vec![power(60)]);
    assert_eq!(
        errors(&r),
        vec!["Date invalide : utilisez AAAA-MM-JJ.".to_string()]
    );
}

#[test]
fn validate_rejects_unpadded_date() {
    let r = with_trigger(at_time("22:00", Some("2026-1-1")), vec![power(60)]);
    assert_eq!(
        errors(&r),
        vec!["Date invalide : utilisez AAAA-MM-JJ.".to_string()]
    );
}

#[test]
fn at_time_folder_must_be_absolute() {
    let t = Trigger::AtTime {
        time: "22:00".into(),
        days: vec![],
        date: None,
        folder: Some("relatif".into()),
        recursive: false,
    };
    assert!(errors(&with_trigger(t, sample_rule().actions))
        .contains(&"Le dossier surveillé doit être un chemin absolu.".to_string()));
}

#[test]
fn validate_idle_minimum() {
    assert_eq!(
        errors(&with_trigger(idle(4, None), vec![power(60)])),
        vec!["La durée d'inactivité doit être d'au moins 5 minutes.".to_string()]
    );
    assert_eq!(
        with_trigger(idle(5, Some(100)), vec![power(60)]).validate(),
        Ok(())
    );
    assert_eq!(
        errors(&with_trigger(idle(5, Some(0)), vec![power(60)])),
        vec!["Le seuil processeur doit être entre 1 et 100 %.".to_string()]
    );
}

#[test]
fn validate_countdown_bounds() {
    for secs in [29, 601] {
        assert_eq!(
            errors(&with_trigger(idle(5, None), vec![power(secs)])),
            vec!["Le compte à rebours doit être entre 30 et 600 secondes.".to_string()]
        );
    }
    for secs in [30, 600] {
        assert_eq!(
            with_trigger(idle(5, None), vec![power(secs)]).validate(),
            Ok(())
        );
    }
}

#[test]
fn system_rule_rejects_file_action() {
    let mv = Action::Move {
        destination: std::env::temp_dir(),
    };
    assert_eq!(
        errors(&with_trigger(idle(5, None), vec![mv])),
        vec!["Cette règle ne porte sur aucun fichier : l'action « Déplacer vers » n'est pas possible.".to_string()]
    );
}

#[test]
fn power_must_be_last() {
    let notify = Action::Notify {
        title: "t".into(),
        body: "b".into(),
    };
    let r = with_trigger(at_time("22:00", None), vec![power(60), notify]);
    assert!(errors(&r).contains(
        &"L'action « Éteindre / redémarrer / veille » doit être la dernière.".to_string()
    ));
}

#[test]
fn power_after_file_actions_is_valid_on_a_folder_rule() {
    let mut actions = sample_rule().actions;
    actions.push(power(60));
    assert_eq!(
        with_trigger(sample_rule().trigger, actions).validate(),
        Ok(())
    );
}

fn script(src: &str, timeout_secs: u32) -> Action {
    Action::RunScript {
        script: src.into(),
        timeout_secs,
    }
}

#[test]
fn run_script_json_round_trip() {
    let json = r#"{"type":"runScript","script":"Write-Output 'Été'","timeoutSecs":300}"#;
    let a: Action = serde_json::from_str(json).unwrap();
    assert_eq!(a, script("Write-Output 'Été'", 300));
    assert_eq!(a.kind(), "runScript");
    assert!(!a.needs_file());
    assert_eq!(serde_json::to_string(&a).unwrap(), json);
}

#[test]
fn validate_rejects_empty_script() {
    let r = with_trigger(at_time("22:00", None), vec![script(" \r\n ", 300)]);
    assert_eq!(errors(&r), vec!["Le script est vide.".to_string()]);
}

#[test]
fn validate_script_timeout_bounds() {
    for bad in [0, 3601] {
        let r = with_trigger(at_time("22:00", None), vec![script("exit 0", bad)]);
        assert_eq!(
            errors(&r),
            vec!["Délai du script : entre 1 et 3600 secondes.".to_string()]
        );
    }
    for ok in [1, 3600] {
        assert_eq!(
            with_trigger(at_time("22:00", None), vec![script("exit 0", ok)]).validate(),
            Ok(())
        );
    }
    // Also fine in a file rule.
    let r = Rule {
        actions: vec![script("exit 0", 300)],
        ..sample_rule()
    };
    assert_eq!(r.validate(), Ok(()));
}
