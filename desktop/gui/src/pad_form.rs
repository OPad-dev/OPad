//! The pad's settings as Keys and Screen edit them: one draft
//! `DeviceConfig`, measured against the pad's own (D4-32)

use opad_model::{char_to_hid_usage, DeviceConfig};

#[derive(Debug, Default)]
pub struct PadForm {
    /// What Save to pad sends, except the Hall Effect settings, which
    /// `keys::KeysState` edits (`App::form_config`)
    pub draft: DeviceConfig,
    /// A pad's settings were adopted at least once
    pub loaded: bool,
    /// The pad whose settings the draft holds. The same pad coming back (a
    /// replug, a daemon restart) keeps edits not saved yet.
    pub pad: Option<String>,
    /// What Save to pad sent, until the pad answers
    pub sent: Option<DeviceConfig>,
    /// The key (1-3) whose binding waits for a letter to be pressed
    pub capturing: Option<u8>,
    /// What the last key pressed while capturing was refused for
    pub capture_hint: Option<&'static str>,
    /// The key whose pin the pad is looking for
    pub detecting_pin: Option<u32>,
}

impl PadForm {
    /// Every setting as `config` has it
    pub fn adopt(&mut self, config: &DeviceConfig) {
        self.draft = config.clone();
    }

    /// The pad's settings changed from `base` to `next` while the draft has
    /// edits: the edits stay, and every setting not edited follows the pad
    pub fn rebase(&mut self, base: &DeviceConfig, next: &DeviceConfig) {
        self.draft = rebased(&self.draft, base, next);
    }

    /// The letter key `key` (1-3) sends, as its tile shows it; "" for a
    /// Key 3 that sends nothing
    pub fn letter(&self, key: u8) -> String {
        match key {
            1 => self.draft.key1_char(),
            2 => self.draft.key2_char(),
            _ if self.draft.key3_hid_usage == 0 => String::new(),
            _ => self.draft.key3_char(),
        }
    }

    /// Key `key` (1-3) sends `letter` (A-Z); anything else changes nothing
    pub fn set_letter(&mut self, key: u8, letter: &str) {
        let one_letter = letter.len() == 1 && letter.bytes().all(|b| b.is_ascii_alphabetic());
        let Some(usage) = char_to_hid_usage(letter).filter(|_| one_letter) else {
            return;
        };
        match key {
            1 => self.draft.key1_hid_usage = usage,
            2 => self.draft.key2_hid_usage = usage,
            _ => self.draft.key3_hid_usage = usage,
        }
    }

    /// Count key `key` (1-3) toward totals and the tap rate, or not. One or
    /// two keys count: osu!standard plays with two, never three.
    pub fn set_game_key(&mut self, key: u8, on: bool) {
        if !(1..=3).contains(&key) {
            return;
        }
        let bit = 1u32 << (key - 1);
        let game_keys = self.draft.game_keys;
        let next = if on {
            game_keys | bit
        } else {
            game_keys & !bit
        };
        if next != 0 && next.count_ones() <= 2 {
            self.draft.game_keys = next;
        }
    }

    /// The screen never sleeps, or sleeps again after what the pad had
    /// (`saved`) when the slider can show it
    pub fn set_sleep_never(&mut self, never: bool, saved: &DeviceConfig) {
        self.draft.display_sleep_seconds = if never {
            opad_model::DISPLAY_SLEEP_NEVER
        } else if crate::screen::SLEEP_SLIDER.contains(&saved.display_sleep_seconds) {
            saved.display_sleep_seconds
        } else {
            DeviceConfig::default().display_sleep_seconds
        };
    }

    /// No letter is being waited for
    pub fn stop_capture(&mut self) {
        self.capturing = None;
        self.capture_hint = None;
    }
}

/// `draft`, with every field it holds as `base` had it taken from `next`
fn rebased(draft: &DeviceConfig, base: &DeviceConfig, next: &DeviceConfig) -> DeviceConfig {
    // Field by field through serde, so a field added to DeviceConfig is
    // rebased too: no list of fields to keep in step (old review #4)
    let (Ok(d), Ok(b), Ok(mut n)) = (
        serde_json::to_value(draft),
        serde_json::to_value(base),
        serde_json::to_value(next),
    ) else {
        return draft.clone();
    };
    let (Some(d), Some(b), Some(n_fields)) = (d.as_object(), b.as_object(), n.as_object_mut())
    else {
        return draft.clone();
    };
    for (field, value) in d {
        if b.get(field) != Some(value) {
            n_fields.insert(field.clone(), value.clone());
        }
    }
    serde_json::from_value(n).unwrap_or_else(|_| draft.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_stay_and_the_rest_follows_the_pad() {
        let base = DeviceConfig::default();
        let mut form = PadForm::default();
        form.adopt(&base);
        form.draft.brightness = 40;
        let next = DeviceConfig {
            brightness: 90,
            debounce_us: 8000,
            tosu_endpoint: "ws://elsewhere".into(),
            ..base.clone()
        };
        form.rebase(&base, &next);
        assert_eq!(form.draft.brightness, 40, "the edit");
        assert_eq!(form.draft.debounce_us, 8000, "not edited: the pad's");
        assert_eq!(form.draft.tosu_endpoint, "ws://elsewhere");
    }

    #[test]
    fn a_binding_takes_only_a_letter() {
        let mut form = PadForm::default();
        form.set_letter(2, "Q");
        assert_eq!(form.letter(2), "Q");
        form.set_letter(2, "5");
        form.set_letter(2, "");
        assert_eq!(form.letter(2), "Q");
        form.draft.key3_hid_usage = 0;
        assert_eq!(form.letter(3), "", "Key 3 sends nothing");
    }

    #[test]
    fn one_or_two_game_keys_count() {
        let mut form = PadForm::default();
        form.draft.game_keys = 0b011;
        form.set_game_key(3, true);
        assert_eq!(form.draft.game_keys, 0b011, "never three");
        form.set_game_key(1, false);
        form.set_game_key(2, false);
        assert_eq!(form.draft.game_keys, 0b010, "never none");
        form.set_game_key(3, true);
        assert_eq!(form.draft.game_keys, 0b110);
    }

    #[test]
    fn sleeping_again_goes_back_to_what_the_pad_had() {
        let mut form = PadForm::default();
        let saved = DeviceConfig {
            display_sleep_seconds: 300,
            ..DeviceConfig::default()
        };
        form.set_sleep_never(true, &saved);
        assert_eq!(
            form.draft.display_sleep_seconds,
            opad_model::DISPLAY_SLEEP_NEVER
        );
        form.set_sleep_never(false, &saved);
        assert_eq!(form.draft.display_sleep_seconds, 300);
    }
}
