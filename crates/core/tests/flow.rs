mod common;

use common::*;
use winflow_core::conditions::FileFacts;
use winflow_core::*;

fn facts(name: &str) -> FileFacts {
    FileFacts::new(folder().join(name), 10)
}

fn cases(flow: &Flow) -> &[Case] {
    match &flow.nodes[0].kind {
        NodeKind::Branch { cases } => cases,
        other => panic!("expected a branch, got {other:?}"),
    }
}

fn ids(flow: &Flow) -> Vec<&str> {
    flow.nodes.iter().map(|n| n.id.as_str()).collect()
}

fn watch() -> Trigger {
    Trigger::FileAppeared {
        folders: vec![folder()],
        recursive: false,
        changes: false,
        replace: false,
    }
}

#[test]
fn first_true_case_wins() {
    let f = tri(&folder());
    assert_eq!(choose(cases(&f), &facts("facture.jpg")), ("c1", "Images"));
    assert_eq!(choose(cases(&f), &facts("facture.pdf")), ("c2", "Factures"));
}

#[test]
fn else_when_no_case_holds() {
    let f = tri(&folder());
    assert_eq!(choose(cases(&f), &facts("notes.txt")), ("else", "Sinon"));
}

#[test]
fn negate_inverts_one_condition() {
    let mut c = case("c", "Finales", vec![ext("jpg"), contains("brouillon")]);
    c.conditions[1].negate = true;
    let cases = [c];
    assert_eq!(choose(&cases, &facts("a.jpg")).0, "c");
    assert_eq!(choose(&cases, &facts("brouillon.jpg")).0, ELSE);
    assert_eq!(choose(&cases, &facts("a.txt")).0, ELSE);
}

#[test]
fn case_mode_any_and_all() {
    let mut c = case("c", "X", vec![ext("jpg"), contains("facture")]);
    assert_eq!(choose(&[c.clone()], &facts("a.jpg")).0, ELSE);
    c.match_mode = MatchMode::Any;
    assert_eq!(choose(&[c], &facts("a.jpg")).0, "c");
}

#[test]
fn takes_is_false_when_the_path_ends_before_an_action() {
    let f = tri(&folder());
    assert!(f.takes(&facts("a.jpg")));
    assert!(f.takes(&facts("facture.pdf")));
    assert!(!f.takes(&facts("notes.txt")));
}

#[test]
fn two_branches_can_share_the_next_node() {
    let f = tri(&folder());
    assert_eq!(f.next("photo", OUT).unwrap().id, "fin");
    assert_eq!(f.next("nom", OUT).unwrap().id, "fin");
    assert_eq!(f.next("fin", OUT), None);
}

#[test]
fn cyclic_flow_does_not_hang() {
    let f = Flow {
        trigger_position: None,
        nodes: vec![branch("a", vec![]), branch("b", vec![])],
        edges: vec![
            edge("trigger", "out", "a"),
            edge("a", "else", "b"),
            edge("b", "else", "a"),
        ],
    };
    assert!(!f.takes(&facts("a.jpg")));
    assert_eq!(f.as_line(), None);
}

#[test]
fn as_line_follows_the_links_not_the_storage_order() {
    let mut f = Flow::line(vec![rename("a"), notify()]);
    f.nodes.reverse();
    let line: Vec<&str> = f.as_line().unwrap().iter().map(|n| n.id.as_str()).collect();
    assert_eq!(line, ["n1", "n2"]);
    assert_eq!(tri(&folder()).as_line(), None);
}

#[test]
fn power_is_found_wherever_it_is() {
    let mut f = tri(&folder());
    assert_eq!(f.power(), None);
    f.nodes.push(act(
        "p",
        Action::Power {
            mode: PowerMode::Sleep,
            countdown_secs: 60,
        },
    ));
    assert_eq!(f.power(), Some((PowerMode::Sleep, 60)));
}

#[test]
fn v1_with_conditions_becomes_branch_then_line() {
    let f = RuleV1::into_flow(
        &watch(),
        MatchMode::Any,
        vec![ext("pdf")],
        vec![rename("a"), notify()],
    );
    assert_eq!(ids(&f), ["n1", "n2", "n3"]);
    assert_eq!(
        f.edges,
        [
            edge("trigger", "out", "n1"),
            edge("n1", "c1", "n2"),
            edge("n2", "out", "n3"),
        ]
    );
    let mut expected = case("c1", "Correspond", vec![ext("pdf")]);
    expected.match_mode = MatchMode::Any;
    assert_eq!(cases(&f), [expected]);
}

#[test]
fn v1_without_conditions_has_no_branch() {
    let actions = vec![rename("a"), notify()];
    let f = RuleV1::into_flow(&watch(), MatchMode::All, vec![], actions.clone());
    assert_eq!(f, Flow::line(actions));
    assert_eq!(
        f.edges,
        [edge("trigger", "out", "n1"), edge("n1", "out", "n2")]
    );
}

#[test]
fn v1_system_rule_drops_hidden_conditions() {
    let idle = Trigger::Idle {
        minutes: 10,
        max_network_kib_per_s: None,
        max_cpu_percent: None,
    };
    let f = RuleV1::into_flow(&idle, MatchMode::All, vec![ext("pdf")], vec![notify()]);
    assert_eq!(f, Flow::line(vec![notify()]));
}

#[test]
fn flow_json_is_camel_case() {
    let f = tri(&folder());
    let json = serde_json::to_string(&f).unwrap();
    assert!(json.contains("\"triggerPosition\":null"), "{json}");
    assert!(json.contains("\"matchMode\":\"all\""), "{json}");
    assert!(
        json.contains("\"kind\":{\"type\":\"branch\",\"cases\""),
        "{json}"
    );
    assert_eq!(serde_json::from_str::<Flow>(&json).unwrap(), f);
}

#[test]
fn a_flow_leaves_the_file_unless_some_way_takes_it() {
    let line = |actions| Flow::line(actions).leaves_the_file();
    let copy = Action::Copy {
        destination: folder(),
    };
    let pdf = |keep_source| Action::ConvertToPdf { keep_source };
    assert!(line(vec![copy.clone(), notify()]));
    // What moves then is the PDF.
    assert!(line(vec![pdf(true), mv(&folder())]));
    assert!(!line(vec![copy, mv(&folder())]));
    assert!(!line(vec![pdf(false)]));
    assert!(!tri(&folder()).leaves_the_file());
}
