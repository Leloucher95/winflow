//! Winflow core engine: rule model, validation and (later) conditions, templates, actions.
//! Pure Rust: no OS-specific calls live here (spec §4).

pub mod actions;
pub mod conditions;
pub mod convert;
pub mod engine;
pub mod model;
pub mod notifier;
pub mod paths;
pub mod simulate;
pub mod template;
pub mod testing;
pub mod validate;

pub use model::{Action, Condition, MatchMode, Rule, Trigger};
