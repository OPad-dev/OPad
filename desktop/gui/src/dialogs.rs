//! The one dialog the window can show at a time (D4-10, D4-31)

use crate::Target;
use opad_ipc::CurrentBackupState;
use opad_model::JsonBackup;

/// What waits on the answer to "Save your changes?"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    To(Target),
    Quit,
}

#[derive(Debug, Clone)]
pub struct ImportModalState {
    pub current: Option<CurrentBackupState>,
    pub incoming: JsonBackup,
    pub device_id_matches: bool,
    pub is_counter_rollback: bool,
    pub warnings: Vec<String>,
    pub rollback_confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    RestoreDeviceFromPc,
    ImportPcFromDevice,
}

#[derive(Debug, Clone)]
pub enum FirmwareModalState {
    Consent {
        consent_text: String,
        from_version: String,
        to_version: String,
    },
    Flashing {
        from_version: String,
        to_version: String,
    },
    Success {
        from: String,
        to: String,
        firmware_version: String,
        running_partition: Option<String>,
    },
    Failed {
        error: String,
    },
}

/// A dialog over the page. There is one slot, so two can never be up at
/// once and one can never hide behind another.
#[derive(Debug, Clone)]
pub enum Modal {
    /// "Save your changes?" before leaving Keys or Screen, or quitting
    Leave(Leave),
    /// Reset the lifetime counters; what has been typed to confirm
    Reset(String),
    Import(Box<ImportModalState>),
    Recovery(RecoveryAction),
    Firmware(FirmwareModalState),
}

impl Modal {
    /// Whether `next` may take the place of this dialog. A question the
    /// person asks for (a prompt, a late answer) waits for the slot to be
    /// free; "Save your changes?" answers a quit or a page change and covers
    /// a plain question, but never a firmware update under way or its result.
    fn yields_to(&self, next: &Modal) -> bool {
        match (self, next) {
            (Modal::Firmware(FirmwareModalState::Consent { .. }), Modal::Leave(_)) => true,
            (Modal::Firmware(_), _) => false,
            (_, Modal::Leave(_)) => true,
            _ => false,
        }
    }
}

/// Put `next` in the dialog slot if it is free or `next` may cover what is
/// there. `false`: the slot is unchanged and `next` was dropped.
pub fn open(slot: &mut Option<Modal>, next: Modal) -> bool {
    if slot.as_ref().is_some_and(|open| !open.yields_to(&next)) {
        return false;
    }
    *slot = Some(next);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flashing() -> Modal {
        Modal::Firmware(FirmwareModalState::Flashing {
            from_version: "1".into(),
            to_version: "2".into(),
        })
    }

    #[test]
    fn a_free_slot_takes_any_dialog() {
        let mut slot = None;
        assert!(open(&mut slot, Modal::Reset(String::new())));
        assert!(matches!(slot, Some(Modal::Reset(_))));
    }

    #[test]
    fn a_question_waits_for_the_one_on_screen() {
        let mut slot = Some(Modal::Recovery(RecoveryAction::ImportPcFromDevice));
        assert!(!open(&mut slot, Modal::Reset(String::new())));
        assert!(matches!(slot, Some(Modal::Recovery(_))));
    }

    #[test]
    fn nothing_covers_a_firmware_update_or_its_result() {
        for next in [Modal::Leave(Leave::Quit), Modal::Reset(String::new())] {
            let mut slot = Some(flashing());
            assert!(!open(&mut slot, next));
            assert!(matches!(
                slot,
                Some(Modal::Firmware(FirmwareModalState::Flashing { .. }))
            ));
        }
        let mut slot = Some(Modal::Firmware(FirmwareModalState::Failed {
            error: "x".into(),
        }));
        assert!(!open(&mut slot, Modal::Leave(Leave::Quit)));
    }

    #[test]
    fn save_your_changes_covers_a_plain_question() {
        let mut slot = Some(Modal::Reset("RES".into()));
        assert!(open(&mut slot, Modal::Leave(Leave::Quit)));
        assert!(matches!(slot, Some(Modal::Leave(Leave::Quit))));
        let mut slot = Some(Modal::Firmware(FirmwareModalState::Consent {
            consent_text: String::new(),
            from_version: "1".into(),
            to_version: "2".into(),
        }));
        assert!(open(&mut slot, Modal::Leave(Leave::Quit)));
    }
}
