//! Winflow core engine: rule model, validation and (later) conditions, templates, actions.
//! Pure Rust: no OS-specific calls live here (spec §4).

pub mod actions;
pub mod archive;
pub mod conditions;
pub mod convert;
pub mod engine;
pub mod flow;
pub mod journal;
pub mod model;
pub mod notifier;
pub mod paths;
pub mod reconcile;
pub mod rule_v1;
pub mod scan;
pub mod schedule;
pub mod script;
pub mod simulate;
pub mod template;
pub mod testing;
pub mod undo;
pub mod validate;

pub use flow::{
    choose, Case, Check, Edge, Flow, Node, NodeKind, Position, BRANCH, ELSE, ELSE_LABEL, OUT,
    TRIGGER,
};
pub use journal::{partial_path, unique_token, IntentPhase, Journal, NoJournal, StepIntent};
pub use model::{Action, Condition, Day, MatchMode, PowerMode, Rule, Trigger};
pub use reconcile::{identical, reconcile, Reconciled};
pub use rule_v1::{rule_from_json, RuleV1};
