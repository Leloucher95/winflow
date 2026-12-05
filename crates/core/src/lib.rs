//! Winflow core engine: rule model, validation and (later) conditions, templates, actions.
//! Pure Rust: no OS-specific calls live here (spec §4).

pub mod actions;
pub mod conditions;
pub mod convert;
pub mod engine;
pub mod journal;
pub mod model;
pub mod notifier;
pub mod paths;
pub mod reconcile;
pub mod scan;
pub mod schedule;
pub mod script;
pub mod simulate;
pub mod template;
pub mod testing;
pub mod undo;
pub mod validate;

pub use journal::{partial_path, unique_token, IntentPhase, Journal, NoJournal, StepIntent};
pub use model::{Action, Condition, Day, MatchMode, PowerMode, Rule, Trigger};
pub use reconcile::{identical, reconcile, Reconciled};
