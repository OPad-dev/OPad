use std::collections::HashSet;

use opad_model::CounterState;

use crate::runtime::pc_is_ahead;

/// The four cases in the §W3-3 table
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    /// This install has no identity, so it claims nothing and prompts about
    /// nothing (§W3-1, degraded storage)
    NoIdentity,
    /// All-zero or absent: claim it silently
    Unclaimed,
    Ours,
    /// A different install: prompt, and block counter sync until answered
    Someone,
}

/// What this PC has on record for the pad that connected
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PadRecord {
    /// This PC has seen the pad before
    Known,
    /// The first pad this PC ever sees: registered with the counters it brought
    First,
    /// A blank pad, and this PC holds presses for another: the user is asked
    /// whether it replaces `previous`
    Replacement { previous: String },
    /// Another pad, registered beside the ones already known
    New,
}

/// What the daemon knows when a pad's HelloAck has arrived
#[derive(Debug, Clone, Copy)]
pub struct ConnectFacts<'a> {
    pub device_id: &'a str,
    /// The counters the pad reported in this HelloAck
    pub pad_counters: &'a CounterState,
    /// This PC's counters for the pad it last saw
    pub pc_counters: Option<&'a CounterState>,
    pub known_devices: &'a HashSet<String>,
    pub has_initial_db_entry: bool,
    /// This install's identity (§W3-1)
    pub install_id: Option<&'a str>,
    /// The owner the pad reported, empty when it reported none
    pub owner: &'a [u8],
}

/// What a connecting pad is to this install. It decides and changes nothing:
/// the controller acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectDecision {
    /// A pad we have counters for, reporting a factory-fresh NVS: its flash
    /// was erased
    pub nvs_wiped: bool,
    pub ownership: Ownership,
    pub record: PadRecord,
}

fn ownership_of(install_id: Option<&str>, owner_id: &[u8]) -> Ownership {
    if install_id.is_none() {
        // No identity to compare against and none to write. Behave exactly
        // as before this feature existed rather than prompting about
        // something the user cannot resolve.
        return Ownership::NoIdentity;
    }
    if crate::identity::is_unclaimed(owner_id) {
        return Ownership::Unclaimed;
    }
    if crate::identity::owns(install_id, owner_id) {
        return Ownership::Ours;
    }
    Ownership::Someone
}

pub fn classify_connect(facts: &ConnectFacts) -> ConnectDecision {
    let c = facts.pad_counters;
    let is_known = facts.known_devices.contains(facts.device_id);
    let nvs_wiped = is_known
        && c.counter_generation <= 1
        && c.lifetime_key1 == 0
        && c.lifetime_key2 == 0
        && facts.pc_counters.is_some_and(|pc| {
            pc.device_id == facts.device_id && (pc.lifetime_key1 > 0 || pc.lifetime_key2 > 0)
        });

    let record = if is_known {
        PadRecord::Known
    } else if facts.known_devices.is_empty() && !facts.has_initial_db_entry {
        PadRecord::First
    } else if c.counter_generation <= 1
        && c.lifetime_key1 < 1000
        && c.lifetime_key2 < 1000
        // Restoring only makes sense if it gives back presses
        && pc_is_ahead(facts.pc_counters, c)
    {
        // The pad whose counters were just compared: the
        // latest one this PC saw, not any known pad (D2-03)
        let previous = facts
            .pc_counters
            .map(|c| c.device_id.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| "previous".to_string());
        PadRecord::Replacement { previous }
    } else {
        PadRecord::New
    };

    ConnectDecision {
        nvs_wiped,
        ownership: ownership_of(facts.install_id, facts.owner),
        record,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTALL: &str = "8b7e2f4a-5c1d-4e9a-b3f6-0d2c7a1e9b54";

    fn counters(device_id: &str, generation: u32, key1: u64, key2: u64) -> CounterState {
        CounterState {
            device_id: device_id.to_string(),
            counter_generation: generation,
            lifetime_key1: key1,
            lifetime_key2: key2,
            ..Default::default()
        }
    }

    fn known(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    /// Pad "PAD-A" connecting to an install with an identity, unclaimed
    fn facts<'a>(
        pad_counters: &'a CounterState,
        pc_counters: Option<&'a CounterState>,
        known_devices: &'a HashSet<String>,
    ) -> ConnectFacts<'a> {
        ConnectFacts {
            device_id: "PAD-A",
            pad_counters,
            pc_counters,
            known_devices,
            has_initial_db_entry: !known_devices.is_empty(),
            install_id: Some(INSTALL),
            owner: &[],
        }
    }

    #[test]
    fn a_known_pad_with_its_counters_is_just_known() {
        let pad = counters("PAD-A", 3, 500, 400);
        let pc = counters("PAD-A", 3, 450, 400);
        let devices = known(&["PAD-A"]);
        let decision = classify_connect(&facts(&pad, Some(&pc), &devices));
        assert_eq!(decision.record, PadRecord::Known);
        assert!(!decision.nvs_wiped);
    }

    #[test]
    fn a_known_pad_that_came_back_blank_had_its_nvs_erased() {
        let blank = counters("PAD-A", 1, 0, 0);
        let pc = counters("PAD-A", 4, 900, 800);
        let devices = known(&["PAD-A"]);
        let decision = classify_connect(&facts(&blank, Some(&pc), &devices));
        assert!(decision.nvs_wiped);
        assert_eq!(decision.record, PadRecord::Known);

        // Blank, but this PC never counted anything for it: nothing to restore
        let pc_empty = counters("PAD-A", 1, 0, 0);
        assert!(!classify_connect(&facts(&blank, Some(&pc_empty), &devices)).nvs_wiped);
        // This PC's counters are another pad's
        let pc_other = counters("PAD-B", 4, 900, 800);
        let both = known(&["PAD-A", "PAD-B"]);
        assert!(!classify_connect(&facts(&blank, Some(&pc_other), &both)).nvs_wiped);
        // It has presses of its own
        let used = counters("PAD-A", 1, 1, 0);
        assert!(!classify_connect(&facts(&used, Some(&pc), &devices)).nvs_wiped);
        // A pad this PC does not know is never "wiped"
        assert!(!classify_connect(&facts(&blank, Some(&pc), &known(&["PAD-B"]))).nvs_wiped);
    }

    #[test]
    fn the_first_pad_an_install_sees_is_registered_without_a_question() {
        let pad = counters("PAD-A", 1, 0, 0);
        let none = known(&[]);
        let decision = classify_connect(&facts(&pad, None, &none));
        assert_eq!(decision.record, PadRecord::First);

        // The database already had an entry at startup: not the first
        let mut with_entry = facts(&pad, None, &none);
        with_entry.has_initial_db_entry = true;
        assert_eq!(classify_connect(&with_entry).record, PadRecord::New);
    }

    #[test]
    fn a_blank_unknown_pad_asks_to_replace_the_pad_this_pc_has_presses_for() {
        let blank = counters("PAD-A", 1, 0, 0);
        let pc = counters("PAD-B", 5, 12_000, 11_000);
        let devices = known(&["PAD-B"]);
        assert_eq!(
            classify_connect(&facts(&blank, Some(&pc), &devices)).record,
            PadRecord::Replacement {
                previous: "PAD-B".to_string()
            }
        );
        // This PC's counters name no pad
        let unnamed = counters("", 5, 12_000, 11_000);
        assert_eq!(
            classify_connect(&facts(&blank, Some(&unnamed), &devices)).record,
            PadRecord::Replacement {
                previous: "previous".to_string()
            }
        );
    }

    #[test]
    fn an_unknown_pad_that_is_not_blank_or_not_behind_is_a_new_pad() {
        let pc = counters("PAD-B", 5, 12_000, 11_000);
        let devices = known(&["PAD-B"]);
        // A pad with a history of its own (generation, or 1000 presses on a key)
        for used in [
            counters("PAD-A", 2, 0, 0),
            counters("PAD-A", 1, 1000, 0),
            counters("PAD-A", 1, 0, 1000),
        ] {
            assert_eq!(
                classify_connect(&facts(&used, Some(&pc), &devices)).record,
                PadRecord::New,
                "{used:?}"
            );
        }
        // Blank, but restoring would give no presses back
        let blank = counters("PAD-A", 1, 0, 0);
        let pc_empty = counters("PAD-B", 5, 0, 0);
        assert_eq!(
            classify_connect(&facts(&blank, Some(&pc_empty), &devices)).record,
            PadRecord::New
        );
        assert_eq!(
            classify_connect(&facts(&blank, None, &devices)).record,
            PadRecord::New
        );
    }

    #[test]
    fn ownership_follows_the_owner_the_pad_reports() {
        let pad = counters("PAD-A", 3, 500, 400);
        let devices = known(&["PAD-A"]);
        let ours = crate::identity::parse_owner_id(INSTALL).expect("a UUID");
        let theirs = [0x5a; 16];
        let ownership = |install_id: Option<&'static str>, owner: &[u8]| {
            let mut f = facts(&pad, None, &devices);
            f.install_id = install_id;
            f.owner = owner;
            classify_connect(&f).ownership
        };
        assert_eq!(ownership(Some(INSTALL), &[]), Ownership::Unclaimed);
        assert_eq!(ownership(Some(INSTALL), &[0; 16]), Ownership::Unclaimed);
        assert_eq!(ownership(Some(INSTALL), &ours), Ownership::Ours);
        assert_eq!(ownership(Some(INSTALL), &theirs), Ownership::Someone);
        // Without an identity nothing is claimed and nothing is asked
        assert_eq!(ownership(None, &theirs), Ownership::NoIdentity);
        assert_eq!(ownership(None, &[]), Ownership::NoIdentity);
    }
}
