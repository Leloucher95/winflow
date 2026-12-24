//! Rule normalization and validation (spec §5.2). Messages are shown verbatim in the UI.

use crate::conditions::compile_glob;
use crate::flow::{Case, Flow, NodeKind, ELSE, OUT, TRIGGER};
use crate::model::{Action, Condition, Rule, Trigger};
use crate::paths::path_key;
use crate::template::{render, TemplateContext};
use chrono::Local;
use chrono::NaiveDate;
use std::collections::{HashMap, HashSet};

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
pub const ERR_SEVERAL_PDF_CONVERSIONS: &str = "Une seule conversion PDF par chemin.";
pub const ERR_SEVERAL_POWER: &str =
    "Une seule action « Éteindre / redémarrer / veille » par règle.";
pub const ERR_LOOP: &str = "Le flux contient une boucle.";
pub const ERR_PORT_TWICE: &str = "Une sortie ne peut mener qu'à une étape.";
pub const ERR_UNKNOWN_LINK: &str = "Un lien mène à une étape inconnue.";
pub const ERR_CASE_NAME: &str = "Donnez un nom à chaque cas.";
pub const ERR_SYSTEM_BRANCH: &str =
    "Cette règle ne porte sur aucun fichier : l'embranchement n'est pas possible.";
pub const BRANCH_LABEL: &str = "Embranchement";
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
        Action::Extract => "Décompresser",
        Action::Compress { .. } => "Compresser en .zip",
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

/// What is wrong with the links alone. Empty: every node is on some path from the trigger, without a loop.
fn link_errors(flow: &Flow) -> Vec<String> {
    let mut ports: HashSet<(&str, &str)> = HashSet::from([(TRIGGER, OUT)]);
    let mut ids: HashSet<&str> = HashSet::from([TRIGGER]);
    let mut known = true;
    for node in &flow.nodes {
        known &= ids.insert(&node.id);
        match &node.kind {
            NodeKind::Action { .. } => known &= ports.insert((&node.id, OUT)),
            NodeKind::Branch { cases } => {
                for port in cases.iter().map(|c| c.id.as_str()).chain([ELSE]) {
                    known &= ports.insert((&node.id, port));
                }
            }
        }
    }
    let mut used = HashSet::new();
    let mut twice = false;
    for e in &flow.edges {
        let port = (e.from.as_str(), e.port.as_str());
        known &= ports.contains(&port) && e.to != TRIGGER && ids.contains(e.to.as_str());
        twice |= !used.insert(port);
    }
    if !known {
        return vec![ERR_UNKNOWN_LINK.into()];
    }
    if twice {
        return vec![ERR_PORT_TWICE.into()];
    }
    if flow.sorted().is_none() {
        return vec![ERR_LOOP.into()];
    }

    let mut reached: HashSet<&str> = HashSet::from([TRIGGER]);
    let mut todo = vec![TRIGGER];
    while let Some(from) = todo.pop() {
        for e in flow.edges.iter().filter(|e| e.from == from) {
            if reached.insert(&e.to) {
                todo.push(&e.to);
            }
        }
    }
    flow.nodes
        .iter()
        .filter(|n| !reached.contains(n.id.as_str()))
        .map(|n| {
            let label = match &n.kind {
                NodeKind::Action { action } => action_label(action),
                NodeKind::Branch { .. } => BRANCH_LABEL,
            };
            format!("L'étape « {label} » n'est reliée à rien.")
        })
        .collect()
}

/// Not filled in: always false, or always true once negated.
fn is_blank(condition: &Condition) -> bool {
    match condition {
        Condition::Extension { any_of } | Condition::ArchiveContent { any_of, .. } => {
            any_of.is_empty()
        }
        Condition::NameContains { text, .. } => text.is_empty(),
        Condition::NameGlob { pattern } => pattern.is_empty(),
        Condition::SizeAtLeast { .. } | Condition::SizeAtMost { .. } => false,
    }
}

/// The most PDF conversions one file can meet. The flow has no loop.
fn conversions_on_a_path(flow: &Flow) -> usize {
    let mut most: HashMap<&str, usize> = HashMap::new();
    for node in flow.sorted().unwrap_or_default() {
        let here = most.get(node.id.as_str()).copied().unwrap_or(0)
            + usize::from(matches!(
                &node.kind,
                NodeKind::Action {
                    action: Action::ConvertToPdf { .. }
                }
            ));
        most.insert(&node.id, here);
        for e in flow.edges.iter().filter(|e| e.from == node.id) {
            let next = most.entry(&e.to).or_default();
            *next = here.max(*next);
        }
    }
    most.into_values().max().unwrap_or(0)
}

impl Rule {
    /// Silent normalization: extensions are trimmed, lowercased and stripped of leading dots; a folder listed twice
    /// counts once.
    pub fn normalized(mut self) -> Rule {
        if let Trigger::FileAppeared { folders, .. } | Trigger::AtTime { folders, .. } =
            &mut self.trigger
        {
            let mut seen = HashSet::new();
            folders.retain(|f| seen.insert(path_key(f)));
        }
        for node in &mut self.flow.nodes {
            match &mut node.kind {
                NodeKind::Action {
                    action: Action::ChangeExtension { extension },
                } => *extension = normalize_target_extension(extension),
                NodeKind::Action { .. } => {}
                NodeKind::Branch { cases } => {
                    for check in cases.iter_mut().flat_map(|c| &mut c.conditions) {
                        if let Condition::Extension { any_of }
                        | Condition::ArchiveContent { any_of, .. } = &mut check.condition
                        {
                            *any_of = any_of
                                .iter()
                                .map(|e| e.trim().trim_start_matches('.').to_lowercase())
                                .filter(|e| !e.is_empty())
                                .collect();
                        }
                    }
                }
            }
        }
        self
    }

    /// Returns every problem found, in a stable order (name, trigger, folder, links, cases, actions).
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
        let (folders, _) = self.trigger.folders();
        if folders.iter().any(|f| !f.is_absolute())
            || (folders.is_empty() && !self.trigger.is_system())
        {
            errors.push(ERR_FOLDER_NOT_ABSOLUTE.to_string());
        }

        let actions: Vec<&Action> = self.flow.actions().map(|(_, a)| a).collect();
        let cases: Vec<&Case> = self
            .flow
            .nodes
            .iter()
            .filter_map(|n| match &n.kind {
                NodeKind::Branch { cases } => Some(cases),
                NodeKind::Action { .. } => None,
            })
            .flatten()
            .collect();
        if actions.is_empty() {
            errors.push(ERR_NO_ACTION.to_string());
        }
        let links = link_errors(&self.flow);
        let linked = links.is_empty();
        errors.extend(links);

        if self.trigger.is_system() && actions.len() < self.flow.nodes.len() {
            errors.push(ERR_SYSTEM_BRANCH.to_string());
        }
        if cases.iter().any(|c| c.label.trim().is_empty()) {
            errors.push(ERR_CASE_NAME.to_string());
        }
        for case in cases.iter().filter(|c| c.conditions.is_empty()) {
            errors.push(format!("Le cas « {} » n'a aucune condition.", case.label));
        }
        for case in cases
            .iter()
            .filter(|c| c.conditions.iter().any(|k| is_blank(&k.condition)))
        {
            errors.push(format!("Le cas « {} » a une condition vide.", case.label));
        }

        if self.trigger.is_system() {
            for action in actions.iter().filter(|a| a.needs_file()) {
                errors.push(format!(
                    "Cette règle ne porte sur aucun fichier : l'action « {} » n'est pas possible.",
                    action_label(action)
                ));
            }
        }
        for action in &actions {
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
        for (node, action) in self.flow.actions() {
            if let Action::Power { countdown_secs, .. } = action {
                if !(30..=600).contains(countdown_secs) {
                    errors.push(ERR_COUNTDOWN.to_string());
                }
                if linked && self.flow.next(&node.id, OUT).is_some() {
                    errors.push(format!(
                        "L'action « {} » doit être la dernière.",
                        action_label(action)
                    ));
                }
            }
        }
        let powers = actions
            .iter()
            .filter(|a| matches!(a, Action::Power { .. }))
            .count();
        if powers > 1 {
            errors.push(ERR_SEVERAL_POWER.to_string());
        }

        let relative_destination = actions.iter().any(|a| match a {
            Action::Move { destination } | Action::Copy { destination } => {
                !destination.is_absolute()
            }
            _ => false,
        });
        if relative_destination {
            errors.push(ERR_DESTINATION_NOT_ABSOLUTE.to_string());
        }

        for action in &actions {
            if let Action::Rename { template } = action {
                if let Err(detail) = check_rename_template(template) {
                    errors.push(format!("Gabarit invalide : {detail}"));
                }
            }
        }

        for action in &actions {
            if let Action::ChangeExtension { extension } = action {
                let ext = normalize_target_extension(extension);
                if ext.is_empty() {
                    errors.push(ERR_EXTENSION_REQUIRED.to_string());
                } else if ext.chars().any(is_bad_extension_char) {
                    errors.push(format!("Extension invalide : {ext}"));
                }
            }
        }

        if linked && conversions_on_a_path(&self.flow) > 1 {
            errors.push(ERR_SEVERAL_PDF_CONVERSIONS.to_string());
        }

        for check in cases.iter().flat_map(|c| &c.conditions) {
            if let Condition::NameGlob { pattern } = &check.condition {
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
