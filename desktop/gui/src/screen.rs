//! The Screen page: the pad's display, what its touchscreen swipes do, and
//! the animation each grade plays. All of it is the pad's settings, sent by
//! the save bar this page shares with Keys. What is drawn on the screen is
//! the Designer's.

use crate::theme::{caption, heading, muted};
use crate::widgets::{help, pad_section, section, with_save_bar};
use crate::{theme, App, Message, Page};
use iced::widget::{button, checkbox, column, container, pick_list, row, slider, text, Space};
use iced::{Alignment, Element, Length};
use opad_model::result_anim::{self, Trigger};
use opad_model::swipe::{free_keys, swipe_choices, FreeKey, SwipeChoice, SwipeDir};

/// A result animation as the pickers list it, by id
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimChoice(pub u32);

impl std::fmt::Display for AnimChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&result_anim::name(self.0))
    }
}

fn anim_choices() -> Vec<AnimChoice> {
    std::iter::once(result_anim::NONE)
        .chain(result_anim::BUILTINS.iter().map(|(id, _)| *id))
        .map(AnimChoice)
        .collect()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let content = column![
        heading("Screen"),
        muted("The pad's display, its touchscreen and the result animations.").size(14),
        pad_section(app, "Display", || display(app)),
        pad_section(app, "Touchscreen", || touchscreen(app)),
        pad_section(app, "Result animations", || result_animations(app)),
        section(
            "Layout",
            row![
                muted("What the screen shows, and where, is edited in the Designer.")
                    .size(14)
                    .width(Length::Fill),
                button(text("Edit the layout").size(14))
                    .padding([8, 18])
                    .style(theme::secondary)
                    .on_press(Message::Navigate(Page::Designer)),
            ]
            .align_y(Alignment::Center),
        ),
    ]
    .spacing(14);
    with_save_bar(app, content.into())
}

/// The brightness slider: the pad takes 0, but a black screen is not
/// offered here
pub const BRIGHTNESS_SLIDER: std::ops::RangeInclusive<u32> =
    10..=*opad_model::BRIGHTNESS_RANGE.end();
/// The sleep slider, in whole minutes; "Never" is a checkbox beside it.
/// opadctl can set other times the pad takes, shown in seconds.
pub const SLEEP_SLIDER: std::ops::RangeInclusive<u32> = 60..=3600;
pub const HZ_SLIDER: std::ops::RangeInclusive<u32> = opad_model::GAMEPLAY_HZ_RANGE;

/// The screen sleep as the page reads it
pub fn sleep_label(seconds: u32) -> String {
    if seconds == opad_model::DISPLAY_SLEEP_NEVER {
        "Never".to_string()
    } else if seconds.is_multiple_of(60) {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

fn display(app: &App) -> Element<'_, Message> {
    let never = app.form.draft.display_sleep_seconds == opad_model::DISPLAY_SLEEP_NEVER;
    let mut sleep = column![row![
        caption("SLEEP AFTER"),
        Space::new().width(Length::Fill),
        text(sleep_label(app.form.draft.display_sleep_seconds)).size(14)
    ]]
    .spacing(8);
    if !never {
        sleep = sleep.push(
            slider(
                SLEEP_SLIDER,
                app.form.draft.display_sleep_seconds,
                Message::SleepSeconds,
            )
            .step(60u32),
        );
    }
    sleep = sleep.push(
        checkbox(never)
            .label("Never")
            .on_toggle(Message::SleepNever),
    );
    sleep = sleep.push(help(
        "The screen turns off after this long without a key press or a touch.",
    ));
    column![
        column![
            row![
                caption("BRIGHTNESS"),
                Space::new().width(Length::Fill),
                text(format!("{}%", app.form.draft.brightness)).size(14)
            ],
            slider(
                BRIGHTNESS_SLIDER,
                app.form.draft.brightness,
                Message::Brightness
            ),
        ]
        .spacing(8),
        sleep,
        column![
            row![
                caption("SCREEN UPDATES DURING A MAP"),
                Space::new().width(Length::Fill),
                text(format!("{} per second", app.form.draft.gameplay_display_hz)).size(14)
            ],
            slider(
                HZ_SLIDER,
                app.form.draft.gameplay_display_hz,
                Message::GameplayDisplayHz
            ),
            help("How often pp, progress and hit counts are refreshed while you play."),
        ]
        .spacing(8),
    ]
    .spacing(18)
    .into()
}

fn touchscreen(app: &App) -> Element<'_, Message> {
    // One direction's action, and the key when that action is "Other key"
    let swipe_select = |label: &'static str, dir: SwipeDir| {
        let setting = app.form.draft.swipe(dir);
        let choice = setting.choice();
        let mut col = column![
            caption(label),
            pick_list(swipe_choices(), Some(choice), move |c| {
                Message::Swipe(dir, c)
            })
            .width(Length::Fill)
            .padding(10),
        ]
        .spacing(6)
        .width(Length::FillPortion(1));
        if choice == SwipeChoice::OtherKey {
            let current = free_keys().into_iter().find(|k| *k == FreeKey(setting.key));
            col = col.push(
                pick_list(free_keys(), current, move |k| Message::SwipeKey(dir, k))
                    .placeholder("Choose a key")
                    .width(Length::Fill)
                    .padding(10),
            );
        }
        col
    };
    column![
        help(
            "During a map a resting finger is Quick Retry and swipes do nothing. Outside a \
             map each swipe does what you pick here."
        ),
        // Laid out as the swipes go: up on top, down below, left and right
        // either side of the pad
        column![
            row![
                Space::new().width(Length::FillPortion(1)),
                swipe_select("SWIPE UP", SwipeDir::Up),
                Space::new().width(Length::FillPortion(1)),
            ]
            .spacing(16),
            row![
                swipe_select("SWIPE LEFT", SwipeDir::Left),
                container(muted("Pad").size(14)).center_x(Length::FillPortion(1)),
                swipe_select("SWIPE RIGHT", SwipeDir::Right),
            ]
            .spacing(16)
            .align_y(Alignment::Center),
            row![
                Space::new().width(Length::FillPortion(1)),
                swipe_select("SWIPE DOWN", SwipeDir::Down),
                Space::new().width(Length::FillPortion(1)),
            ]
            .spacing(16),
        ]
        .spacing(12),
        help(
            "Volume goes to osu! while osu! is in use and to the system otherwise. While \
             osu! is not connected, every touch is Quick Retry."
        ),
    ]
    .spacing(14)
    .into()
}

fn result_animations(app: &App) -> Element<'_, Message> {
    // One grade's animation, and a button that plays it on the pad now
    let anim_cell = |trigger: Trigger| {
        let id = app.form.draft.result_animations.get(trigger);
        let play = button(text("Play").size(13))
            .style(theme::secondary)
            .padding(10)
            .on_press_maybe(
                (id != result_anim::NONE).then_some(Message::PreviewAnimation(trigger)),
            );
        column![
            caption(trigger.label()),
            row![
                pick_list(anim_choices(), Some(AnimChoice(id)), move |c| {
                    Message::ResultAnimation(trigger, c)
                })
                .width(Length::Fill)
                .padding(10),
                play,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(6)
        .width(Length::FillPortion(1))
    };
    column![
        help(
            "Played on the pad when osu! shows the results of your own play, for the grade \
             you got. Play shows one on the pad now."
        ),
        row![
            anim_cell(Trigger::SS),
            anim_cell(Trigger::S),
            anim_cell(Trigger::A)
        ]
        .spacing(16),
        row![
            anim_cell(Trigger::B),
            anim_cell(Trigger::C),
            anim_cell(Trigger::D)
        ]
        .spacing(16),
    ]
    .spacing(14)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_reads_never_for_zero_and_minutes_or_seconds_otherwise() {
        assert_eq!(sleep_label(0), "Never");
        assert_eq!(sleep_label(600), "10 min");
        assert_eq!(sleep_label(30), "30 s");
    }

    /// The sliders stay inside what the pad accepts (D4-14)
    #[test]
    fn the_sliders_stay_inside_the_models_ranges() {
        use opad_model::{BRIGHTNESS_RANGE, DISPLAY_SLEEP_RANGE, GAMEPLAY_HZ_RANGE};
        let inside = |gui: &std::ops::RangeInclusive<u32>,
                      model: &std::ops::RangeInclusive<u32>| {
            model.contains(gui.start()) && model.contains(gui.end())
        };
        assert!(inside(&BRIGHTNESS_SLIDER, &BRIGHTNESS_RANGE));
        assert!(inside(&SLEEP_SLIDER, &DISPLAY_SLEEP_RANGE));
        assert!(inside(&HZ_SLIDER, &GAMEPLAY_HZ_RANGE));
        let mut config = opad_model::DeviceConfig {
            display_sleep_seconds: opad_model::DISPLAY_SLEEP_NEVER,
            ..Default::default()
        };
        assert!(
            config.validate().is_ok(),
            "Never is a setting the pad takes"
        );
        config.display_sleep_seconds = DISPLAY_SLEEP_RANGE.end() + 1;
        assert!(config.validate().is_err());
    }
}
