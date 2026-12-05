//! PowerShell script contract. Implementations live in `winflow-platform`.

use std::path::Path;
use std::time::Duration;

pub const ERR_SCRIPT_UNAVAILABLE: &str = "Exécution de script indisponible.";
pub const ERR_SCRIPT_INTERRUPTED: &str =
    "Le script a été interrompu par l'arrêt de l'agent : vérifiez son effet avant de réessayer.";

pub trait ScriptRunner: Send + Sync {
    /// Runs `script` (`file`: the file the rule works on, if any) and waits at most `timeout`.
    /// `Err` carries the final user-facing message.
    fn run(
        &self,
        script: &str,
        file: Option<&Path>,
        rule_name: &str,
        timeout: Duration,
    ) -> Result<(), String>;
}
