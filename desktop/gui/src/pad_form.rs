//! The pad's settings as Keys and Screen edit them: one draft
//! `DeviceConfig`, measured against the pad's own (D4-32)

use crate::*;
use opad_model::char_to_hid_usage;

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

impl App {
    /// The pad's settings as the Keys and Screen pages have them now: what
    /// Save to pad sends, and what "unsaved changes" is measured against
    pub(crate) fn form_config(&self) -> DeviceConfig {
        // The Hall Effect settings are the Keys page's own draft
        let mut config = DeviceConfig {
            key1_he: self.config.key1_he,
            key2_he: self.config.key2_he,
            key3_he: self.config.key3_he,
            ..self.form.draft.clone()
        };
        keys::apply_edit(self, &mut config);
        config
    }

    /// Keys or Screen hold a pad setting that Save to pad has not sent yet
    pub(crate) fn pad_dirty(&self) -> bool {
        self.device_connected && self.form.loaded && self.form_config() != self.config
    }

    /// Back to what the pad has
    pub(crate) fn revert_pad_form(&mut self) {
        self.form.adopt(&self.config);
        let _ = keys::update(self, keys::KeysMessage::Revert);
        self.form.stop_capture();
    }

    /// The pad's settings from a status poll. The pages follow them when the
    /// pad connects and when they change elsewhere (opadctl, a backup), but
    /// never over edits not saved yet: those stay until Save to pad or Revert.
    /// A pad that comes back (a replug, a daemon restart) is the same pad when
    /// its id is: edits not saved to it stay; another pad brings its own.
    pub(crate) fn adopt_status_config(
        &mut self,
        connected: bool,
        pad: Option<String>,
        config: DeviceConfig,
    ) {
        if !connected {
            self.keys.stop_live();
            // What the edits are measured against stays until a pad answers
            if !self.form.loaded {
                self.config = config;
            }
            return;
        }
        if self.form.loaded && pad != self.form.pad {
            self.config = config.clone();
            self.form.pad = pad.clone();
            self.revert_pad_form();
        }
        // Against the settings the pad had until now
        let unsaved = self.pad_dirty();
        if !self.form.loaded || (self.config != config && !unsaved) {
            self.form.loaded = true;
            self.form.pad = pad;
            self.form.adopt(&config);
        } else if self.config != config {
            // The edits stay; every setting not edited follows the pad
            self.form.rebase(&self.config, &config);
        }
        self.keys.adopt(&config, keys::key_count(self));
        self.config = config;
    }
}

impl App {
    /// The Keys and Screen settings: edits to the draft, capture, pin detection, Save and Revert
    pub(crate) fn update_pad_form(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::CaptureKey(key) => {
                if self.device_connected && (1..=3).contains(&key) {
                    self.form.capturing = Some(key);
                    self.form.capture_hint = None;
                }
            }
            Message::CancelCapture => self.form.stop_capture(),
            Message::CaptureKeyPressed(key) => {
                let Some(which) = self.form.capturing else {
                    return Task::none();
                };
                match captured_letter(&key) {
                    Captured::Letter(letter) => {
                        self.form.set_letter(which, &letter);
                        self.form.stop_capture();
                    }
                    Captured::Cancel => self.form.stop_capture(),
                    Captured::Refused => {
                        self.form.capture_hint = Some("Pick a letter key (A to Z).");
                    }
                }
            }
            Message::ClearKey3 => {
                if self.device_connected {
                    self.form.draft.key3_hid_usage = 0;
                }
            }
            Message::GameKey(key, on) => {
                if self.device_connected {
                    self.form.set_game_key(key, on);
                }
            }
            Message::Key1Pin(pin) => {
                if self.device_connected {
                    self.form.draft.key1_gpio = pin.gpio;
                }
            }
            Message::Key2Pin(pin) => {
                if self.device_connected {
                    self.form.draft.key2_gpio = pin.gpio;
                }
            }
            Message::Swipe(dir, choice) => {
                if self.device_connected {
                    let draft = &mut self.form.draft;
                    draft.set_swipe(dir, draft.swipe(dir).chosen(choice));
                }
            }
            Message::SwipeKey(dir, key) => {
                if self.device_connected {
                    let draft = &mut self.form.draft;
                    let mut s = draft.swipe(dir);
                    s.key = key.0;
                    s.modifiers = 0;
                    draft.set_swipe(dir, s);
                }
            }
            Message::ResultAnimation(trigger, choice) => {
                self.form.draft.result_animations.set(trigger, choice.0);
            }
            Message::PreviewAnimation(trigger) => {
                let request = IpcRequest::PlayAnimation {
                    animation: self.form.draft.result_animations.get(trigger),
                    grade: trigger.label().to_string(),
                };
                return act(Action::PreviewAnimation, request);
            }
            Message::Debounce(v) => {
                if self.device_connected {
                    self.form.draft.debounce_us = v;
                }
            }
            Message::Brightness(v) => {
                if self.device_connected {
                    self.form.draft.brightness = v;
                }
            }
            Message::SleepSeconds(v) => {
                if self.device_connected {
                    self.form.draft.display_sleep_seconds = v;
                }
            }
            Message::SleepNever(never) => {
                if self.device_connected {
                    self.form.set_sleep_never(never, &self.config);
                }
            }
            Message::GameplayDisplayHz(v) => {
                if self.device_connected {
                    self.form.draft.gameplay_display_hz = v;
                }
            }
            Message::StartDetectPin(key_id) => {
                if !self.device_connected {
                    return Task::none();
                }
                self.form.detecting_pin = Some(key_id);
                let exclude = if key_id == 1 {
                    self.form.draft.key2_gpio
                } else {
                    self.form.draft.key1_gpio
                };
                return Task::perform(
                    ipc::request(IpcRequest::DetectPin {
                        key_id,
                        timeout_ms: 10000,
                        exclude_gpio: exclude,
                    }),
                    Message::PinDetected,
                );
            }
            Message::PinDetected(res) => {
                self.form.detecting_pin = None;
                match res {
                    Ok(IpcResponse::PinDetected {
                        key_id,
                        gpio,
                        success: true,
                    }) => {
                        if key_id == 1 {
                            self.form.draft.key1_gpio = gpio;
                        } else if key_id == 2 {
                            self.form.draft.key2_gpio = gpio;
                        }
                        self.notify(
                            Tone::Good,
                            format!("Key {key_id} is on GPIO{gpio}. Save to pad to keep it."),
                        );
                    }
                    Ok(IpcResponse::PinDetected { key_id, .. }) => {
                        self.notify(
                            Tone::Bad,
                            format!("No press was seen for Key {key_id}. Try again and press its switch."),
                        );
                    }
                    Ok(IpcResponse::Error(e)) | Err(e) => {
                        self.fail("The pin could not be detected. Try again.", e);
                    }
                    _ => {}
                }
            }
            Message::CancelDetectPin => {
                self.form.detecting_pin = None;
            }
            Message::SavePad => {
                if !self.device_connected || self.form.sent.is_some() || !self.pad_dirty() {
                    return Task::none();
                }
                keys::begin_save(self);
                let config = self.form_config();
                self.form.sent = Some(config.clone());
                return act(Action::SavePad, IpcRequest::UpdateConfig(config));
            }
            Message::RevertPad => self.revert_pad_form(),
            _ => {}
        }
        Task::none()
    }
}

/// What a key pressed while a binding waits for its letter means
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Captured {
    /// A to Z, upper case
    Letter(String),
    /// Escape: keep the binding as it was
    Cancel,
    Refused,
}

/// Bindings are letters only (docs/specs/app-ux-decisions.md §2): osu! binds
/// its keys to letters, and a pad key sending Enter or F4 by mistake is hard
/// to undo without a second keyboard.
pub(crate) fn captured_letter(key: &iced::keyboard::Key) -> Captured {
    use iced::keyboard::{key::Named, Key};
    match key {
        Key::Named(Named::Escape) => Captured::Cancel,
        Key::Character(c) => {
            let mut chars = c.chars();
            match (chars.next(), chars.next()) {
                (Some(l), None) if l.is_ascii_alphabetic() => {
                    Captured::Letter(l.to_ascii_uppercase().to_string())
                }
                _ => Captured::Refused,
            }
        }
        _ => Captured::Refused,
    }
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
