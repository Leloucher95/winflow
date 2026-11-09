//! File name templates (spec §6.3): `{name}`, `{ext}`, `{date}`, `{date:FMT}`, `{modified}`,
//! `{modified:FMT}`, and `{{` / `}}` for literal braces.

use chrono::format::{Item, StrftimeItems};
use chrono::{DateTime, Local};
use std::fmt;

const DEFAULT_DATE_FORMAT: &str = "%Y-%m-%d";

/// Values available to a template.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateContext {
    /// Original name without extension.
    pub stem: String,
    /// Original extension without the dot.
    pub ext: Option<String>,
    /// Execution time.
    pub now: DateTime<Local>,
    /// Last modification time of the file.
    pub modified: DateTime<Local>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateError {
    UnknownToken(String),
    Unclosed,
    InvalidFormat(String),
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TemplateError::UnknownToken(t) => write!(f, "jeton inconnu « {t} »"),
            TemplateError::Unclosed => write!(f, "accolade non fermée"),
            TemplateError::InvalidFormat(fmt) => write!(f, "format de date invalide « {fmt} »"),
        }
    }
}

impl std::error::Error for TemplateError {}

/// Renders `template` in a single pass over its characters.
pub fn render(template: &str, ctx: &TemplateContext) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut token = String::new();
                let mut closed = false;
                for t in chars.by_ref() {
                    if t == '}' {
                        closed = true;
                        break;
                    }
                    token.push(t);
                }
                if !closed {
                    return Err(TemplateError::Unclosed);
                }
                out.push_str(&render_token(&token, ctx)?);
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn render_token(token: &str, ctx: &TemplateContext) -> Result<String, TemplateError> {
    let (name, format) = match token.split_once(':') {
        Some((name, format)) => (name, Some(format)),
        None => (token, None),
    };
    match (name, format) {
        ("name", None) => Ok(ctx.stem.clone()),
        ("ext", None) => Ok(ctx.ext.clone().unwrap_or_default()),
        ("date", f) => format_date(&ctx.now, f.unwrap_or(DEFAULT_DATE_FORMAT)),
        ("modified", f) => format_date(&ctx.modified, f.unwrap_or(DEFAULT_DATE_FORMAT)),
        _ => Err(TemplateError::UnknownToken(token.to_string())),
    }
}

fn format_date(date: &DateTime<Local>, format: &str) -> Result<String, TemplateError> {
    // Checked first: formatting with an invalid specifier panics inside `to_string()`.
    let items: Vec<Item<'_>> = StrftimeItems::new(format).collect();
    if format.is_empty() || items.iter().any(|i| matches!(i, Item::Error)) {
        return Err(TemplateError::InvalidFormat(format.to_string()));
    }
    Ok(date.format_with_items(items.into_iter()).to_string())
}
