//! Screen layout model for the OPad display.
//!
//! Mirrors `ui_layout_t` / `ui_widget_t` in `firmware/main/ui/core/ui_core.h`; the numeric values
//! of every enum are wire format. `validate` applies the same rules as the firmware's
//! `ui_layout_validate`, so the GUI can report problems before anything reaches the pad.

use opad_model::ui_source;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SCREEN_W: i16 = 320;
pub const SCREEN_H: i16 = 240;
pub const MAX_WIDGETS: usize = 32;
/// Byte limits without the NUL terminator
pub const LABEL_MAX_BYTES: usize = 31;
pub const SUFFIX_MAX_BYTES: usize = 11;
pub const DECIMALS_DEFAULT: u8 = 0xFF;

pub const FLAG_BG_FILL: u8 = 0x01;
pub const FLAG_HIDE_WHEN_EMPTY: u8 = 0x02;
pub const FLAG_BORDER: u8 = 0x04;
/// Key card only: show that key's current tap rate (KPM) in the card
pub const FLAG_KEY_RATE: u8 = 0x08;
/// Tap rate values (and a key card's rate): keys per second instead of per
/// minute. Firmware predating it ignores the bit and shows keys per minute.
pub const FLAG_PER_SECOND: u8 = 0x10;

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $value:literal, $label:literal;)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),* }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),*];

            pub fn to_wire(self) -> u8 {
                match self { $($name::$variant => $value),* }
            }

            pub fn from_wire(value: u8) -> Option<Self> {
                match value { $($value => Some($name::$variant),)* _ => None }
            }

            pub fn label(self) -> &'static str {
                match self { $($name::$variant => $label),* }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.label())
            }
        }
    };
}

wire_enum!(
    /// `ui_screen_id_t`
    Screen {
        Idle = 0, "Idle";
        Playing = 1, "Playing";
    }
);

wire_enum!(
    /// `ui_widget_kind_t`
    WidgetKind {
        Text = 0, "Text";
        Progress = 1, "Progress bar";
        KeyCard = 2, "Key card";
        StatusDot = 3, "Status dot";
        Rect = 4, "Rectangle";
        Grade = 5, "Grade";
    }
);

wire_enum!(
    /// `ui_font_id_t` (LVGL Montserrat sizes)
    Font {
        Px12 = 0, "12 px";
        Px14 = 1, "14 px";
        Px16 = 2, "16 px";
        Px20 = 3, "20 px";
        Px24 = 4, "24 px";
        Px32 = 5, "32 px";
        Px48 = 6, "48 px";
    }
);

wire_enum!(
    /// `ui_align_t`
    Align {
        Left = 0, "Left";
        Center = 1, "Center";
        Right = 2, "Right";
    }
);

/// The unit a widget shows a tap rate in (`FLAG_PER_SECOND`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TapRateUnit {
    /// Keys per minute, what the daemon sends
    Kpm,
    /// Keys per second, KPM / 60
    Kps,
}

impl TapRateUnit {
    pub const ALL: [TapRateUnit; 2] = [TapRateUnit::Kpm, TapRateUnit::Kps];

    /// The word on screen: "KPM" or "KPS"
    pub fn abbreviation(self) -> &'static str {
        match self {
            TapRateUnit::Kpm => "KPM",
            TapRateUnit::Kps => "KPS",
        }
    }
}

impl std::fmt::Display for TapRateUnit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            TapRateUnit::Kpm => "KPM (keys per minute)",
            TapRateUnit::Kps => "KPS (keys per second)",
        })
    }
}

/// A daemon tap rate source, in KPM on the wire. Same set as
/// `ui_source_is_tap_rate` in the firmware. Not `pad.kps`, which the pad
/// counts itself, per second.
pub fn is_tap_rate(source: u8) -> bool {
    matches!(
        source,
        ui_source::PLAY_PPM..=ui_source::PLAY_K2_PPM_PEAK
            | ui_source::HISTORY_PPM_AVG..=ui_source::HISTORY_K2_PPM_PEAK
            | ui_source::PLAY_PPM_SONG..=ui_source::HISTORY_PPM_SONG_PEAK
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Widget {
    pub kind: WidgetKind,
    /// `ui_source_t` id (0 = static text), see `opad_model::ui_source`
    pub source: u8,
    pub font: Font,
    pub align: Align,
    pub x: i16,
    pub y: i16,
    pub w: i16,
    pub h: i16,
    /// Colors as 0xRRGGBB
    pub fg: u32,
    pub bg: u32,
    pub accent: u32,
    pub radius: u8,
    /// `DECIMALS_DEFAULT` uses the source's default precision
    pub decimals: u8,
    pub flags: u8,
    pub label: String,
    pub suffix: String,
}

impl Widget {
    /// A reasonable starting widget of a kind, placed near the screen center
    pub fn new(kind: WidgetKind) -> Self {
        let mut w = Widget {
            kind,
            source: 0,
            font: Font::Px16,
            align: Align::Center,
            x: 110,
            y: 100,
            w: 100,
            h: 24,
            fg: 0xFFFFFF,
            bg: 0x1B1B28,
            accent: 0xFF66AA,
            radius: 0,
            decimals: DECIMALS_DEFAULT,
            flags: 0,
            label: String::new(),
            suffix: String::new(),
        };
        match kind {
            WidgetKind::Text => w.label = "Text".into(),
            WidgetKind::Progress => {
                w.source = ui_source::MAP_PROGRESS;
                w.x = 60;
                w.w = 200;
                w.h = 8;
                w.radius = 4;
            }
            WidgetKind::KeyCard => {
                w.source = ui_source::PAD_K1_MAP;
                w.font = Font::Px24;
                w.w = 144;
                w.h = 52;
                w.radius = 12;
                w.flags = FLAG_BORDER;
                w.label = "K1".into();
            }
            WidgetKind::StatusDot => {
                w.source = ui_source::STATUS_TOSU;
                w.font = Font::Px14;
                w.w = 64;
                w.h = 22;
                w.fg = 0x8C8CA6;
                w.bg = 0x3A3A4C;
                w.accent = 0x44DD88;
                w.label = "tosu".into();
            }
            WidgetKind::Rect => {
                w.w = 120;
                w.h = 40;
                w.radius = 12;
            }
            WidgetKind::Grade => {
                w.source = ui_source::PLAY_GRADE;
                w.font = Font::Px24;
                w.h = 28;
            }
        }
        w
    }

    pub fn has_flag(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }

    pub fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    /// Whether the widget draws a tap rate, so the unit applies to it
    pub fn shows_tap_rate(&self) -> bool {
        match self.kind {
            WidgetKind::KeyCard => self.has_flag(FLAG_KEY_RATE),
            WidgetKind::Text | WidgetKind::Grade => is_tap_rate(self.source),
            _ => false,
        }
    }

    pub fn tap_rate_unit(&self) -> TapRateUnit {
        if self.has_flag(FLAG_PER_SECOND) {
            TapRateUnit::Kps
        } else {
            TapRateUnit::Kpm
        }
    }

    /// Switch the unit, and the unit word the label or suffix carries with
    /// it ("AVG KPM" becomes "AVG KPS"; the old "PPM" counts as KPM)
    pub fn set_tap_rate_unit(&mut self, unit: TapRateUnit) {
        self.set_flag(FLAG_PER_SECOND, unit == TapRateUnit::Kps);
        for text in [&mut self.label, &mut self.suffix] {
            *text = replace_unit_word(text, unit.abbreviation());
        }
    }

    pub fn contains(&self, x: i16, y: i16) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    /// Moves the widget the least needed to keep at least 4 px of it on the
    /// screen, and its position inside what [`Layout::validate`] accepts.
    /// Dragging, nudging and duplicating all go through this (D5-09).
    pub fn clamp_to_screen(&mut self) {
        const VISIBLE: i16 = 4;
        let x_min = (VISIBLE - self.w).max(-SCREEN_W);
        let y_min = (VISIBLE - self.h).max(-SCREEN_H);
        self.x = self.x.clamp(x_min, SCREEN_W - VISIBLE);
        self.y = self.y.clamp(y_min, SCREEN_H - VISIBLE);
    }
}

/// `text` with each whole word KPM, PPM or KPS (any case) replaced by `unit`
fn replace_unit_word(text: &str, unit: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if ["KPM", "PPM", "KPS"]
            .iter()
            .any(|u| word.eq_ignore_ascii_case(u))
        {
            out.push_str(unit);
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub background: u32,
    /// Drawn in order: later widgets are on top
    pub widgets: Vec<Widget>,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LayoutError {
    #[error("too many widgets ({0}, max {MAX_WIDGETS})")]
    TooManyWidgets(usize),
    #[error("widget {index}: {reason}")]
    Widget { index: usize, reason: String },
}

impl Layout {
    /// Same rules as `ui_layout_validate` in the firmware
    pub fn validate(&self) -> Result<(), LayoutError> {
        if self.widgets.len() > MAX_WIDGETS {
            return Err(LayoutError::TooManyWidgets(self.widgets.len()));
        }
        for (index, w) in self.widgets.iter().enumerate() {
            let fail = |reason: String| Err(LayoutError::Widget { index, reason });
            if w.source != 0 && source_info(w.source).is_none() {
                return fail(format!("unknown data source {}", w.source));
            }
            if w.w <= 0 || w.h <= 0 || w.w > 2 * SCREEN_W || w.h > 2 * SCREEN_H {
                return fail(format!("bad size {}x{}", w.w, w.h));
            }
            if w.x < -SCREEN_W || w.x > 2 * SCREEN_W || w.y < -SCREEN_H || w.y > 2 * SCREEN_H {
                return fail("position out of range".into());
            }
            if w.label.len() > LABEL_MAX_BYTES {
                return fail(format!("label longer than {} bytes", LABEL_MAX_BYTES));
            }
            if w.suffix.len() > SUFFIX_MAX_BYTES {
                return fail(format!("suffix longer than {} bytes", SUFFIX_MAX_BYTES));
            }
            // The pad keeps them as C strings: a NUL would end them there
            if w.label.contains('\0') || w.suffix.contains('\0') {
                return fail("text contains a NUL character".into());
            }
        }
        Ok(())
    }

    /// Whether a widget shows a tap rate per second, which firmware
    /// predating `FLAG_PER_SECOND` would show per minute instead
    pub fn uses_per_second(&self) -> bool {
        self.widgets
            .iter()
            .any(|w| w.has_flag(FLAG_PER_SECOND) && w.shows_tap_rate())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("layout serializes")
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

// ---- Data source catalog -------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceCategory {
    Static,
    Map,
    Play,
    Profile,
    Pad,
    History,
    Status,
}

impl SourceCategory {
    pub fn label(self) -> &'static str {
        match self {
            SourceCategory::Static => "Static text",
            SourceCategory::Map => "Map",
            SourceCategory::Play => "Live play",
            SourceCategory::Profile => "Profile & session",
            SourceCategory::Pad => "Pad",
            SourceCategory::History => "History",
            SourceCategory::Status => "Connection",
        }
    }
}

/// A data source as shown in the designer
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceInfo {
    pub id: u8,
    /// Stable firmware name, e.g. "play.pp"
    pub key: &'static str,
    pub category: SourceCategory,
}

impl SourceInfo {
    /// Human label: "play.pp_fc" -> "PP fc"
    pub fn label(&self) -> String {
        if self.id == 0 {
            return "None (static text)".into();
        }
        if let Some(label) = tap_rate_label(self.key) {
            return label.into();
        }
        let short = self.key.split_once('.').map_or(self.key, |(_, s)| s);
        let mut words: Vec<String> = short.split('_').map(str::to_string).collect();
        for word in &mut words {
            *word = match word.as_str() {
                "pp" | "ppm" | "ur" | "bpm" | "ar" | "cs" | "od" | "hp" | "kps" | "pc" => {
                    word.to_uppercase()
                }
                "k1" | "k2" => word.to_uppercase(),
                _ => word.clone(),
            };
        }
        let mut label = words.join(" ");
        if let Some(first) = label.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        label
    }
}

/// The tap rate sources in the words the pad and the Stats page use, in KPM
/// (keys per minute; the ids keep the old "ppm"). AVG is the song average and PEAK the fastest tapping (7 presses in a row), as
/// on the pad's panel; Best 10 s is the fastest 10 s of song, Live the key
/// cards' rate, and Tapping avg the average while tapping (breaks left out)
fn tap_rate_label(key: &str) -> Option<&'static str> {
    Some(match key {
        "play.ppm_song" | "history.ppm_song" => "AVG KPM",
        "play.ppm_song_peak" => "Best 10 s KPM",
        "history.ppm_song_peak" => "Best 10 s KPM",
        "play.ppm" => "Live KPM",
        "play.k1_ppm" => "K1 live KPM",
        "play.k2_ppm" => "K2 live KPM",
        "play.ppm_avg" | "history.ppm_avg" => "Tapping avg KPM",
        "play.k1_ppm_avg" | "history.k1_ppm_avg" => "K1 tapping avg KPM",
        "play.k2_ppm_avg" | "history.k2_ppm_avg" => "K2 tapping avg KPM",
        "play.ppm_peak" => "PEAK KPM",
        "play.k1_ppm_peak" => "K1 peak KPM",
        "play.k2_ppm_peak" => "K2 peak KPM",
        "history.ppm_peak" => "Best PEAK KPM",
        "history.k1_ppm_peak" => "K1 best peak KPM",
        "history.k2_ppm_peak" => "K2 best peak KPM",
        "history.period" => "Period",
        _ => return None,
    })
}

impl std::fmt::Display for SourceInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.id == 0 {
            f.write_str(&self.label())
        } else {
            write!(f, "{}: {}", self.category.label(), self.label())
        }
    }
}

pub const STATIC_SOURCE: SourceInfo = SourceInfo {
    id: 0,
    key: "none",
    category: SourceCategory::Static,
};

pub fn source_info(id: u8) -> Option<SourceInfo> {
    if id == 0 {
        return Some(STATIC_SOURCE);
    }
    ui_source::ALL
        .iter()
        .find(|(sid, _)| *sid == id)
        .map(|(id, key)| SourceInfo {
            id: *id,
            key,
            category: match key.split('.').next() {
                Some("map") => SourceCategory::Map,
                Some("play") => SourceCategory::Play,
                Some("profile" | "session" | "game") => SourceCategory::Profile,
                Some("pad") => SourceCategory::Pad,
                Some("history") => SourceCategory::History,
                _ => SourceCategory::Status,
            },
        })
}

/// Every source, static text first, in firmware id order
pub fn all_sources() -> Vec<SourceInfo> {
    std::iter::once(STATIC_SOURCE)
        .chain(ui_source::ALL.iter().filter_map(|(id, _)| source_info(*id)))
        // Internal press-state sources drive key cards, they are not useful on their own
        .filter(|s| !matches!(s.id, ui_source::PAD_K1_DOWN | ui_source::PAD_K2_DOWN))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limits are the pad's own (ui_core.h), so a layout this app
    /// accepts fits the pad
    #[test]
    fn limits_match_the_firmware() {
        const SRC: &str = include_str!("../../../../firmware/main/ui/core/ui_core.h");
        let define = |name: &str| -> usize {
            let prefix = format!("#define {name} ");
            let line = SRC
                .lines()
                .find(|l| l.starts_with(&prefix))
                .unwrap_or_else(|| panic!("ui_core.h defines {name}"));
            line[prefix.len()..]
                .split_whitespace()
                .next()
                .unwrap()
                .parse()
                .unwrap()
        };
        assert_eq!(MAX_WIDGETS, define("UI_MAX_WIDGETS"));
        // The C sizes include the NUL
        assert_eq!(LABEL_MAX_BYTES + 1, define("UI_LABEL_MAX"));
        assert_eq!(SUFFIX_MAX_BYTES + 1, define("UI_SUFFIX_MAX"));
    }

    /// D8-15: the pad's strings are C strings; a NUL inside one would cut it
    /// short there without a word, so it is refused
    #[test]
    fn a_label_with_an_interior_nul_is_refused() {
        let mut layout = Layout {
            background: 0,
            widgets: vec![Widget::new(WidgetKind::Text)],
        };
        layout.widgets[0].label = "AB\0CD".to_string();
        assert!(layout.validate().is_err());
        layout.widgets[0].label.clear();
        layout.widgets[0].suffix = "x\0".to_string();
        assert!(layout.validate().is_err());
    }

    /// Wherever a widget is put, clamping leaves part of it on screen and
    /// inside what validate accepts (D5-09)
    #[test]
    fn a_clamped_widget_stays_on_screen_and_valid() {
        for (x, y, w) in [
            (i16::MAX, i16::MAX, 40),
            (i16::MIN, i16::MIN, 40),
            (2000, -5, 2 * SCREEN_W),
            (-2000, 10, 2 * SCREEN_W),
        ] {
            let mut widget = Widget::new(WidgetKind::Text);
            widget.w = w;
            widget.x = x;
            widget.y = y;
            widget.clamp_to_screen();
            assert!(
                widget.x <= SCREEN_W - 4 && widget.x + widget.w >= 4,
                "{widget:?}"
            );
            assert!(
                widget.y <= SCREEN_H - 4 && widget.y + widget.h >= 4,
                "{widget:?}"
            );
            let layout = Layout {
                background: 0,
                widgets: vec![widget],
            };
            assert!(layout.validate().is_ok(), "{x},{y},{w}");
        }
        // One already on screen does not move
        let mut widget = Widget::new(WidgetKind::Text);
        let (x, y) = (widget.x, widget.y);
        widget.clamp_to_screen();
        assert_eq!((widget.x, widget.y), (x, y));
    }

    #[test]
    fn json_round_trip() {
        let layout = Layout {
            background: 0x0E0E16,
            widgets: WidgetKind::ALL.iter().map(|k| Widget::new(*k)).collect(),
        };
        assert_eq!(Layout::from_json(&layout.to_json()).unwrap(), layout);
        assert!(layout.validate().is_ok());
    }

    #[test]
    fn validation_matches_firmware_rules() {
        let mut layout = Layout {
            background: 0,
            widgets: vec![Widget::new(WidgetKind::Text)],
        };
        layout.widgets[0].w = 0;
        assert!(layout.validate().is_err());
        layout.widgets[0].w = 10;
        layout.widgets[0].label = "x".repeat(LABEL_MAX_BYTES + 1);
        assert!(layout.validate().is_err());
        layout.widgets[0].label.clear();
        layout.widgets[0].source = 42; // reserved id
        assert!(layout.validate().is_err());
        layout.widgets = vec![Widget::new(WidgetKind::Rect); MAX_WIDGETS + 1];
        assert_eq!(
            layout.validate(),
            Err(LayoutError::TooManyWidgets(MAX_WIDGETS + 1))
        );
    }

    #[test]
    fn source_labels() {
        assert_eq!(source_info(ui_source::PLAY_PP_FC).unwrap().label(), "PP fc");
        assert_eq!(
            source_info(ui_source::MAP_TITLE).unwrap().category,
            SourceCategory::Map
        );
        assert!(all_sources().iter().all(|s| s.id != ui_source::PAD_K1_DOWN));
    }

    #[test]
    fn tap_rate_sources() {
        let k1_avg = source_info(ui_source::PLAY_K1_PPM_AVG).unwrap();
        assert_eq!(k1_avg.label(), "K1 tapping avg KPM");
        assert_eq!(k1_avg.category, SourceCategory::Play);
        assert_eq!(
            source_info(ui_source::PLAY_PPM).unwrap().label(),
            "Live KPM"
        );
        let avg = source_info(ui_source::PLAY_PPM_SONG).unwrap();
        assert_eq!(avg.to_string(), "Live play: AVG KPM");
        let peak = source_info(ui_source::HISTORY_PPM_SONG_PEAK).unwrap();
        assert_eq!(peak.category, SourceCategory::History);
        assert_eq!(peak.to_string(), "History: Best 10 s KPM");
        assert_eq!(
            source_info(ui_source::PLAY_PPM_PEAK).unwrap().to_string(),
            "Live play: PEAK KPM"
        );
        // Every tap rate source has a written-out name
        for (id, key) in ui_source::ALL {
            if key.contains("ppm") {
                assert!(tap_rate_label(key).is_some(), "{id} {key}");
            }
        }
        assert_eq!(
            source_info(ui_source::HISTORY_PERIOD).unwrap().category,
            SourceCategory::History
        );
        // The tap rate set is exactly the per-minute sources the daemon sends
        for (id, key) in ui_source::ALL {
            assert_eq!(is_tap_rate(*id), key.contains("ppm"), "{id} {key}");
        }
    }

    #[test]
    fn tap_rate_unit_follows_the_flag_and_renames_the_unit_word() {
        let mut w = Widget::new(WidgetKind::Text);
        w.source = ui_source::PLAY_PPM_SONG;
        w.label = "AVG PPM ".into();
        w.suffix = " kpm".into();
        assert!(w.shows_tap_rate());
        assert_eq!(w.tap_rate_unit(), TapRateUnit::Kpm);

        w.set_tap_rate_unit(TapRateUnit::Kps);
        assert!(w.has_flag(FLAG_PER_SECOND));
        assert_eq!(w.label, "AVG KPS ");
        assert_eq!(w.suffix, " KPS");

        w.set_tap_rate_unit(TapRateUnit::Kpm);
        assert!(!w.has_flag(FLAG_PER_SECOND));
        assert_eq!(w.label, "AVG KPM ");
        // Words that only contain the letters stay
        assert_eq!(replace_unit_word("KPMs PPM/kps", "KPS"), "KPMs KPS/KPS");
    }

    #[test]
    fn per_second_counts_only_where_a_tap_rate_is_shown() {
        let mut card = Widget::new(WidgetKind::KeyCard);
        card.set_flag(FLAG_PER_SECOND, true);
        let mut layout = Layout {
            background: 0,
            widgets: vec![card],
        };
        // A key card without its rate, or pad.kps, shows no KPM to convert
        assert!(!layout.uses_per_second());
        layout.widgets[0].set_flag(FLAG_KEY_RATE, true);
        assert!(layout.uses_per_second());

        let mut kps = Widget::new(WidgetKind::Text);
        kps.source = ui_source::PAD_KPS;
        kps.set_flag(FLAG_PER_SECOND, true);
        assert!(!kps.shows_tap_rate());
    }
}
