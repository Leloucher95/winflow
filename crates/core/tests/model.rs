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
