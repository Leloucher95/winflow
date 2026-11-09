//! Winflow core engine: rule model, validation and (later) conditions, templates, actions.
//! Pure Rust: no OS-specific calls live here (spec §4).

pub mod conditions;
pub mod model;
pub mod paths;
pub mod template;
pub mod validate;

pub use model::{Action, Condition, MatchMode, Rule, Trigger};
