//! Rule normalization and validation (spec §5.2). Messages are shown verbatim in the UI.

use crate::conditions::compile_glob;
use crate::model::{Action, Condition, Rule, Trigger};
use crate::template::{render, TemplateContext};
use chrono::Local;
use chrono::NaiveDate;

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
pub const ERR_BAD_TIME: &str = "Heure invalide : utilisez HH:MM.";
pub const ERR_BAD_DATE: &str = "Date invalide : utilisez AAAA-MM-JJ.";
pub const ERR_IDLE_MINUTES: &str = "La durée d'inactivité doit être d'au moins 5 minutes.";
pub const ERR_CPU_PERCENT: &str = "Le seuil processeur doit être entre 1 et 100 %.";
pub const ERR_COUNTDOWN: &str = "Le compte à rebours doit être entre 30 et 600 secondes.";
pub const ERR_SCRIPT_EMPTY: &str = "Le script est vide.";
pub const ERR_SCRIPT_TIMEOUT: &str = "Délai du script : entre 1 et 3600 secondes.";
pub const ERR_EXTENSION_REQUIRED: &str = "Indiquez la nouvelle extension.";

/// `HH:MM`, 24 h, two digits each.
fn is_valid_time(time: &str) -> bool {
    let b = time.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && [0, 1, 3, 4].iter().all(|&i| b[i].is_ascii_digit())
        && time[..2].parse::<u32>().is_ok_and(|h| h < 24)
        && time[3..].parse::<u32>().is_ok_and(|m| m < 60)
}

/// The action's label as the UI shows it.
fn action_label(action: &Action) -> &'static str {
    match action {
        Action::Rename { .. } => "Renommer",
        Action::Move { .. } => "Déplacer vers",
        Action::Copy { .. } => "Copier vers",
        Action::ConvertToPdf { .. } => "Convertir en PDF",
        Action::ChangeExtension { .. } => "Changer l'extension",
        Action::Notify { .. } => "Notifier",
        Action::Power { .. } => "Éteindre / redémarrer / veille",
        Action::RunScript { .. } => "Exécuter un script",
    }
}

/// Characters that cannot appear in an extension typed for « Changer l'extension ».
fn is_bad_extension_char(c: char) -> bool {
    "<>:\"/\\|?* .".contains(c) || c.is_control()
}

/// Canonical form of a target extension: leading spaces and dots dropped, trailing spaces dropped, lowercase.
fn normalize_target_extension(raw: &str) -> String {
    raw.trim_start_matches(|c: char| c.is_whitespace() || c == '.')
        .trim_end()
        .to_lowercase()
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
                *extension = normalize_target_extension(extension);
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

        match &self.trigger {
            Trigger::FileAppeared { .. } => {}
            Trigger::AtTime { time, date, .. } => {
                if !is_valid_time(time) {
                    errors.push(ERR_BAD_TIME.to_string());
                }
                if let Some(date) = date {
                    if date.len() != 10 || NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
                        errors.push(ERR_BAD_DATE.to_string());
                    }
                }
            }
            Trigger::Idle {
                minutes,
                max_cpu_percent,
                ..
            } => {
                if *minutes < 5 {
                    errors.push(ERR_IDLE_MINUTES.to_string());
                }
                if max_cpu_percent.is_some_and(|p| !(1..=100).contains(&p)) {
                    errors.push(ERR_CPU_PERCENT.to_string());
                }
            }
        }
        if let Some((folder, _)) = self.trigger.folder() {
            if !folder.is_absolute() {
                errors.push(ERR_FOLDER_NOT_ABSOLUTE.to_string());
            }
        }

        if self.actions.is_empty() {
            errors.push(ERR_NO_ACTION.to_string());
        }

        if self.trigger.is_system() {
            for action in self.actions.iter().filter(|a| a.needs_file()) {
                errors.push(format!(
                    "Cette règle ne porte sur aucun fichier : l'action « {} » n'est pas possible.",
                    action_label(action)
                ));
            }
        }
        for action in &self.actions {
            if let Action::RunScript {
                script,
                timeout_secs,
            } = action
            {
                if script.trim().is_empty() {
                    errors.push(ERR_SCRIPT_EMPTY.to_string());
                }
                if !(1..=3600).contains(timeout_secs) {
                    errors.push(ERR_SCRIPT_TIMEOUT.to_string());
                }
            }
        }
        for (i, action) in self.actions.iter().enumerate() {
            if let Action::Power { countdown_secs, .. } = action {
                if !(30..=600).contains(countdown_secs) {
                    errors.push(ERR_COUNTDOWN.to_string());
                }
                if i + 1 != self.actions.len() {
                    errors.push(format!(
                        "L'action « {} » doit être la dernière.",
                        action_label(action)
                    ));
                }
            }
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
                let ext = normalize_target_extension(extension);
                if ext.is_empty() {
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

        // A system rule hides its conditions (it acts on no file): they cannot block its save.
        for condition in self.conditions.iter().filter(|_| !self.trigger.is_system()) {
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
