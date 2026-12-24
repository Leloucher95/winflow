//! SQLite store: rules and run history (spec §5.3). The database is the source of truth shared
//! by the UI and the agent; each process opens its own connection (WAL mode).

mod backup;
mod jobs;
mod migrations;
mod rules;
mod runs;

pub use jobs::{Arrival, Enqueued, Job, JobEnd, JobRow, JobState, MAX_ATTEMPTS};
pub use runs::{LastRun, RunRow, MAX_RUNS};

use rusqlite::Connection;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// Version of the `definition` JSON format written by this build (spec §14.3).
pub const DEFINITION_SCHEMA_VERSION: u32 = 3;

/// Owns one SQLite connection. `Send`, not `Sync`: share it behind a `Mutex`.
pub struct Store {
    conn: Connection,
}

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    /// Validation messages (spec §5.2), shown as is.
    Invalid(Vec<String>),
    NotFound(i64),
    /// Skipped runs are never recorded (spec §6.1-7).
    SkippedRun,
    /// A rule written by a newer Winflow; never read with the wrong format.
    UnsupportedSchema(u32),
    /// The copy made before the first rule in a new format failed: nothing was saved.
    Backup(String),
    /// A worker write touched no row: the job is not `running`, or another owner holds it.
    LostJob(i64),
    /// « Réessayer » refused: an active job already exists for this file.
    AlreadyQueued,
    /// « Réessayer » refused: the job is absent, or neither `failed` nor `dead`.
    NotRetryable(i64),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "Erreur de base de données : {e}"),
            StoreError::Json(e) => write!(f, "Règle illisible : {e}"),
            StoreError::Invalid(errors) => write!(f, "{}", errors.join("\n")),
            StoreError::NotFound(id) => write!(f, "Règle introuvable (n° {id})."),
            StoreError::SkippedRun => write!(f, "Une exécution ignorée n'est pas enregistrée."),
            StoreError::UnsupportedSchema(v) => write!(
                f,
                "Cette règle a été créée par une version plus récente de Winflow (format {v})."
            ),
            StoreError::Backup(e) => write!(f, "Copie de sauvegarde impossible : {e}"),
            StoreError::AlreadyQueued => write!(f, "Ce fichier est déjà en file d'attente."),
            StoreError::NotRetryable(_) => write!(f, "Ce travail ne peut pas être relancé."),
            StoreError::LostJob(id) => write!(
                f,
                "Travail introuvable ou repris par une autre instance (n° {id})."
            ),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<serde_json::Error> for StoreError {
    fn from(e: serde_json::Error) -> Self {
        StoreError::Json(e)
    }
}

impl Store {
    /// The parent directory must exist (the agent and the UI create the data directory).
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Store, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store, StoreError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::migrate(&conn)?;
        Ok(Store { conn })
    }
}

/// `WINFLOW_DATA_DIR` when set, else `%APPDATA%\Winflow` (or the platform equivalent).
pub fn data_dir_from(env: Option<OsString>) -> PathBuf {
    match env {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Winflow"),
    }
}

pub fn data_dir() -> PathBuf {
    data_dir_from(std::env::var_os("WINFLOW_DATA_DIR"))
}

pub fn default_db_path() -> PathBuf {
    data_dir().join("winflow.db")
}
