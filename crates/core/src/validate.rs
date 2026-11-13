//! Rule normalization and validation (spec §5.2). Messages are shown verbatim in the UI.

use crate::conditions::compile_glob;
use crate::model::{Action, Condition, Rule, Trigger};
use crate::template::{render, TemplateContext};
use chrono::Local;

/// Renders the template against a dummy file; it must succeed and produce a non-blank name.
fn check_rename_template(template: &str) -> Result<(), String> {
    let now = Local::now();
    let ctx = TemplateContext {
        stem: "x".into(),
        ext: Some("txt".into()),
        now,
        modified: now,
    };
    let rendered = render(template, &ctx).map_err(|e| e.to_string())?;
    if rendered.trim().is_empty() {
        return Err("le nom produit est vide".into());
    }
    Ok(())
}

pub const ERR_NAME_REQUIRED: &str = "Le nom de la règle est obligatoire.";
pub const ERR_FOLDER_NOT_ABSOLUTE: &str = "Le dossier surveillé doit être un chemin absolu.";
pub const ERR_NO_ACTION: &str = "Ajoutez au moins une action.";
pub const ERR_DESTINATION_NOT_ABSOLUTE: &str = "La destination doit être un chemin absolu.";
pub const ERR_SEVERAL_PDF_CONVERSIONS: &str = "Une seule conversion PDF par règle.";
pub const ERR_EXTENSION_REQUIRED: &str = "Indiquez la nouvelle extension.";

/// Characters that cannot appear in an extension typed for « Changer l'extension ».
fn is_bad_extension_char(c: char) -> bool {
    "<>:\"/\\|?* .".contains(c) || c.is_control()
}

impl Rule {
    /// Silent normalization: extensions are trimmed, lowercased and stripped of leading dots.
    pub fn normalized(mut self) -> Rule {
        for condition in &mut self.conditions {
            if let Condition::Extension { any_of } = condition {
                *any_of = any_of
                    .iter()
                    .map(|e| e.trim().trim_start_matches('.').to_lowercase())
                    .filter(|e| !e.is_empty())
                    .collect();
            }
        }
        for action in &mut self.actions {
            if let Action::ChangeExtension { extension } = action {
                *extension = extension.trim().trim_start_matches('.').to_lowercase();
            }
        }
        self
    }

    /// Returns every problem found, in a stable order (name, folder, actions, destinations, conversion).
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();

        if self.name.trim().is_empty() {
            errors.push(ERR_NAME_REQUIRED.to_string());
        }

        let Trigger::FileAppeared { folder, .. } = &self.trigger;
        if !folder.is_absolute() {
            errors.push(ERR_FOLDER_NOT_ABSOLUTE.to_string());
        }

        if self.actions.is_empty() {
            errors.push(ERR_NO_ACTION.to_string());
        }

        let relative_destination = self.actions.iter().any(|a| match a {
            Action::Move { destination } | Action::Copy { destination } => {
                !destination.is_absolute()
            }
            _ => false,
        });
        if relative_destination {
            errors.push(ERR_DESTINATION_NOT_ABSOLUTE.to_string());
        }

        for action in &self.actions {
            if let Action::Rename { template } = action {
                if let Err(detail) = check_rename_template(template) {
                    errors.push(format!("Gabarit invalide : {detail}"));
                }
            }
        }

        for action in &self.actions {
            if let Action::ChangeExtension { extension } = action {
                let ext = extension.trim();
                if ext.trim_start_matches('.').is_empty() {
                    errors.push(ERR_EXTENSION_REQUIRED.to_string());
                } else if ext.chars().any(is_bad_extension_char) {
                    errors.push(format!("Extension invalide : {ext}"));
                }
            }
        }

        let conversions = self
            .actions
            .iter()
            .filter(|a| matches!(a, Action::ConvertToPdf { .. }))
            .count();
        if conversions > 1 {
            errors.push(ERR_SEVERAL_PDF_CONVERSIONS.to_string());
        }

        for condition in &self.conditions {
            if let Condition::NameGlob { pattern } = condition {
                if compile_glob(pattern).is_none() {
                    errors.push(format!("Motif invalide : {pattern}"));
                }
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}
