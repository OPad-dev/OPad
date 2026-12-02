//! The tosu picked in the app's Settings (D4-01). The daemon is what runs
//! tosu, so the choice lives here: kept in `<data dir>/tosu_path` (where
//! earlier apps wrote it, so their choice carries over) and handed to the
//! tosu supervisor, which restarts tosu with it.

use opad_ipc::IpcResponse;
use opad_tosu::TosuSupervisor;
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// The answer to `GetTosuSource`: what the supervisor runs with its choice
pub fn source(supervisor: &TosuSupervisor) -> IpcResponse {
    IpcResponse::TosuSource(opad_tosu::tosu_source(supervisor.custom().as_deref()))
}

/// `SetTosuPath`: remembers the choice in `file`, restarts tosu with it and
/// answers with what now runs. A file that is not there is refused.
pub fn set(supervisor: &TosuSupervisor, file: Option<&Path>, path: Option<PathBuf>) -> IpcResponse {
    if let Some(p) = &path {
        if !p.is_file() {
            return IpcResponse::OperationRejected {
                reason: "That tosu file is not there. Pick it again.".to_string(),
            };
        }
    }
    match file {
        Some(file) => {
            if let Err(e) = opad_tosu::save_custom_tosu_path(file, path.as_deref()) {
                // Still used for this run; only the next start forgets it
                warn!("Could not remember the tosu picked in Settings: {e}");
            }
        }
        None => warn!("No data directory: the tosu picked in Settings is kept for this run only"),
    }
    match &path {
        Some(p) => info!("Running the tosu picked in Settings: {}", p.display()),
        None => info!("Running the tosu found the usual way"),
    }
    supervisor.set_custom(path);
    source(supervisor)
}

/// The choice kept from an earlier run, for the supervisor's start
pub fn load() -> Option<PathBuf> {
    opad_tosu::custom_tosu_path_file().and_then(|f| opad_tosu::load_custom_tosu_path(&f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use opad_tosu::TosuOrigin;

    #[test]
    fn a_picked_tosu_is_run_remembered_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tosu_path");
        let mine = dir.path().join("tosu");
        std::fs::write(&mine, b"").unwrap();
        let supervisor = TosuSupervisor::default();

        let IpcResponse::TosuSource(answer) = set(&supervisor, Some(&file), Some(mine.clone()))
        else {
            panic!("not a TosuSource answer");
        };
        assert_eq!(
            supervisor.custom(),
            Some(mine.clone()),
            "the supervisor runs it"
        );
        assert_eq!(opad_tosu::load_custom_tosu_path(&file), Some(mine.clone()));
        assert_eq!(answer.custom, Some(mine.clone()));
        assert_eq!(answer.binary, Some((mine.clone(), TosuOrigin::Custom)));

        // Back to the usual search: forgotten everywhere
        let IpcResponse::TosuSource(answer) = set(&supervisor, Some(&file), None) else {
            panic!("not a TosuSource answer");
        };
        assert_eq!(supervisor.custom(), None);
        assert_eq!(opad_tosu::load_custom_tosu_path(&file), None);
        assert_eq!(answer.custom, None);
        assert_ne!(answer.binary.map(|(_, o)| o), Some(TosuOrigin::Custom));
    }

    #[test]
    fn a_file_that_is_not_there_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tosu_path");
        let supervisor = TosuSupervisor::default();
        let answer = set(&supervisor, Some(&file), Some(dir.path().join("gone")));
        assert!(matches!(answer, IpcResponse::OperationRejected { .. }));
        assert_eq!(supervisor.custom(), None);
        assert!(!file.exists());
    }
}
