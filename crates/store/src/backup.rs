//! The copy made before the first rule is written in format 2: v0.3 cannot read a database holding one.

use crate::{Store, StoreError};
use std::fs;
use std::io;
use std::path::Path;

/// Beside the database.
const COPY: &str = "winflow-avant-0.4.db";

impl Store {
    /// Copies the database once, while it still holds a rule in format 1. A failure refuses the save.
    pub(crate) fn backup_before_format_2(&self) -> Result<(), StoreError> {
        let Some(db) = self.conn.path().filter(|p| !p.is_empty()) else {
            return Ok(()); // in memory
        };
        let copy = Path::new(db).with_file_name(COPY);
        if copy.exists() {
            return Ok(());
        }
        let old: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM rules WHERE json_valid(definition)
             AND COALESCE(json_extract(definition, '$.schemaVersion'), 1) = 1)",
            [],
            |r| r.get(0),
        )?;
        if !old {
            return Ok(());
        }
        // Under its final name only once complete.
        let partial = copy.with_extension("db.tmp");
        match fs::remove_file(&partial) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(StoreError::Backup(e.to_string()))
            }
            _ => {}
        }
        self.conn
            .execute("VACUUM INTO ?1", [partial.to_string_lossy()])
            .map_err(|e| StoreError::Backup(e.to_string()))?;
        fs::rename(&partial, &copy).map_err(|e| StoreError::Backup(e.to_string()))
    }
}
