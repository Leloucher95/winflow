//! Rules table. `definition` holds `{schemaVersion, trigger, flow}`. Format 2 (v0.4) is read as it is: its
//! trigger had a single folder. Format 1 (v0.3: `{trigger, matchMode,
//! conditions, actions}`) is converted when read, and rewritten only when its rule is saved.

use crate::{Store, StoreError, DEFINITION_SCHEMA_VERSION};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use winflow_core::{Action, Condition, Flow, MatchMode, Rule, RuleV1, Trigger};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Definition {
    schema_version: u32,
    trigger: Trigger,
    flow: Flow,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefinitionV1 {
    trigger: Trigger,
    match_mode: MatchMode,
    conditions: Vec<Condition>,
    actions: Vec<Action>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionProbe {
    schema_version: Option<u32>,
}

fn encode(rule: &Rule) -> Result<String, StoreError> {
    Ok(serde_json::to_string(&Definition {
        schema_version: DEFINITION_SCHEMA_VERSION,
        trigger: rule.trigger.clone(),
        flow: rule.flow.clone(),
    })?)
}

fn decode(id: i64, name: String, enabled: bool, definition: &str) -> Result<Rule, StoreError> {
    let version = serde_json::from_str::<VersionProbe>(definition)?
        .schema_version
        .unwrap_or(1);
    if version > DEFINITION_SCHEMA_VERSION {
        return Err(StoreError::UnsupportedSchema(version));
    }
    let (trigger, flow) = if version == 1 {
        let d: DefinitionV1 = serde_json::from_str(definition)?;
        let flow = RuleV1::into_flow(&d.trigger, d.match_mode, d.conditions, d.actions);
        (d.trigger, flow)
    } else {
        let d: Definition = serde_json::from_str(definition)?;
        (d.trigger, d.flow)
    };
    Ok(Rule {
        id: Some(id),
        name,
        enabled,
        trigger,
        flow,
    })
}

type RawRule = (i64, String, bool, String);

fn raw(row: &Row) -> rusqlite::Result<RawRule> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Store {
    pub fn list_rules(&self) -> Result<Vec<Rule>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, enabled, definition FROM rules ORDER BY id")?;
        let rows = stmt.query_map([], raw)?.collect::<Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(|(id, name, enabled, def)| decode(id, name, enabled, &def))
            .collect()
    }

    pub fn get_rule(&self, id: i64) -> Result<Option<Rule>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT id, name, enabled, definition FROM rules WHERE id = ?1",
                [id],
                raw,
            )
            .optional()?;
        row.map(|(id, name, enabled, def)| decode(id, name, enabled, &def))
            .transpose()
    }

    /// Normalizes, validates, then inserts (no id) or updates (id). Returns the stored rule.
    pub fn save_rule(&self, rule: &Rule) -> Result<Rule, StoreError> {
        let mut rule = rule.clone().normalized();
        rule.validate().map_err(StoreError::Invalid)?;
        self.backup_before_new_format()?;
        let definition = encode(&rule)?;
        let now = now();
        match rule.id {
            Some(id) => {
                let changed = self.conn.execute(
                    "UPDATE rules SET name = ?1, enabled = ?2, definition = ?3, updated_at = ?4 WHERE id = ?5",
                    params![rule.name, rule.enabled, definition, now, id],
                )?;
                if changed == 0 {
                    return Err(StoreError::NotFound(id));
                }
            }
            None => {
                self.conn.execute(
                    "INSERT INTO rules (name, enabled, definition, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![rule.name, rule.enabled, definition, now],
                )?;
                rule.id = Some(self.conn.last_insert_rowid());
            }
        }
        Ok(rule)
    }

    /// History rows keep their copy of the rule name (`rule_id` becomes NULL). The scheduler's state goes too:
    /// ids are reused, and a new rule must not inherit it.
    pub fn delete_rule(&self, id: i64) -> Result<(), StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let changed = tx.execute("DELETE FROM rules WHERE id = ?1", [id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }
        tx.execute(
            "DELETE FROM agent_state WHERE key = 'schedule:' || ?1",
            [id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_enabled(&self, id: i64, enabled: bool) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE rules SET enabled = ?1, updated_at = ?2 WHERE id = ?3",
            params![enabled, now(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(id));
        }
        Ok(())
    }
}
