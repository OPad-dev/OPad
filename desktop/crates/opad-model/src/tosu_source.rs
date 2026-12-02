//! Which tosu the daemon runs, as it tells the app (the daemon is the one
//! that runs it, so the app shows its answer rather than guessing)

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Where the tosu the daemon runs was found, in the order it looks
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TosuOrigin {
    /// The file picked in the app's Settings
    Custom,
    /// `$OPAD_TOSU_PATH` in the daemon's environment
    Environment,
    /// `~/.local/opt/tosu`
    HomeInstall,
    /// `tosu` on the daemon's `$PATH`
    OnPath,
    /// The copy that comes with OPad
    Bundled,
}

/// The daemon's answer to `GetTosuSource` and `SetTosuPath`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TosuSource {
    /// The tosu picked in Settings, kept even while that file is missing
    pub custom: Option<PathBuf>,
    /// The tosu the daemon starts, and where it was found; `None` when there
    /// is none at all
    pub binary: Option<(PathBuf, TosuOrigin)>,
}
