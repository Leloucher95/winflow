mod common;

use common::*;
use winflow_core::*;

fn actions(r: &Rule) -> Vec<Action> {
    r.flow.actions().map(|(_, a)| a.clone()).collect()
}

/// Every condition of every case, in order.
fn conditions(r: &Rule) -> Vec<Condition> {
    let cases = r.flow.nodes.iter().flat_map(|n| match &n.kind {
        NodeKind::Branch { cases } => cases.clone(),
        NodeKind::Action { .. } => vec![],
    });
    cases
        .flat_map(|c| c.conditions)
        .map(|c| c.condition)
        .collect()
}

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
    let r: Rule = RuleV1 {
        name: "   ".into(),
        ..sample_v1()
    }
    .into();
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Le nom de la règle est obligatoire.".to_string()));
}

#[test]
fn validate_rejects_relative_folder() {
    let r: Rule = RuleV1 {
        trigger: Trigger::FileAppeared {
            folders: vec!["relatif".into()],
            recursive: false,
            changes: false,
            replace: false,
        },
        ..sample_v1()
    }
    .into();
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Le dossier surveillé doit être un chemin absolu.".to_string()));
}

#[test]
fn validate_requires_an_action() {
    let r: Rule = RuleV1 {
        actions: vec![],
        ..sample_v1()
    }
    .into();
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Ajoutez au moins une action.".to_string()));
}

#[test]
fn validate_rejects_relative_destination() {
    let r: Rule = RuleV1 {
        actions: vec![Action::Copy {
            destination: "drive".into(),
        }],
        ..sample_v1()
    }
    .into();
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"La destination doit être un chemin absolu.".to_string()));
}

#[test]
fn validate_rejects_two_pdf_conversions() {
    let c = Action::ConvertToPdf { keep_source: true };
    let r: Rule = RuleV1 {
        actions: vec![c.clone(), c],
        ..sample_v1()
    }
    .into();
    assert!(r
        .validate()
        .unwrap_err()
        .contains(&"Une seule conversion PDF par chemin.".to_string()));
}

#[test]
fn validate_collects_all_errors() {
    let r: Rule = RuleV1 {
        name: "".into(),
        actions: vec![],
        ..sample_v1()
    }
    .into();
    assert_eq!(r.validate().unwrap_err().len(), 2);
}

#[test]
fn normalized_strips_dots_and_lowercases_extensions() {
    let r: Rule = RuleV1 {
        conditions: vec![Condition::Extension {
            any_of: vec![".DOCX".into(), " Pdf ".into()],
        }],
        ..sample_v1()
    }
    .into();
    assert_eq!(
        conditions(&r.normalized()),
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
    let r: Rule = RuleV1 {
        actions: vec![Action::Rename {
            template: "{oops}".into(),
        }],
        ..sample_v1()
    }
    .into();
    let errors = r.validate().unwrap_err();
    assert!(
        errors.iter().any(|e| e.starts_with("Gabarit invalide : ")),
        "{errors:?}"
    );
}

fn with_ext(e: &str) -> Rule {
    RuleV1 {
        actions: vec![Action::ChangeExtension {
            extension: e.into(),
        }],
        ..sample_v1()
    }
    .into()
}

#[test]
fn normalized_cleans_target_extension() {
    assert_eq!(
        actions(&with_ext(" .CBZ ").normalized()),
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
        actions(&with_ext(". cbz").normalized()),
        vec![Action::ChangeExtension {
            extension: "cbz".into()
        }]
    );
}

fn with_trigger(trigger: Trigger, actions: Vec<Action>) -> Rule {
    RuleV1 {
        trigger,
        actions,
        ..sample_v1()
    }
    .into()
}

fn at_time(time: &str, date: Option<&str>) -> Trigger {
    Trigger::AtTime {
        time: time.into(),
        days: vec![],
        date: date.map(Into::into),
        folders: vec![],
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
            folders: vec![],
            recursive: false
        }
    );
    assert_eq!(
        serde_json::to_string(&t).unwrap(),
        json.replace(r#""folder":null"#, r#""folders":[]"#)
    );
}

#[test]
fn idle_json_round_trip() {
    let json = r#"{"type":"idle","minutes":10,"maxNetworkKibPerS":500,"maxCpuPercent":null}"#;
    let t: Trigger = serde_json::from_str(json).unwrap();
    assert_eq!(serde_json::to_string(&t).unwrap(), json);
    assert!(t.is_system());
    assert_eq!(t.folders(), (&[][..], false));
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
        folders: vec!["relatif".into()],
        recursive: false,
    };
    assert!(errors(&with_trigger(t, sample_v1().actions))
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
    let mut actions = sample_v1().actions;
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
    let r: Rule = RuleV1 {
        actions: vec![script("exit 0", 300)],
        ..sample_v1()
    }
    .into();
    assert_eq!(r.validate(), Ok(()));
}

fn tri_rule() -> Rule {
    flow_rule(tri(&folder()))
}

#[test]
fn a_branched_rule_is_valid() {
    // « Sinon » leads nowhere, and two steps join on the same one.
    assert_eq!(tri_rule().validate(), Ok(()));
}

#[test]
fn validate_rejects_an_unlinked_step() {
    let mut r = tri_rule();
    r.flow.edges.retain(|e| e.to != "photo");
    assert_eq!(
        errors(&r),
        ["L'étape « Déplacer vers » n'est reliée à rien."]
    );
    let mut r = tri_rule();
    r.flow
        .nodes
        .push(branch("seul", vec![case("c1", "X", vec![ext("a")])]));
    assert_eq!(
        errors(&r),
        ["L'étape « Embranchement » n'est reliée à rien."]
    );
}

#[test]
fn validate_rejects_a_loop() {
    let mut r = tri_rule();
    r.flow.edges.push(edge("fin", "out", "b"));
    assert_eq!(errors(&r), ["Le flux contient une boucle."]);
}

#[test]
fn validate_rejects_two_links_from_one_port() {
    let mut r = tri_rule();
    r.flow.edges.push(edge("b", "c1", "nom"));
    assert_eq!(errors(&r), ["Une sortie ne peut mener qu'à une étape."]);
}

#[test]
fn validate_rejects_a_link_to_an_unknown_step() {
    let unknown = ["Un lien mène à une étape inconnue."];
    for bad in [
        edge("fin", "out", "fantôme"),
        edge("fantôme", "out", "fin"),
        edge("b", "c9", "fin"),
        edge("fin", "else", "photo"),
        edge("fin", "out", "trigger"),
    ] {
        let mut r = tri_rule();
        r.flow.edges.push(bad.clone());
        assert_eq!(errors(&r), unknown, "{bad:?}");
    }
    let mut r = tri_rule();
    r.flow.nodes.push(act("fin", notify()));
    assert_eq!(errors(&r), unknown, "two steps with one id");
}

#[test]
fn validate_rejects_a_case_without_name_or_condition() {
    let mut r = tri_rule();
    let NodeKind::Branch { cases } = &mut r.flow.nodes[0].kind else {
        panic!("a branch comes first");
    };
    cases[0].label = "  ".into();
    cases[1].conditions.clear();
    assert_eq!(
        errors(&r),
        [
            "Donnez un nom à chaque cas.",
            "Le cas « Factures » n'a aucune condition."
        ]
    );
}

/// Blank, it would always be false (or, negated or as an empty text, always true): files would go astray silently.
#[test]
fn validate_rejects_a_blank_condition() {
    let blank = [
        Condition::Extension { any_of: vec![] },
        Condition::NameContains {
            text: String::new(),
            case_sensitive: false,
        },
        Condition::NameGlob {
            pattern: String::new(),
        },
    ];
    for condition in blank {
        let mut r = tri_rule();
        let NodeKind::Branch { cases } = &mut r.flow.nodes[0].kind else {
            panic!("a branch comes first");
        };
        cases[1].conditions = vec![condition.into()];
        assert_eq!(errors(&r), ["Le cas « Factures » a une condition vide."]);
    }
}

#[test]
fn validate_rejects_a_flow_without_action() {
    let r = flow_rule(Flow {
        trigger_position: None,
        nodes: vec![branch("b", vec![case("c1", "X", vec![ext("a")])])],
        edges: vec![edge("trigger", "out", "b")],
    });
    assert_eq!(errors(&r), ["Ajoutez au moins une action."]);
}

#[test]
fn power_is_unique_and_ends_its_path() {
    let mut r = tri_rule();
    r.flow.nodes.push(act("p1", power(60)));
    r.flow.edges.push(edge("b", "else", "p1"));
    assert_eq!(r.validate(), Ok(()));

    r.flow.nodes.push(act("p2", power(60)));
    r.flow.edges.push(edge("fin", "out", "p2"));
    assert_eq!(
        errors(&r),
        ["Une seule action « Éteindre / redémarrer / veille » par règle."]
    );
}

#[test]
fn pdf_twice_on_one_path_is_refused_but_once_per_branch_is_fine() {
    let pdf = || Action::ConvertToPdf { keep_source: true };
    let mut r = tri_rule();
    r.flow.nodes[1] = act("photo", pdf());
    r.flow.nodes[2] = act("nom", pdf());
    assert_eq!(r.validate(), Ok(()));
    r.flow.nodes[3] = act("fin", pdf());
    assert_eq!(errors(&r), ["Une seule conversion PDF par chemin."]);
}

#[test]
fn system_rule_rejects_a_branch() {
    let mut r = tri_rule();
    r.trigger = idle(5, None);
    assert_eq!(
        errors(&r)[0],
        "Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible."
    );
}

#[test]
fn bad_pattern_inside_a_case_is_reported() {
    let mut r = tri_rule();
    r.flow.nodes[0] = branch(
        "b",
        vec![
            case(
                "c1",
                "X",
                vec![Condition::NameGlob {
                    pattern: "[".into(),
                }],
            ),
            case("c2", "Y", vec![ext("a")]),
        ],
    );
    assert_eq!(errors(&r), ["Motif invalide : ["]);
}

#[test]
fn rule_from_json_reads_both_shapes() {
    let new = tri_rule();
    let json = serde_json::to_string(&new).unwrap();
    assert_eq!(rule_from_json(&json).unwrap(), new);

    let old = r#"{"id":3,"name":"R","enabled":true,
        "trigger":{"type":"fileAppeared","folder":"C:\\in","recursive":false},
        "matchMode":"all","conditions":[{"type":"extension","anyOf":["pdf"]}],
        "actions":[{"type":"move","destination":"C:\\out"}]}"#;
    let r = rule_from_json(old).unwrap();
    assert_eq!((r.id, r.name.as_str()), (Some(3), "R"));
    assert_eq!(r.flow.nodes.len(), 2);
    assert!(rule_from_json("{}").is_err());
}
