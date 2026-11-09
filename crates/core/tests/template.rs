use chrono::{Local, TimeZone};
use winflow_core::template::*;

fn ctx() -> TemplateContext {
    TemplateContext {
        stem: "Facture".into(),
        ext: Some("pdf".into()),
        now: Local.with_ymd_and_hms(2026, 3, 5, 10, 0, 0).unwrap(),
        modified: Local.with_ymd_and_hms(2025, 12, 31, 8, 0, 0).unwrap(),
    }
}

#[test]
fn renders_tokens() {
    assert_eq!(
        render("{date}_{name}.{ext}", &ctx()).unwrap(),
        "2026-03-05_Facture.pdf"
    );
}

#[test]
fn renders_formats() {
    assert_eq!(
        render("{date:%Y}-{modified:%m}", &ctx()).unwrap(),
        "2026-12"
    );
}

#[test]
fn escapes_braces() {
    assert_eq!(render("{{x}}", &ctx()).unwrap(), "{x}");
}

#[test]
fn unknown_token() {
    assert_eq!(
        render("{foo}", &ctx()),
        Err(TemplateError::UnknownToken("foo".into()))
    );
}

#[test]
fn unclosed() {
    assert_eq!(render("{name", &ctx()), Err(TemplateError::Unclosed));
}

#[test]
fn invalid_format() {
    assert!(matches!(
        render("{date:%Q}", &ctx()),
        Err(TemplateError::InvalidFormat(_))
    ));
}

#[test]
fn missing_ext_renders_empty() {
    let c = TemplateContext { ext: None, ..ctx() };
    assert_eq!(render("{name}{ext}", &c).unwrap(), "Facture");
}

#[test]
fn keeps_unicode() {
    let c = TemplateContext {
        stem: "Économie été".into(),
        ..ctx()
    };
    assert_eq!(render("{name}", &c).unwrap(), "Économie été");
}
