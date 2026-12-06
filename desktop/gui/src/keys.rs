//! The Keys page: what each key sends (Bindings), how a Hall Effect key
//! presses (Key feel, with a live cut-away of each switch), which pins
//! hand-wired switches are on (Wiring), and the settings few people touch
//! (Advanced). Every pad has the page; the sections follow what the pad is.
//! Hall Effect travel is a share of the key's calibrated magnetic span, never
//! millimetres (decision record D3), so every value there is a percentage.
//! Nothing here is sent as it is changed: the save bar sends it all
//! (`App::form_config`).

use crate::theme::{self, caption, heading, muted};
use crate::widgets::{help, pad_section, section, with_save_bar};
use crate::{App, Message};
use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::widget::Space;
use iced::widget::{
    button, canvas as canvas_widget, checkbox, column, container, pick_list, row, slider, text,
    toggler,
};
use iced::{
    Alignment, Color, Element, Length, Pixels, Point, Rectangle, Renderer, Size, Task, Theme,
};
use opad_ipc::IpcResponse;
use opad_model::{
    he_effective, he_min_actuation, he_movement, key_pin, DeviceConfig, HeCalibrationStatus,
    HeEffective, HeKeyConfig, HeLiveSample, HeMovement, HeRtMode, HeRules, KeyPin, KEY_PINS,
};

/// One setting of [`HeKeyConfig`], in the pad's 0.1 % units
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Actuation,
    /// Simple mode: press and release sensitivity together
    Sensitivity,
    RtPress,
    RtRelease,
    ReleaseHyst,
    TopReset,
    BottomDeadZone,
}

#[derive(Debug, Clone)]
pub enum KeysMessage {
    /// `true`: each key gets its own settings
    Separate(bool),
    ToggleAdvanced,
    Set(usize, Field, u32),
    RapidTrigger(usize, bool),
    Continuous(usize, bool),
    /// Allow this key below the pad's noise floors
    NoFloor(usize, bool),
    /// Back to the pad's settings (the save bar's Revert)
    Revert,
    /// The feed's answer to its `GetHeLive` watch
    Live(Box<Result<IpcResponse, String>>),
    /// The window is about to redraw: move the drawn stems on
    Frame(iced::time::Instant),
}

#[derive(Debug, Default)]
pub struct KeysState {
    separate: bool,
    advanced: bool,
    /// Edited values, not yet saved. `None` until the pad's are adopted.
    edit: Option<[HeKeyConfig; KEYS]>,
    dirty: bool,
    /// What Save to pad sent and the pad has not answered for yet
    saving: Option<[HeKeyConfig; KEYS]>,
    live: Option<HeLiveSample>,
    /// What the live view draws: each key's reading through a One Euro
    /// filter. Display only; the pad decides presses from raw readings.
    smooth: [OneEuro; KEYS],
    /// Where the stems are drawn: glides towards `smooth` every frame, so
    /// the motion has no steps between the ~50 readings a second
    drawn: [Option<f32>; KEYS],
    /// The filtered reading with jitter suppression: moves only once the
    /// reading leaves a dead zone around it, so a still key stays still
    held: [Option<f32>; KEYS],
    last_frame: Option<iced::time::Instant>,
    live_supported: bool,
}

/// Keys a pad can have (Hall Effect V3 has three); [`key_count`] says how
/// many this one does
const KEYS: usize = 3;

/// Keys the connected pad reads: 2, or 3 with a Hall Effect V3 module
pub fn key_count(app: &App) -> usize {
    app.device_info
        .as_ref()
        .map_or(2, |i| i.key_count as usize)
        .clamp(2, KEYS)
}

fn pad_settings(config: &DeviceConfig) -> [HeKeyConfig; KEYS] {
    [
        config.key1_he.unwrap_or_default(),
        config.key2_he.unwrap_or_default(),
        config.key3_he.unwrap_or_default(),
    ]
}

/// Whether the keys in use have different settings
fn differ(edit: &[HeKeyConfig; KEYS], keys: usize) -> bool {
    edit[..keys].iter().any(|c| *c != edit[0])
}

impl KeysState {
    /// Follow the pad's saved settings unless there are unsaved edits.
    /// `keys` is how many the pad reads: firmware reports key 3's settings
    /// on a two-key pad too, and they must not make it open unlinked (D5-03).
    pub fn adopt(&mut self, config: &DeviceConfig, keys: usize) {
        if self.dirty {
            return;
        }
        let pad = pad_settings(config);
        if self.edit.is_none() {
            self.separate = differ(&pad, keys);
        }
        self.edit = Some(pad);
    }

    /// The answer to Save. Only settings the pad confirmed stop being unsaved:
    /// a refused or lost save keeps them, and Save, on the page. Anything
    /// edited while the save was on its way is still unsaved either way.
    pub fn save_finished(&mut self, saved: bool) {
        if let Some(sent) = self.saving.take() {
            if saved {
                self.dirty = self.edit != Some(sent);
            }
        }
    }

    /// Leaving the page or losing the pad: the next live view starts fresh
    pub fn stop_live(&mut self) {
        self.live = None;
        self.smooth = Default::default();
        self.drawn = [None; KEYS];
        self.held = [None; KEYS];
        self.last_frame = None;
    }

    /// Whether a stem still has to move to reach its reading: the Keys page
    /// asks for display frames only while one does
    pub fn is_animating(&self) -> bool {
        (0..KEYS).any(|k| {
            let target = self.target(k);
            target != self.held[k]
                || match (self.drawn[k], target) {
                    (Some(d), Some(t)) => d != t,
                    (d, t) => d.is_some() != t.is_some(),
                }
        })
    }

    /// Where key `k`'s held value goes with its current reading
    fn target(&self, k: usize) -> Option<f32> {
        match (self.held[k], self.smooth[k].value) {
            (Some(h), Some(v)) => Some(hold(h, v)),
            (_, v) => v,
        }
    }

    /// Ease each drawn stem towards its filtered reading, by real time
    fn advance(&mut self, now: iced::time::Instant) {
        // The first frame after a rest moves as far as one 60 Hz frame does
        let dt = self.last_frame.map_or(1.0 / 60.0, |t| {
            now.saturating_duration_since(t).as_secs_f32()
        });
        self.last_frame = Some(now);
        // Most of the way in ~3 time constants: fast enough to keep up with
        // a press, slow enough to hide the 20 ms steps between readings
        let follow = 1.0 - (-dt / DRAW_TAU_S).exp();
        for k in 0..KEYS {
            self.held[k] = self.target(k);
            self.drawn[k] = match (self.drawn[k], self.held[k]) {
                // Close enough to stop: frames end once every stem is there
                (Some(d), Some(t)) if (t - d).abs() < SETTLED_COUNTS => Some(t),
                (Some(d), Some(t)) => Some(d + (t - d) * follow),
                (_, t) => t,
            };
        }
        if !self.is_animating() {
            // The next frame, maybe much later, starts a glide from rest
            self.last_frame = None;
        }
    }

    fn take_sample(&mut self, sample: Option<HeLiveSample>, now: std::time::Instant) {
        let was_down = self.live.map(|s| [s.key1_down, s.key2_down, s.key3_down]);
        self.live = sample;
        match sample {
            Some(s) => {
                let down = [s.key1_down, s.key2_down, s.key3_down];
                for (k, raw) in [s.key1_raw, s.key2_raw, s.key3_raw].into_iter().enumerate() {
                    if raw == 0 {
                        self.smooth[k] = OneEuro::default();
                    } else if was_down.is_some_and(|d| d[k] != down[k]) {
                        // The pad just pressed or released: show the real depth
                        // at that moment, then smooth on from there
                        self.smooth[k] = OneEuro::at(raw as f32, now);
                        self.held[k] = Some(raw as f32);
                        self.drawn[k] = Some(raw as f32);
                    } else {
                        self.smooth[k].filter(raw as f32, now);
                    }
                }
            }
            // Paused (a map) or gone: start fresh rather than glide from a stale value
            None => self.smooth = Default::default(),
        }
    }
}

/// Time constant of the drawn stem's glide towards the filtered reading
const DRAW_TAU_S: f32 = 0.025;

/// A stem this close to its reading, in raw counts, is drawn on it and stops
/// asking for frames (well under a pixel of the stroke)
const SETTLED_COUNTS: f32 = 0.5;

/// Jitter suppression, in raw counts (~1.3 % of a 450-count stroke): what
/// the One Euro filter lets through at rest stays inside it, so a still key
/// is drawn perfectly still. Smaller movements are not drawn; the pad still
/// sees them.
const HOLD_COUNTS: f32 = 6.0;

/// Move the held value only as far as needed to keep the reading within
/// HOLD_COUNTS of it: no steps, and nothing at all inside the dead zone
fn hold(held: f32, value: f32) -> f32 {
    if value > held + HOLD_COUNTS {
        value - HOLD_COUNTS
    } else if value < held - HOLD_COUNTS {
        value + HOLD_COUNTS
    } else {
        held
    }
}

/// One Euro filter (Casiez, Roussel & Vogel, CHI 2012), as pen tablets use:
/// the cutoff rises with speed, so a still key loses its sensor noise while
/// a fast press is followed with almost no lag. Tuned in raw counts: rest
/// noise is ~5-6 counts sd (decision record, V1.1 bench), a fast press moves
/// ~450 counts in a few tens of ms.
#[derive(Debug, Default, Clone, Copy)]
struct OneEuro {
    value: Option<f32>,
    speed: f32,
    at: Option<std::time::Instant>,
}

impl OneEuro {
    /// Cutoff for a still key, Hz: low, so the noise is averaged away
    const MIN_CUTOFF: f32 = 0.5;
    /// Extra cutoff per count/s of movement
    const BETA: f32 = 0.004;
    /// Cutoff for the speed estimate itself, Hz: low, so noise does not
    /// read as movement and open the filter up
    const SPEED_CUTOFF: f32 = 0.7;

    /// Settled at `x`: no speed, so the next readings are smoothed from here
    fn at(x: f32, now: std::time::Instant) -> Self {
        Self {
            value: Some(x),
            speed: 0.0,
            at: Some(now),
        }
    }

    fn alpha(cutoff: f32, dt: f32) -> f32 {
        let tau = 1.0 / (2.0 * std::f32::consts::PI * cutoff);
        1.0 / (1.0 + tau / dt)
    }

    fn filter(&mut self, x: f32, now: std::time::Instant) -> f32 {
        let (Some(prev), Some(at)) = (self.value, self.at) else {
            self.value = Some(x);
            self.at = Some(now);
            return x;
        };
        let dt = now.duration_since(at).as_secs_f32().max(1e-3);
        let speed = (x - prev) / dt;
        self.speed += Self::alpha(Self::SPEED_CUTOFF, dt) * (speed - self.speed);
        let cutoff = Self::MIN_CUTOFF + Self::BETA * self.speed.abs();
        let v = prev + Self::alpha(cutoff, dt) * (x - prev);
        self.value = Some(v);
        self.at = Some(now);
        v
    }
}

/// The Hall Effect settings as edited, with each press point no lower than
/// the pad would use anyway; `None` while nothing was edited
fn edited(app: &App) -> Option<[HeKeyConfig; KEYS]> {
    if !app.keys.dirty {
        return None;
    }
    let mut edit = app.keys.edit?;
    for (k, c) in edit.iter_mut().enumerate() {
        c.actuation = c.actuation.max(slider_min(app, app.keys.separate, k, c));
    }
    Some(edit)
}

/// Put the edited Hall Effect settings into `config`, which Save to pad
/// sends. Left alone when nothing was edited, so a pad without Hall Effect
/// keys never gets settings for them.
pub fn apply_edit(app: &App, config: &mut DeviceConfig) {
    let Some([k1, k2, k3]) = edited(app) else {
        return;
    };
    config.key1_he = Some(k1);
    config.key2_he = Some(k2);
    // Only a pad with key 3 gets its settings
    config.key3_he = (key_count(app) >= 3).then_some(k3).or(app.config.key3_he);
}

/// Save to pad was pressed: these edits are on their way, and stay unsaved
/// until the pad confirms them (`save_finished`)
pub fn begin_save(app: &mut App) {
    if let Some(edit) = edited(app) {
        app.keys.edit = Some(edit);
        app.keys.saving = Some(edit);
    }
}

pub fn update(app: &mut App, msg: KeysMessage) -> Task<Message> {
    let pad = pad_settings(&app.config);
    match msg {
        KeysMessage::Live(result) => {
            let state = &mut app.keys;
            match *result {
                Ok(IpcResponse::HeLive { supported, sample }) => {
                    state.live_supported = supported;
                    state.take_sample(sample, std::time::Instant::now());
                }
                _ => {
                    state.live_supported = false;
                    state.take_sample(None, std::time::Instant::now());
                }
            }
            Task::none()
        }
        KeysMessage::Frame(now) => {
            app.keys.advance(now);
            Task::none()
        }
        edit_msg => {
            app.keys.edit_settings(edit_msg, pad, key_count(app));
            // Without the opt-out, the actuation point cannot go below where
            // the key really presses (lowering the release distance or
            // switching the opt-out off can move that up)
            if let Some(mut edit) = app.keys.edit {
                let separate = app.keys.separate;
                for (k, c) in edit.iter_mut().enumerate() {
                    c.actuation = c.actuation.max(slider_min(app, separate, k, c));
                }
                app.keys.edit = Some(edit);
            }
            Task::none()
        }
    }
}

impl KeysState {
    fn edit_settings(&mut self, msg: KeysMessage, pad: [HeKeyConfig; KEYS], keys: usize) {
        let separate = self.separate;
        let edit = self.edit.get_or_insert(pad);
        // Linked: every change goes to every key
        let apply = |edit: &mut [HeKeyConfig; KEYS], key: usize, f: &dyn Fn(&mut HeKeyConfig)| {
            if separate {
                f(&mut edit[key]);
            } else {
                edit[..keys].iter_mut().for_each(f);
            }
        };
        match msg {
            KeysMessage::Separate(on) => {
                self.separate = on;
                if !on && differ(edit, keys) {
                    let first = edit[0];
                    edit[1..keys].iter_mut().for_each(|c| *c = first);
                    self.dirty = true;
                }
            }
            KeysMessage::ToggleAdvanced => self.advanced = !self.advanced,
            KeysMessage::Set(key, field, v) => {
                apply(edit, key, &|c| match field {
                    Field::Actuation => c.actuation = v,
                    Field::Sensitivity => {
                        c.rt_press = v;
                        c.rt_release = v;
                    }
                    Field::RtPress => c.rt_press = v,
                    Field::RtRelease => c.rt_release = v,
                    Field::ReleaseHyst => c.release_hyst = v,
                    Field::TopReset => c.top_reset = v,
                    Field::BottomDeadZone => c.bottom_dead_zone = v,
                });
                self.dirty = true;
            }
            KeysMessage::RapidTrigger(key, on) => {
                apply(edit, key, &|c| {
                    c.rt_mode = match (on, c.rt_mode) {
                        (false, _) => HeRtMode::Off,
                        (true, HeRtMode::Off) => HeRtMode::Normal,
                        (true, mode) => mode,
                    }
                });
                self.dirty = true;
            }
            KeysMessage::NoFloor(key, on) => {
                apply(edit, key, &|c| c.allow_below_noise_floor = on);
                self.dirty = true;
            }
            KeysMessage::Continuous(key, on) => {
                apply(edit, key, &|c| {
                    if c.rt_mode != HeRtMode::Off {
                        c.rt_mode = if on {
                            HeRtMode::Continuous
                        } else {
                            HeRtMode::Normal
                        };
                    }
                });
                self.dirty = true;
            }
            KeysMessage::Revert => {
                self.dirty = false;
                self.edit = Some(pad);
                self.separate = differ(&pad, keys);
            }
            KeysMessage::Live(_) | KeysMessage::Frame(_) => {}
        }
    }
}

fn pct(v: u32) -> String {
    format!("{:.1} %", v as f32 / 10.0)
}

fn setting<'a>(
    label: &'a str,
    hint: impl Into<String>,
    value: u32,
    range: std::ops::RangeInclusive<u32>,
    on_change: impl Fn(u32) -> Message + 'a,
) -> Element<'a, Message> {
    setting_alert(label, hint, None, value, range, on_change)
}

/// A setting whose value the pad cannot use whole: the slider turns yellow
/// and `alert` says under it what the pad does instead
fn setting_alert<'a>(
    label: &'a str,
    hint: impl Into<String>,
    alert: Option<String>,
    value: u32,
    range: std::ops::RangeInclusive<u32>,
    on_change: impl Fn(u32) -> Message + 'a,
) -> Element<'a, Message> {
    let alerted = alert.is_some();
    let mut col = column![
        row![
            caption(label),
            Space::new().width(Length::Fill),
            text(pct(value))
                .size(14)
                .color(if alerted { theme::YELLOW } else { theme::WHITE })
        ],
        slider(range, value, on_change)
            .step(5u32)
            .style(move |theme: &Theme, status| {
                let mut style = iced::widget::slider::default(theme, status);
                if alerted {
                    style.rail.backgrounds.0 = theme::YELLOW.into();
                    style.handle.background = theme::YELLOW.into();
                }
                style
            }),
        muted(hint.into()).size(12),
    ]
    .spacing(6);
    if let Some(alert) = alert {
        col = col.push(text(alert).size(12).color(theme::YELLOW));
    }
    col.into()
}

/// Where the pad really presses this key with these settings
fn effective(app: &App, key: usize, c: &HeKeyConfig) -> Option<HeEffective> {
    let cal = app.he_calibration.as_ref()?;
    let (rest, full) = cal_span(cal, key)?;
    he_effective(c, rest, full, cal.rules())
}

/// The keys the controls shown for `key` set: all of them while linked
fn driven(app: &App, key: usize) -> std::ops::Range<usize> {
    if app.keys.separate {
        key..key + 1
    } else {
        0..key_count(app)
    }
}

/// The pad keeps the press point and shortens what does not fit under it
/// (`HeRules::ActuationKept`): where that happens with these settings, on the
/// first of the keys they go to. `None` when every setting is used whole.
fn shortened(app: &App, key: usize, c: &HeKeyConfig) -> Option<HeEffective> {
    driven(app, key)
        .filter_map(|k| effective(app, k, c))
        .find(|e| e.release_shortened || e.top_reset_lowered)
}

/// What the pad makes of a movement setting (a rapid trigger sensitivity, the
/// release distance) on the first of the keys it goes to where the pad does
/// not use it whole, or where another key's press can outdo it. `None` when
/// it is used as set and clear of both.
fn movement(app: &App, key: usize, pct: u32, c: &HeKeyConfig) -> Option<HeMovement> {
    let cal = app.he_calibration.as_ref()?;
    driven(app, key)
        .filter_map(|k| {
            let (rest, full) = cal_span(cal, k)?;
            he_movement(pct, c.allow_below_noise_floor, rest, full, cal)
        })
        .find(|m| m.raised || m.shaken.is_some())
}

/// What a rapid trigger sensitivity slider says under `movement`
fn sensitivity_alert(m: &HeMovement) -> String {
    let shake = m.shaken.map(|s| {
        format!(
            "Under {:.1} %, a hard press on the key beside this one can press or release it for an instant, and this key's own hard presses can press twice unless the bottom dead zone (Advanced) covers where they land.",
            s * 100.0
        )
    });
    match (m.raised, shake) {
        (true, Some(shake)) => format!(
            "Below the sensor's noise: the pad uses {:.1} %. {shake}",
            m.used * 100.0
        ),
        (true, None) => format!(
            "Below the sensor's noise: the pad uses {:.1} %.",
            m.used * 100.0
        ),
        (false, shake) => shake.unwrap_or_default(),
    }
}

/// What the actuation slider says when the release distance or the top reset
/// does not fit under it
fn actuation_alert(e: &HeEffective, c: &HeKeyConfig) -> String {
    if e.top_reset_lowered {
        format!(
            "The top reset set ({}) does not fit under this point: continuous rapid trigger ends at {:.1} % instead.",
            pct(c.top_reset),
            e.top_reset * 100.0
        )
    } else {
        format!(
            "The release distance set ({}) does not fit under this point: the key releases at {:.1} %, as near the top as the sensor's noise allows.",
            pct(c.release_hyst),
            e.release * 100.0
        )
    }
}

/// The lowest actuation the slider offers: the lowest the pad uses as set,
/// unless the key allows below the noise floor. On firmware that keeps the
/// press point that is where the noise ends; on older firmware the release
/// distance has to fit under it too.
fn min_actuation(app: &App, key: usize, c: &HeKeyConfig) -> u32 {
    const SLIDER_MIN: u32 = 10;
    if c.allow_below_noise_floor && floors_known(app) {
        return SLIDER_MIN;
    }
    app.he_calibration
        .as_ref()
        .and_then(|cal| {
            let (rest, full) = cal_span(cal, key)?;
            he_min_actuation(c, rest, full, cal.rules())
        })
        .unwrap_or(SLIDER_MIN)
        .clamp(SLIDER_MIN, 950)
}

/// Where the key presses at the slider's lowest value, as a share of travel
fn min_actuation_share(app: &App, key: usize, c: &HeKeyConfig) -> f32 {
    let min = slider_min(app, app.keys.separate, key, c);
    effective(
        app,
        key,
        &HeKeyConfig {
            actuation: min,
            ..*c
        },
    )
    .map_or(min as f32 / 1000.0, |e| e.press)
}

/// The actuation slider's lowest value. Linked keys share one slider, so it
/// is the highest of the pad's keys' minimums (their calibrations differ).
fn slider_min(app: &App, separate: bool, key: usize, c: &HeKeyConfig) -> u32 {
    if separate {
        min_actuation(app, key, c)
    } else {
        (0..key_count(app))
            .map(|k| min_actuation(app, k, c))
            .max()
            .unwrap_or_else(|| min_actuation(app, key, c))
    }
}

/// The pad reports its noise floors, so it honours a per-key opt-out
fn floors_known(app: &App) -> bool {
    app.he_calibration
        .as_ref()
        .is_some_and(|c| c.noise_floor_rest > 0)
}

/// The pad keeps the press point and shortens what does not fit under it
fn actuation_kept(app: &App) -> bool {
    app.he_calibration
        .as_ref()
        .is_some_and(|c| matches!(c.rules(), HeRules::ActuationKept(..)))
}

/// What most people set: where the key presses, and rapid trigger
fn key_controls<'a>(app: &'a App, key: usize, c: HeKeyConfig) -> Element<'a, Message> {
    let set = move |field: Field| move |v| Message::Keys(KeysMessage::Set(key, field, v));
    let rt_on = c.rt_mode != HeRtMode::Off;
    let eff = effective(app, key, &c);
    let actuation_hint = match eff {
        Some(e) if e.press_raised => {
            let why = if !floors_known(app) {
                // Older firmware: release may not sit below the top reset
                "the release point may not sit below the top reset"
            } else if actuation_kept(app) {
                "the press point has to clear the sensor's noise. Advanced can allow lower"
            } else if c.allow_below_noise_floor {
                "the release point sits that far above it; a smaller release distance (Advanced) goes lower"
            } else {
                "the release point has to clear the sensor's noise. Advanced can allow lower"
            };
            format!("Presses at {:.1} %: {why}.", e.press * 100.0)
        }
        _ if c.allow_below_noise_floor && floors_known(app) => {
            "How deep the key goes before it presses.".to_string()
        }
        _ => format!(
            "How deep the key goes before it presses. Lowest: {:.1} %{}.",
            min_actuation_share(app, key, &c) * 100.0,
            if floors_known(app) {
                " (Advanced can allow lower)"
            } else {
                ""
            }
        ),
    };
    let min = slider_min(app, app.keys.separate, key, &c);
    let mut col = column![setting_alert(
        "ACTUATION POINT",
        actuation_hint,
        shortened(app, key, &c).map(|e| actuation_alert(&e, &c)),
        c.actuation.max(min),
        min..=950,
        set(Field::Actuation),
    )]
    .spacing(16);

    col = col.push(
        row![
            column![
                text("Rapid trigger").size(15),
                muted("Presses again as soon as the key moves back down, and releases as soon as it moves up.")
                    .size(13),
            ]
            .spacing(2)
            .width(Length::Fill),
            toggler(rt_on).on_toggle(move |on| Message::Keys(KeysMessage::RapidTrigger(key, on))),
        ]
        .align_y(Alignment::Center),
    );

    if rt_on {
        col = col.push(setting_alert(
            "SENSITIVITY",
            if c.rt_press == c.rt_release {
                "How far the key has to move to press or release again."
            } else {
                "How far the key has to move to press or release again. Press and release differ now (Advanced); moving this sets both."
            },
            movement(app, key, c.rt_press.min(c.rt_release), &c).map(|m| sensitivity_alert(&m)),
            c.rt_press,
            10..=500,
            set(Field::Sensitivity),
        ));
        col = col.push(
            row![
                column![
                    text("Continuous").size(15),
                    muted("Rapid trigger keeps working all the way up to the top reset point.")
                        .size(13),
                ]
                .spacing(2)
                .width(Length::Fill),
                toggler(c.rt_mode == HeRtMode::Continuous)
                    .on_toggle(move |on| Message::Keys(KeysMessage::Continuous(key, on))),
            ]
            .align_y(Alignment::Center),
        );
    }
    col.into()
}

/// The Advanced section's Hall Effect settings for one key (or all of them,
/// linked)
fn key_advanced<'a>(app: &'a App, key: usize, c: HeKeyConfig) -> Element<'a, Message> {
    let set = move |field: Field| move |v| Message::Keys(KeysMessage::Set(key, field, v));
    let rt_on = c.rt_mode != HeRtMode::Off;
    let mut col = column![].spacing(16);
    if rt_on {
        col = col.push(setting_alert(
            "PRESS SENSITIVITY",
            "Movement down that presses again.",
            movement(app, key, c.rt_press, &c).map(|m| sensitivity_alert(&m)),
            c.rt_press,
            10..=500,
            set(Field::RtPress),
        ));
        col = col.push(setting_alert(
            "RELEASE SENSITIVITY",
            "Movement up that releases.",
            movement(app, key, c.rt_release, &c).map(|m| sensitivity_alert(&m)),
            c.rt_release,
            10..=500,
            set(Field::RtRelease),
        ));
    }
    let short = shortened(app, key, &c);
    col = col.push(setting_alert(
        "RELEASE POINT",
        "Without rapid trigger, the key releases this far above the actuation point.",
        short
            .filter(|e| e.release_shortened)
            .map(|e| {
                format!(
                    "Does not fit under the actuation point: the key releases {:.1} % above it.",
                    (e.press - e.release) * 100.0
                )
            })
            .or_else(|| {
                // A neighbour's press moves the readings deeper, which
                // releases nothing here: only the noise floor matters
                movement(app, key, c.release_hyst, &c)
                    .filter(|m| m.raised)
                    .map(|m| {
                        format!(
                            "Below the sensor's noise: the key releases {:.1} % above the actuation point.",
                            m.used * 100.0
                        )
                    })
            }),
        c.release_hyst,
        10..=500,
        set(Field::ReleaseHyst),
    ));
    if c.rt_mode == HeRtMode::Continuous {
        col = col.push(setting_alert(
            "TOP RESET",
            "Continuous rapid trigger ends when the key comes up above this depth.",
            short.filter(|e| e.top_reset_lowered).map(|e| {
                format!(
                    "Does not fit under the actuation point: it ends at {:.1} % instead.",
                    e.top_reset * 100.0
                )
            }),
            c.top_reset,
            10..=500,
            set(Field::TopReset),
        ));
    }
    col = col.push(setting(
        "BOTTOM DEAD ZONE",
        if rt_on {
            // A hard press bounces where it lands, which a low sensitivity
            // takes for the key coming up and going down again
            "Movement this close to a full press is ignored, so pressing harder into the bottom never counts. 0 = off. Raise it if a hard press presses twice."
        } else {
            "Movement this close to a full press is ignored, so pressing harder into the bottom never counts. 0 = off."
        },
        c.bottom_dead_zone,
        0..=300,
        set(Field::BottomDeadZone),
    ));
    if floors_known(app) {
        col = col.push(
            row![
                column![
                    text("Allow below the noise floor").size(15),
                    muted("Uses every setting as is, down to 1 %. The sensor's own noise can then press this key by itself.")
                        .size(13),
                ]
                .spacing(2)
                .width(Length::Fill),
                toggler(c.allow_below_noise_floor)
                    .on_toggle(move |on| Message::Keys(KeysMessage::NoFloor(key, on))),
            ]
            .align_y(Alignment::Center),
        );
    }
    col.into()
}

fn cal_span(cal: &HeCalibrationStatus, key: usize) -> Option<(u32, u32)> {
    let (ok, rest, full) = match key {
        0 => (cal.key1_calibrated, cal.key1_rest, cal.key1_full),
        1 => (cal.key2_calibrated, cal.key2_rest, cal.key2_full),
        _ => (cal.key3_calibrated, cal.key3_rest, cal.key3_full),
    };
    (ok && full > rest).then_some((rest, full))
}

fn live_view<'a>(app: &'a App, key: usize, c: HeKeyConfig) -> Element<'a, Message> {
    let sample = app.keys.live;
    let span = app
        .he_calibration
        .as_ref()
        .and_then(|cal| cal_span(cal, key));
    // Pressed comes from the pad as is; only the drawn position is smoothed
    let down = match sample {
        Some(s) if key == 0 => s.key1_down,
        Some(s) if key == 1 => s.key2_down,
        Some(s) => s.key3_down,
        None => false,
    };
    let shown = app.keys.drawn[key];
    let depth = match (span, shown) {
        (Some((rest, full)), Some(r)) => Some((r - rest as f32) / (full as f32 - rest as f32)),
        _ => None,
    };
    let status = if !app.keys.live_supported {
        "Live view needs a newer daemon and pad firmware"
    } else if sample.is_none() {
        "Waiting for the pad (paused during a map)"
    } else if depth.is_none() {
        "No reading"
    } else if down {
        "Pressed"
    } else {
        "Released"
    };
    column![
        // Padded on the left so the switch, not the switch and its gauge,
        // sits over the text below
        container(
            canvas_widget(SwitchView {
                depth,
                down,
                settings: c,
                effective: effective(app, key, &c),
            })
            .width(Length::Fixed(SWITCH_W * SWITCH_SCALE))
            .height(Length::Fixed(SWITCH_H * SWITCH_SCALE)),
        )
        .padding(iced::Padding {
            left: (SWITCH_W - 2.0 * SWITCH_CX) * SWITCH_SCALE,
            ..iced::Padding::ZERO
        }),
        text(match depth {
            Some(d) => format!("{:.0} %", (d * 100.0).clamp(-99.0, 199.0)),
            None => "-".to_string(),
        })
        .size(16)
        .font(theme::FONT_BOLD),
        muted(status).size(12),
    ]
    .spacing(4)
    .align_x(Alignment::Center)
    .into()
}

const TITLES: [&str; KEYS] = ["Key 1", "Key 2", "Key 3"];

/// A pad whose Hall Effect backend runs: it has key feel to set
fn hall_effect(app: &App) -> bool {
    app.device_info.as_ref().is_some_and(|i| i.he_calibration)
}

pub fn view(app: &App) -> Element<'_, Message> {
    if app.cal.is_open() {
        return crate::pages::calibration(app);
    }
    let mut content = column![
        heading("Keys"),
        muted("What each key sends and how it presses.").size(14),
        pad_section(app, "Bindings", || bindings(app)),
    ]
    .spacing(14);
    if app.device_connected && hall_effect(app) {
        content = content.push(section("Key feel", key_feel(app)));
    }
    // Only switches wired to the header by hand: a module's pins are fixed by
    // the carrier (older firmware does not say, so the pins stay settable)
    if app
        .device_info
        .as_ref()
        .is_none_or(|i| i.key_pins_configurable())
    {
        content = content.push(pad_section(app, "Wiring", || wiring(app)));
    }
    if app.device_connected {
        content = content.push(advanced(app));
    }
    with_save_bar(app, content.into())
}

/// What a key sends, as it is shown on its tile
fn binding(app: &App, key: u8) -> String {
    app.form.letter(key)
}

/// Each key's letter, changed by clicking the tile and pressing the letter
fn bindings(app: &App) -> Element<'_, Message> {
    let three = key_count(app) >= 3;
    let tile = |key: u8| {
        let capturing = app.form.capturing == Some(key);
        let letter = binding(app, key);
        let face = if capturing {
            text("Press a letter").size(13)
        } else if letter.is_empty() {
            text("-").size(30).font(theme::FONT_BOLD)
        } else {
            text(letter.clone()).size(30).font(theme::FONT_BOLD)
        };
        let mut col = column![
            caption(TITLES[key as usize - 1].to_uppercase()),
            button(
                container(face)
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
            )
            .width(120)
            .height(72)
            .style(if capturing {
                theme::primary
            } else {
                theme::secondary
            })
            .on_press(if capturing {
                Message::CancelCapture
            } else {
                Message::CaptureKey(key)
            }),
        ]
        .spacing(6)
        .align_x(Alignment::Center);
        if key == 3 {
            col = col.push(if letter.is_empty() {
                Element::from(muted("Sends nothing").size(13))
            } else {
                button(text("Send nothing").size(13))
                    .padding([4, 10])
                    .style(theme::secondary)
                    .on_press(Message::ClearKey3)
                    .into()
            });
        }
        col
    };
    let mut tiles = row![tile(1), tile(2)].spacing(24);
    if three {
        tiles = tiles.push(tile(3));
    }
    let mut col = column![
        tiles,
        match app.form.capture_hint {
            Some(hint) => Element::from(text(hint).size(13).color(theme::YELLOW)),
            None if app.form.capturing.is_some() =>
                help("Press the letter on your keyboard. Esc keeps the one it has."),
            None => help("Click a key, then press the letter it should send."),
        },
    ]
    .spacing(12);
    if three {
        let game = |key: u8| app.form.draft.game_keys & (1 << (key - 1)) != 0;
        // osu!standard plays with two keys: with two ticked, the third is off
        let full = app.form.draft.game_keys.count_ones() >= 2;
        let game_box = |key: u8| {
            let b = checkbox(game(key)).label(TITLES[key as usize - 1]);
            if full && !game(key) {
                b
            } else {
                b.on_toggle(move |on| Message::GameKey(key, on))
            }
        };
        col = col.push(
            column![
                caption("GAME KEYS"),
                row![game_box(1), game_box(2), game_box(3)].spacing(18),
                help(
                    "The one or two keys you play with: only their presses count toward the \
                     total, the tap rate and map stats."
                ),
            ]
            .spacing(6),
        );
    }
    col.into()
}

/// Hall Effect: where the keys press and release, with the live switches
fn key_feel(app: &App) -> Element<'_, Message> {
    let keys = key_count(app);
    let calibrated = app
        .he_calibration
        .as_ref()
        .is_some_and(|c| c.key1_calibrated && c.key2_calibrated && (keys < 3 || c.key3_calibrated));
    if !calibrated {
        return column![
            text("The keys are not calibrated").size(15).font(theme::FONT_BOLD),
            help("Calibrate them first: the settings and the live view use each key's measured travel."),
            row![button(text("Calibrate").size(14))
                .padding([8, 18])
                .style(theme::primary)
                .on_press(Message::Open(crate::Target::CALIBRATION))],
        ]
        .spacing(12)
        .into();
    }

    let edit = app.keys.edit.unwrap_or_else(|| pad_settings(&app.config));
    let separate = app.keys.separate;
    let mut content = column![
        row![
            toggler(separate)
                .label("Set keys separately")
                .on_toggle(|on| Message::Keys(KeysMessage::Separate(on))),
            Space::new().width(Length::Fill),
            button(text("Recalibrate").size(13))
                .style(theme::secondary)
                .on_press(Message::Open(crate::Target::CALIBRATION)),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
        help(
            "Depths are a share of each key's calibrated travel. The moving switches are \
             smoothed for display; the pad presses on raw readings."
        ),
    ]
    .spacing(12);

    if separate {
        // One column each, its switch on top and controls below
        let mut columns = row![].spacing(14).width(Length::Fill);
        for (k, title) in TITLES.iter().enumerate().take(keys) {
            columns = columns.push(
                container(
                    column![
                        text(*title).size(16).font(theme::FONT_BOLD),
                        container(live_view(app, k, edit[k])).center_x(Length::Fill),
                        key_controls(app, k, edit[k]),
                    ]
                    .spacing(12),
                )
                .padding(14)
                .width(Length::Fill)
                .style(theme::outlined_card),
            );
        }
        content = content.push(columns);
    } else {
        // Linked: one set of controls, every key's live view
        let mut views =
            row![container(key_controls(app, 0, edit[0])).width(Length::Fill)].spacing(20);
        for (k, c) in edit.iter().enumerate().take(keys) {
            views = views.push(live_view(app, k, *c));
        }
        content = content.push(views);
    }
    content.into()
}

/// Which header pin each hand-wired switch is on. The options lead with the
/// GPIO, as the board prints it beside the pin; the P1/P2 position after it
/// is the schematic's and easy to count wrong (AGENTS.md §6).
fn wiring(app: &App) -> Element<'_, Message> {
    // Only supported header pins, minus the one the other key uses
    let pin_select = |label: &'static str,
                      key_id: u32,
                      gpio: u32,
                      other: u32,
                      on_select: fn(KeyPin) -> Message| {
        let options: Vec<KeyPin> = KEY_PINS
            .iter()
            .copied()
            .filter(|p| p.gpio != other)
            .collect();
        let detect = if app.form.detecting_pin == Some(key_id) {
            button(text("Press the switch… (cancel)").size(13))
                .style(theme::primary)
                .on_press(Message::CancelDetectPin)
        } else {
            button(text("Auto-detect").size(13))
                .style(theme::secondary)
                .on_press_maybe(
                    app.form
                        .detecting_pin
                        .is_none()
                        .then_some(Message::StartDetectPin(key_id)),
                )
        };
        column![
            row![caption(label), Space::new().width(Length::Fill), detect]
                .align_y(Alignment::Center),
            pick_list(options, key_pin(gpio), on_select)
                .placeholder(format!("GPIO{gpio} (not a supported pin)"))
                .width(Length::Fill)
                .padding(10),
        ]
        .spacing(6)
        .width(Length::FillPortion(1))
    };
    column![
        row![
            pin_select(
                "KEY 1 PIN",
                1,
                app.form.draft.key1_gpio,
                app.form.draft.key2_gpio,
                Message::Key1Pin
            ),
            pin_select(
                "KEY 2 PIN",
                2,
                app.form.draft.key2_gpio,
                app.form.draft.key1_gpio,
                Message::Key2Pin
            ),
        ]
        .spacing(24),
        help(
            "The GPIO printed on the board beside each switch's wire (its other leg to GND); \
             Auto-detect finds it when you press the switch."
        ),
    ]
    .spacing(10)
    .into()
}

/// The settings few people touch, folded away until asked for
fn advanced(app: &App) -> Element<'_, Message> {
    let open = app.keys.advanced;
    let title = row![
        text("Advanced").size(18).font(theme::FONT_BOLD),
        Space::new().width(Length::Fill),
        button(text(if open { "Hide" } else { "Show" }).size(13))
            .style(theme::secondary)
            .on_press(Message::Keys(KeysMessage::ToggleAdvanced)),
    ]
    .align_y(Alignment::Center);
    let mut col = column![title].spacing(16);
    if open {
        if hall_effect(app) {
            let edit = app.keys.edit.unwrap_or_else(|| pad_settings(&app.config));
            let keys = key_count(app);
            if app.keys.separate {
                let mut columns = row![].spacing(14).width(Length::Fill);
                for (k, title) in TITLES.iter().enumerate().take(keys) {
                    columns = columns.push(
                        container(
                            column![
                                text(*title).size(16).font(theme::FONT_BOLD),
                                key_advanced(app, k, edit[k]),
                            ]
                            .spacing(12),
                        )
                        .padding(14)
                        .width(Length::Fill)
                        .style(theme::outlined_card),
                    );
                }
                col = col.push(columns);
            } else {
                col = col.push(key_advanced(app, 0, edit[0]));
            }
        } else {
            // Mechanical switches: contacts bounce as they close
            col = col.push(
                column![
                    row![
                        caption("SWITCH BOUNCE FILTER"),
                        Space::new().width(Length::Fill),
                        text(format!("{:.1} ms", app.form.draft.debounce_us as f32 / 1000.0)).size(14)
                    ],
                    slider(opad_model::DEBOUNCE_US_RANGE, app.form.draft.debounce_us, Message::Debounce).step(500u32),
                    help("A switch's contacts bounce as they close: changes this soon after one are ignored."),
                ]
                .spacing(8),
            );
        }
    }
    container(col)
        .padding(20)
        .width(Length::Fill)
        .style(theme::card)
        .into()
}

/// A magnetic switch cut in half, front view: keycap shell on the cross
/// mount, translucent top housing, stem with the magnet in its foot, spring
/// on the centre pole, bottom housing with its pegs, and the Hall sensor on
/// the PCB under the magnet. The stem sits at the key's (smoothed) depth;
/// the ticks on the right mark where the settings press, release and reset.
struct SwitchView {
    /// 0 = rest, 1 = calibrated full press; `None` without a reading
    depth: Option<f32>,
    down: bool,
    settings: HeKeyConfig,
    /// Where the pad really presses and releases (the settings may be raised)
    effective: Option<HeEffective>,
}

/// Canvas size the drawing is laid out for
const SWITCH_W: f32 = 260.0;
const SWITCH_H: f32 = 250.0;
/// Where the switch's centre line is on the canvas; the gauge is to its right
const SWITCH_CX: f32 = 85.0;
/// Drawn at this size so both keys' columns fit the default window
/// (1360x860) without scrolling; labels keep their on-screen size
const SWITCH_SCALE: f32 = 0.72;
/// Keycap travel in pixels from rest to a calibrated full press
const TRAVEL_PX: f32 = 40.0;

fn rgba(hex: u32, a: f32) -> Color {
    Color::from_rgba8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, a)
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Path {
    Path::rectangle(Point::new(x0, y0), Size::new(x1 - x0, y1 - y0))
}

fn rounded(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Path {
    Path::new(|b| {
        b.rounded_rectangle(
            Point::new(x0, y0),
            Size::new(x1 - x0, y1 - y0),
            iced::border::Radius::from(r),
        )
    })
}

fn polygon(points: &[(f32, f32)]) -> Path {
    Path::new(|b| {
        b.move_to(Point::new(points[0].0, points[0].1));
        for &(x, y) in &points[1..] {
            b.line_to(Point::new(x, y));
        }
        b.close();
    })
}

fn vertical(y0: f32, y1: f32, top: Color, bottom: Color) -> canvas::gradient::Linear {
    canvas::gradient::Linear::new(Point::new(0.0, y0), Point::new(0.0, y1))
        .add_stop(0.0, top)
        .add_stop(1.0, bottom)
}

impl canvas::Program<Message> for SwitchView {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        frame.scale(SWITCH_SCALE);
        // On-screen text size, undoing the scale
        let px = |size: f32| Pixels(size / SWITCH_SCALE);
        let line = |c: Color, width: f32| Stroke::default().with_color(c).with_width(width);
        let cx = SWITCH_CX;
        let depth = self.depth.unwrap_or(0.0).clamp(-0.1, 1.15);
        let off = depth * TRAVEL_PX;

        // PCB with the Hall sensor right under the magnet
        frame.fill(
            &rect(12.0, 222.0, 158.0, 230.0),
            vertical(222.0, 230.0, rgba(0x1F7A4A, 1.0), rgba(0x125233, 1.0)),
        );
        for x in [cx - 34.0, cx, cx + 34.0] {
            frame.fill(&rect(x - 7.0, 222.0, x + 7.0, 224.0), rgba(0xC9A24A, 1.0));
        }
        if self.down {
            frame.fill(
                &rounded(cx - 13.0, 209.0, cx + 13.0, 224.0, 4.0),
                rgba(0xFF66AA, 0.35),
            );
        }
        frame.fill(
            &rounded(cx - 8.0, 213.0, cx + 8.0, 221.0, 1.5),
            rgba(0x15151C, 1.0),
        );
        for x in [cx - 6.0, cx, cx + 6.0] {
            frame.fill(&rect(x - 1.0, 221.0, x + 1.0, 223.0), rgba(0xB8B8C4, 1.0));
        }
        frame.stroke(
            &rounded(cx - 8.0, 213.0, cx + 8.0, 221.0, 1.5),
            line(
                if self.down {
                    theme::PINK
                } else {
                    rgba(0x44445A, 1.0)
                },
                1.0,
            ),
        );

        // Bottom housing (section): walls, floor, centre pole, pegs into the PCB
        let housing = rgba(0x2E2E40, 1.0);
        frame.fill(&rect(cx - 54.0, 138.0, cx - 48.0, 202.0), housing);
        frame.fill(&rect(cx + 48.0, 138.0, cx + 54.0, 202.0), housing);
        frame.fill(&rect(cx - 54.0, 194.0, cx + 54.0, 202.0), housing);
        frame.fill(&rect(cx - 6.0, 202.0, cx - 2.0, 228.0), housing);
        frame.fill(&rect(cx + 2.0, 202.0, cx + 6.0, 228.0), housing);
        for x in [cx - 34.0, cx + 34.0] {
            frame.fill(&rect(x - 3.0, 202.0, x + 3.0, 226.0), housing);
        }
        frame.stroke(
            &polygon(&[
                (cx - 54.0, 138.0),
                (cx - 54.0, 202.0),
                (cx + 54.0, 202.0),
                (cx + 54.0, 138.0),
            ]),
            line(rgba(0x45455C, 1.0), 1.0),
        );

        // Spring on the centre pole: back of each coil, pole, front of each coil
        let spring_top = 112.0 + off;
        let spring_bottom = 194.0;
        let turns = 8;
        let pitch = (spring_bottom - spring_top) / turns as f32;
        let coil = |frame: &mut Frame, front: bool| {
            for t in 0..turns {
                let y = spring_top + pitch * t as f32;
                let (from, to) = if front {
                    ((cx - 13.0, y + pitch * 0.5), (cx + 13.0, y + pitch))
                } else {
                    ((cx + 13.0, y), (cx - 13.0, y + pitch * 0.5))
                };
                frame.stroke(
                    &Path::line(Point::new(from.0, from.1), Point::new(to.0, to.1)),
                    line(
                        if front {
                            rgba(0xD2D2DE, 1.0)
                        } else {
                            rgba(0x6A6A7C, 1.0)
                        },
                        2.2,
                    ),
                );
            }
        };
        coil(&mut frame, false);
        frame.fill(
            &rounded(cx - 4.0, 122.0, cx + 4.0, 196.0, 2.0),
            vertical(122.0, 196.0, rgba(0x4A4A60, 1.0), rgba(0x34344A, 1.0)),
        );
        coil(&mut frame, true);

        // Field lines from the magnet to the sensor, stronger as it closes in
        let strength = depth.clamp(0.0, 1.0);
        let field = rgba(0x66CCFF, 0.10 + 0.45 * strength);
        let magnet_bottom = 112.0 + off;
        for bend in [-30.0, -14.0, 0.0, 14.0, 30.0] {
            let curve = Path::new(|b| {
                b.move_to(Point::new(cx + bend * 0.3, magnet_bottom));
                b.quadratic_curve_to(
                    Point::new(cx + bend, (magnet_bottom + 213.0) / 2.0),
                    Point::new(cx + bend * 0.15, 213.0),
                );
            });
            frame.stroke(&curve, line(field, 1.0));
        }

        // Stem: neck through the top housing, body with the magnet in its foot
        let stem = vertical(
            52.0 + off,
            112.0 + off,
            rgba(0xFF8CC0, 1.0),
            rgba(0xE0538F, 1.0),
        );
        frame.fill(&rect(cx - 9.0, 52.0 + off, cx + 9.0, 86.0 + off), stem);
        frame.fill(
            &rounded(cx - 22.0, 84.0 + off, cx + 22.0, 112.0 + off, 3.0),
            stem,
        );
        frame.fill(
            &rect(cx - 22.0, 88.0 + off, cx - 18.0, 108.0 + off),
            rgba(0xFFB3D6, 1.0),
        );
        frame.fill(
            &rect(cx + 18.0, 88.0 + off, cx + 22.0, 108.0 + off),
            rgba(0xFFB3D6, 1.0),
        );
        // Magnet: north half facing the sensor
        frame.fill(
            &rect(cx - 13.0, 100.0 + off, cx + 13.0, 106.0 + off),
            rgba(0x4B7BD8, 1.0),
        );
        frame.fill(
            &rect(cx - 13.0, 106.0 + off, cx + 13.0, 112.0 + off),
            rgba(0xD84B4B, 1.0),
        );
        frame.stroke(
            &rect(cx - 13.0, 100.0 + off, cx + 13.0, 112.0 + off),
            line(rgba(0x1A1A24, 0.6), 1.0),
        );

        // Top housing (section), translucent smoke
        let smoke = rgba(0xBEC3DC, 0.16);
        let edge = line(rgba(0xFFFFFF, 0.30), 1.0);
        let left = polygon(&[
            (cx - 54.0, 142.0),
            (cx - 54.0, 84.0),
            (cx - 45.0, 74.0),
            (cx - 11.0, 74.0),
            (cx - 11.0, 80.0),
            (cx - 47.0, 80.0),
            (cx - 47.0, 142.0),
        ]);
        let right = polygon(&[
            (cx + 54.0, 142.0),
            (cx + 54.0, 84.0),
            (cx + 45.0, 74.0),
            (cx + 11.0, 74.0),
            (cx + 11.0, 80.0),
            (cx + 47.0, 80.0),
            (cx + 47.0, 142.0),
        ]);
        frame.fill(&left, smoke);
        frame.fill(&right, smoke);
        frame.stroke(&left, edge);
        frame.stroke(&right, edge);

        // Cross mount up into the keycap
        frame.fill(
            &rect(cx - 4.0, 31.0 + off, cx + 4.0, 54.0 + off),
            rgba(0xFF8CC0, 1.0),
        );
        frame.fill(
            &rect(cx - 10.0, 40.0 + off, cx + 10.0, 45.0 + off),
            rgba(0xFF8CC0, 1.0),
        );

        // Keycap shell (section)
        let cap = polygon(&[
            (cx - 60.0, 24.0 + off),
            (cx + 60.0, 24.0 + off),
            (cx + 66.0, 68.0 + off),
            (cx + 61.0, 68.0 + off),
            (cx + 55.0, 31.0 + off),
            (cx - 55.0, 31.0 + off),
            (cx - 61.0, 68.0 + off),
            (cx - 66.0, 68.0 + off),
        ]);
        frame.fill(
            &cap,
            vertical(
                24.0 + off,
                68.0 + off,
                rgba(0x4A4A60, 1.0),
                rgba(0x2A2A38, 1.0),
            ),
        );
        frame.stroke(&cap, line(rgba(0x5E5E78, 1.0), 1.0));
        frame.stroke(
            &Path::line(
                Point::new(cx - 58.0, 25.0 + off),
                Point::new(cx + 58.0, 25.0 + off),
            ),
            line(rgba(0xFFFFFF, 0.18), 1.0),
        );

        // Travel gauge beside the switch: the switch is drawn to scale, where
        // settings 10 % apart would be 4 px apart, so they are marked here,
        // magnified, with a pointer at the key's current depth
        let (gx, g0, g1) = (cx + 80.0, 24.0, 204.0);
        let gy = |v: f32| g0 + v.clamp(-0.1, 1.15) * (g1 - g0) / 1.15;
        frame.stroke(
            &Path::line(Point::new(gx, gy(0.0)), Point::new(gx, gy(1.0))),
            line(rgba(0x3A3A4C, 1.0), 2.0),
        );
        let s = &self.settings;
        // The real points, as the pad builds them; the settings as asked only
        // without a calibration to compute them from
        let (press, release, top_reset) = match self.effective {
            Some(e) => (e.press, e.release, e.top_reset),
            None => (
                s.actuation as f32 / 1000.0,
                s.actuation.saturating_sub(s.release_hyst) as f32 / 1000.0,
                s.top_reset as f32 / 1000.0,
            ),
        };
        let mut marks: Vec<(f32, Color, &str)> = vec![
            (0.0, rgba(0x8C8CA6, 1.0), "rest"),
            (press, theme::PINK, "press"),
            (1.0, rgba(0x8C8CA6, 1.0), "full"),
        ];
        if s.rt_mode == HeRtMode::Off {
            marks.push((release, theme::MUTED, "release"));
        }
        if s.rt_mode == HeRtMode::Continuous {
            marks.push((top_reset, theme::CYAN, "reset"));
        }
        if s.bottom_dead_zone > 0 {
            let dz = 1.0 - s.bottom_dead_zone.min(1000) as f32 / 1000.0;
            marks.push((dz, theme::YELLOW, "dead zone"));
        }
        marks.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Labels at least a line apart; the tick itself stays exact
        let mut next_free = f32::MIN;
        for (at, color, label) in marks {
            let y = gy(at);
            frame.stroke(
                &Path::line(Point::new(gx - 5.0, y), Point::new(gx + 5.0, y)),
                line(color, 1.5),
            );
            let label_y = (y - 6.0 / SWITCH_SCALE).max(next_free);
            next_free = label_y + 12.0 / SWITCH_SCALE;
            frame.fill_text(canvas::Text {
                content: label.to_string(),
                position: Point::new(gx + 9.0, label_y),
                color,
                size: px(10.0),
                ..canvas::Text::default()
            });
        }
        if self.depth.is_some() {
            let y = gy(depth);
            frame.fill(
                &polygon(&[(gx - 3.0, y), (gx - 11.0, y - 5.0), (gx - 11.0, y + 5.0)]),
                if self.down { theme::PINK } else { theme::WHITE },
            );
        }
        if self.depth.is_none() {
            frame.fill_text(canvas::Text {
                content: "no reading".to_string(),
                position: Point::new(12.0, 4.0),
                color: theme::MUTED,
                size: px(11.0),
                ..canvas::Text::default()
            });
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A two-key pad (key 3 unused, as on MX)
    fn pad(a: u32, b: u32) -> [HeKeyConfig; KEYS] {
        [
            HeKeyConfig {
                actuation: a,
                ..HeKeyConfig::default()
            },
            HeKeyConfig {
                actuation: b,
                ..HeKeyConfig::default()
            },
            HeKeyConfig::default(),
        ]
    }

    fn config(p: [HeKeyConfig; KEYS]) -> DeviceConfig {
        DeviceConfig {
            key1_he: Some(p[0]),
            key2_he: Some(p[1]),
            ..DeviceConfig::default()
        }
    }

    #[test]
    fn three_keys_link_and_unlink_together() {
        let mut s = KeysState::default();
        let three = [
            HeKeyConfig {
                actuation: 500,
                ..HeKeyConfig::default()
            },
            HeKeyConfig {
                actuation: 500,
                ..HeKeyConfig::default()
            },
            HeKeyConfig {
                actuation: 400,
                ..HeKeyConfig::default()
            },
        ];
        // Linked edits reach key 3 too
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 300), three, 3);
        assert!(s.edit.unwrap().iter().all(|c| c.actuation == 300));
        // Separate, key 3 alone, then linking copies key 1 over it
        s.edit_settings(KeysMessage::Separate(true), three, 3);
        s.edit_settings(KeysMessage::Set(2, Field::Actuation, 700), three, 3);
        assert_eq!(s.edit.unwrap()[2].actuation, 700);
        s.edit_settings(KeysMessage::Separate(false), three, 3);
        assert_eq!(s.edit.unwrap()[2].actuation, 300);
    }

    /// Linked keys share one floor: the highest minimum over every key in
    /// use, key 3 included (D5-02)
    #[tokio::test]
    async fn the_linked_floor_counts_key_3() {
        let (mut app, _) = crate::App::new(true, None);
        app.device_info = Some(opad_model::DeviceInfo {
            key_count: 3,
            ..Default::default()
        });
        app.he_calibration = Some(opad_model::HeCalibrationStatus {
            key1_calibrated: true,
            key2_calibrated: true,
            key3_calibrated: true,
            key1_rest: 1000,
            key1_full: 3000,
            key2_rest: 1000,
            key2_full: 3000,
            // A much shorter span: its minimum is the highest
            key3_rest: 1000,
            key3_full: 1300,
            noise_floor_rest: 40,
            noise_floor_movement: 40,
            ..Default::default()
        });
        let c = HeKeyConfig::default();
        let k3 = min_actuation(&app, 2, &c);
        assert!(k3 > min_actuation(&app, 0, &c).max(min_actuation(&app, 1, &c)));
        assert_eq!(slider_min(&app, false, 0, &c), k3);
        assert_eq!(slider_min(&app, true, 0, &c), min_actuation(&app, 0, &c));
    }

    /// A rapid trigger sensitivity under the sensor's noise is shown as what
    /// the pad uses; one under what a neighbour's press moves is used as set
    /// and says so; the release distance only minds the noise
    #[tokio::test]
    async fn movement_settings_say_what_the_pad_does_with_them() {
        let (mut app, _) = crate::App::new(true, None);
        app.device_info = Some(opad_model::DeviceInfo {
            key_count: 3,
            ..Default::default()
        });
        let cal = opad_model::HeCalibrationStatus {
            key1_calibrated: true,
            key2_calibrated: true,
            key3_calibrated: true,
            key1_rest: 2200,
            key1_full: 2900,
            key2_rest: 2200,
            key2_full: 2900,
            key3_rest: 2200,
            key3_full: 2900,
            noise_floor_rest: 52,
            noise_floor_movement: 12,
            actuation_kept: true,
            neighbour_shake: 48,
            ..Default::default()
        };
        app.he_calibration = Some(cal);
        let c = HeKeyConfig::default();
        // 25 %: nothing to say
        assert!(movement(&app, 0, c.rt_press, &c).is_none());
        // 3 % is 21 counts: used as set, under the 48 a neighbour can move
        let m = movement(&app, 0, 30, &c).unwrap();
        assert!(!m.raised);
        let said = sensitivity_alert(&m);
        assert!(said.starts_with("Under 6.9 %"), "{said}");
        // 1 % is 7 counts: the pad uses its 12
        let m = movement(&app, 0, 10, &c).unwrap();
        let said = sensitivity_alert(&m);
        assert!(
            said.starts_with("Below the sensor's noise: the pad uses 1.7 %. Under 6.9 %"),
            "{said}"
        );
        // Firmware that reports no shake: its 32-count floor alone
        app.he_calibration = Some(opad_model::HeCalibrationStatus {
            noise_floor_rest: 32,
            noise_floor_movement: 32,
            neighbour_shake: 0,
            ..cal
        });
        assert!(movement(&app, 0, 50, &c).is_none());
        let m = movement(&app, 0, 30, &c).unwrap();
        assert_eq!(
            sensitivity_alert(&m),
            "Below the sensor's noise: the pad uses 4.6 %."
        );
    }

    /// A two-key pad whose firmware reports a key 3 with other settings
    /// still opens linked after a linked save, as Revert decides (D5-03)
    #[test]
    fn a_two_key_pad_ignores_key_3_when_choosing_linked() {
        let mut p = pad(300, 300);
        p[2].actuation = 500;
        let config = DeviceConfig {
            key3_he: Some(p[2]),
            ..config(p)
        };
        let mut s = KeysState::default();
        s.adopt(&config, 2);
        assert!(!s.separate);
        let mut s = KeysState::default();
        s.adopt(&config, 3);
        assert!(s.separate, "three keys in use: key 3 differs");
    }

    #[test]
    fn linked_edits_change_both_keys() {
        let mut s = KeysState::default();
        s.adopt(&config(pad(500, 500)), 2);
        assert!(!s.separate, "equal keys start linked");
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 300), pad(500, 500), 2);
        let e = s.edit.unwrap();
        assert_eq!((e[0].actuation, e[1].actuation), (300, 300));
        assert!(s.dirty);
    }

    #[test]
    fn separate_edits_change_one_key_and_relinking_copies_key_1() {
        let mut s = KeysState::default();
        s.adopt(&config(pad(500, 400)), 2);
        assert!(s.separate, "different keys start separate");
        s.edit_settings(KeysMessage::Set(1, Field::Actuation, 250), pad(500, 400), 2);
        let e = s.edit.unwrap();
        assert_eq!((e[0].actuation, e[1].actuation), (500, 250));
        s.edit_settings(KeysMessage::Separate(false), pad(500, 400), 2);
        let e = s.edit.unwrap();
        assert_eq!((e[0].actuation, e[1].actuation), (500, 500));
    }

    #[test]
    fn unsaved_edits_survive_status_polls_and_revert_restores_the_pad() {
        let mut s = KeysState::default();
        s.adopt(&config(pad(500, 500)), 2);
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 200), pad(500, 500), 2);
        s.adopt(&config(pad(500, 500)), 2);
        assert_eq!(
            s.edit.unwrap()[0].actuation,
            200,
            "a poll must not undo an edit"
        );
        s.edit_settings(KeysMessage::Revert, pad(500, 500), 2);
        assert!(!s.dirty);
        assert_eq!(s.edit.unwrap()[0].actuation, 500);
    }

    #[test]
    fn settings_stay_unsaved_until_the_pad_confirms_them() {
        let mut s = KeysState::default();
        s.adopt(&config(pad(500, 500)), 2);
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 200), pad(500, 500), 2);

        // Refused, or the daemon went away: the edit and Save are still there
        s.saving = s.edit;
        s.save_finished(false);
        assert!(s.dirty);
        s.adopt(&config(pad(500, 500)), 2);
        assert_eq!(s.edit.unwrap()[0].actuation, 200);

        // Confirmed: nothing left to save
        s.saving = s.edit;
        s.save_finished(true);
        assert!(!s.dirty);

        // An edit made while the save was on its way is not covered by it
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 300), pad(200, 200), 2);
        s.saving = s.edit;
        s.edit_settings(KeysMessage::Set(0, Field::Actuation, 350), pad(200, 200), 2);
        s.save_finished(true);
        assert!(s.dirty);
    }

    /// Deterministic noise with sd ~5.6 counts, like the V1.1 bench at rest
    fn noise(seed: &mut u32) -> f32 {
        let mut sum = 0i32;
        for _ in 0..6 {
            *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            sum += ((*seed >> 24) & 7) as i32;
        }
        (sum - 21) as f32
    }

    fn sd(v: &[f32]) -> f32 {
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    #[test]
    fn smoothing_removes_rest_noise() {
        let t0 = std::time::Instant::now();
        let step = std::time::Duration::from_millis(20);
        let mut f = OneEuro::default();
        let mut seed = 1;
        let (mut raw, mut out) = (vec![], vec![]);
        for i in 0..300 {
            let x = 2086.0 + noise(&mut seed);
            let y = f.filter(x, t0 + step * i);
            if i >= 30 {
                raw.push(x);
                out.push(y);
            }
        }
        assert!(
            sd(&out) < sd(&raw) * 0.3,
            "raw sd {} shown sd {}",
            sd(&raw),
            sd(&out)
        );
    }

    #[test]
    fn smoothing_follows_a_fast_press_within_a_few_readings() {
        let t0 = std::time::Instant::now();
        let step = std::time::Duration::from_millis(20);
        let mut f = OneEuro::default();
        for i in 0..50 {
            f.filter(2086.0, t0 + step * i);
        }
        // A full press arrives between two readings: a 450-count step
        let shown: Vec<f32> = (50..54)
            .map(|i| f.filter(2536.0, t0 + step * i) - 2086.0)
            .collect();
        assert!(shown[0] > 450.0 * 0.4, "first reading shows {}", shown[0]);
        assert!(shown[2] > 450.0 * 0.85, "third reading shows {}", shown[2]);
    }

    #[test]
    fn a_still_key_is_drawn_perfectly_still() {
        let mut s = KeysState::default();
        let t0 = std::time::Instant::now();
        let f0 = iced::time::Instant::now();
        let reading = std::time::Duration::from_millis(20);
        let frame = std::time::Duration::from_micros(16_667);
        let mut seed = 7;
        let mut drawn = vec![];
        // 10 s at rest: readings at 50/s, frames at 60/s
        for i in 0..500u32 {
            let raw = (2086.0 + noise(&mut seed)) as u32;
            s.take_sample(
                Some(HeLiveSample {
                    key1_raw: raw,
                    ..Default::default()
                }),
                t0 + reading * i,
            );
            s.advance(f0 + frame * (i * 6 / 5));
            if i >= 100 {
                drawn.push(s.drawn[0].unwrap());
            }
        }
        let (lo, hi) = drawn
            .iter()
            .fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
        assert!(hi - lo < 0.5, "still key moved {} counts", hi - lo);
    }

    #[test]
    fn the_drawing_snaps_to_the_real_depth_when_the_pad_presses() {
        let mut s = KeysState::default();
        let t0 = std::time::Instant::now();
        let reading = std::time::Duration::from_millis(20);
        let sample = |raw: u32, down: bool| HeLiveSample {
            key2_raw: raw,
            key2_down: down,
            ..Default::default()
        };
        for i in 0..20 {
            s.take_sample(Some(sample(2087, false)), t0 + reading * i);
        }
        s.advance(iced::time::Instant::now());
        // A fast press: the pad reports down at 2191 on the next reading
        s.take_sample(Some(sample(2191, true)), t0 + reading * 20);
        assert_eq!(
            s.drawn[1],
            Some(2191.0),
            "drawn at the real depth when it presses"
        );
        assert_eq!(s.held[1], Some(2191.0));
        // Without an edge, a jump is smoothed as before
        s.take_sample(Some(sample(2400, true)), t0 + reading * 21);
        assert!(s.smooth[1].value.unwrap() < 2400.0);
    }

    #[test]
    fn jitter_suppression_still_follows_a_press_closely() {
        let mut h = 2086.0;
        for v in [2090.0, 2083.0, 2091.0] {
            h = hold(h, v);
        }
        assert_eq!(h, 2086.0, "noise inside the dead zone is ignored");
        h = hold(h, 2536.0);
        assert_eq!(
            h,
            2536.0 - HOLD_COUNTS,
            "a press is followed to within the dead zone"
        );
    }

    #[test]
    fn frames_are_needed_only_while_a_stem_moves() {
        let mut s = KeysState::default();
        assert!(!s.is_animating(), "nothing to draw");
        let t0 = iced::time::Instant::now();
        let frame = std::time::Duration::from_micros(16_667);
        s.smooth[0].value = Some(2086.0);
        assert!(s.is_animating(), "a first reading to draw");
        s.advance(t0);
        assert!(!s.is_animating(), "drawn where it is");
        // Noise inside the dead zone moves nothing
        s.smooth[0].value = Some(2090.0);
        assert!(!s.is_animating());
        // A press glides, then settles
        s.smooth[0].value = Some(2536.0);
        assert!(s.is_animating());
        let mut i = 1;
        while s.is_animating() {
            s.advance(t0 + frame * i);
            i += 1;
            assert!(i < 60, "settles within a second");
        }
        assert_eq!(s.drawn[0], s.held[0], "settled exactly on the reading");
        // Paused (a map): one frame clears the stem, then nothing moves
        s.take_sample(None, std::time::Instant::now());
        assert!(s.is_animating());
        s.advance(t0 + frame * i);
        assert!(!s.is_animating());
    }

    #[test]
    fn drawn_stem_glides_without_jumping_and_catches_up() {
        let mut s = KeysState::default();
        let t0 = iced::time::Instant::now();
        let frame = std::time::Duration::from_micros(16_667);
        s.smooth[0].value = Some(2086.0);
        s.advance(t0);
        assert_eq!(s.drawn[0], Some(2086.0), "starts where the reading is");
        s.smooth[0].value = Some(2536.0);
        s.advance(t0 + frame);
        let first = s.drawn[0].unwrap() - 2086.0;
        assert!(
            first > 0.0 && first < 450.0 * 0.6,
            "one frame moves part way: {first}"
        );
        for i in 2..=6 {
            s.advance(t0 + frame * i);
        }
        assert!(
            s.drawn[0].unwrap() - 2086.0 > 450.0 * 0.95,
            "caught up within 100 ms"
        );
    }

    #[test]
    fn rapid_trigger_and_continuous_modes() {
        let mut s = KeysState::default();
        let p = pad(500, 500);
        s.adopt(&config(p), 2);
        // Continuous does nothing while rapid trigger is off
        s.edit_settings(KeysMessage::Continuous(0, true), p, 2);
        assert_eq!(s.edit.unwrap()[0].rt_mode, HeRtMode::Off);
        s.edit_settings(KeysMessage::RapidTrigger(0, true), p, 2);
        assert_eq!(s.edit.unwrap()[0].rt_mode, HeRtMode::Normal);
        s.edit_settings(KeysMessage::Continuous(0, true), p, 2);
        assert_eq!(s.edit.unwrap()[1].rt_mode, HeRtMode::Continuous);
        // Switching rapid trigger off and on again keeps its last mode only while on
        s.edit_settings(KeysMessage::RapidTrigger(0, false), p, 2);
        assert_eq!(s.edit.unwrap()[0].rt_mode, HeRtMode::Off);
        // Simple sensitivity sets press and release together
        s.edit_settings(KeysMessage::Set(0, Field::Sensitivity, 120), p, 2);
        let e = s.edit.unwrap()[0];
        assert_eq!((e.rt_press, e.rt_release), (120, 120));
    }
}
