//! The pages, their tabs, and the names a link or `--page` opens them by

use crate::{settings, troubleshooting};

pub fn parse_page_arg() -> Option<Target> {
    let args: Vec<String> = std::env::args().collect();
    for i in 0..args.len() {
        if (args[i] == "--page" || args[i] == "-p") && i + 1 < args.len() {
            return Target::from_token(&args[i + 1]);
        }
    }
    None
}

/// The sidebar's pages. What used to be pages of their own are tabs now:
/// Logs and the test tools under Troubleshooting, About under Settings, and
/// the Hall Effect calibration inside Keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    Stats,
    /// Bindings, key feel (Hall Effect), wiring
    Keys,
    /// The pad's display, touchscreen and result animations
    Screen,
    Designer,
    /// This pad, its counters and backups
    Pad,
    /// The PC app only: startup, updates, the osu! connection, about
    Settings,
    Troubleshooting,
}

/// The part of a page a link or a `--page` name opens
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    /// The page as it was left
    Any,
    Settings(settings::Tab),
    Trouble(troubleshooting::Tab),
    /// Keys, with the Hall Effect calibration open
    Calibration,
}

/// Where a link, the tray or a `--page` name goes: a page and, when it
/// matters, the tab on it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub page: Page,
    pub section: Section,
}

impl Page {
    /// The sidebar, top to bottom: what you look at while playing, what you
    /// set on the pad, and the PC app itself
    pub const GROUPS: [(&'static str, &'static [(Page, &'static str)]); 3] = [
        (
            "Play",
            &[(Page::Dashboard, "Dashboard"), (Page::Stats, "Stats")],
        ),
        (
            "Your pad",
            &[
                (Page::Keys, "Keys"),
                (Page::Screen, "Screen"),
                (Page::Designer, "Designer"),
                (Page::Pad, "Pad"),
            ],
        ),
        (
            "App",
            &[
                (Page::Settings, "Settings"),
                (Page::Troubleshooting, "Troubleshooting"),
            ],
        ),
    ];

    /// Pages that edit the pad's settings and share the save bar
    pub fn edits_pad_settings(self) -> bool {
        matches!(self, Page::Keys | Page::Screen)
    }

    pub const fn at(self) -> Target {
        Target {
            page: self,
            section: Section::Any,
        }
    }
}

impl Target {
    pub const UPDATES: Target = Target {
        page: Page::Settings,
        section: Section::Settings(settings::Tab::Updates),
    };
    pub const OSU: Target = Target {
        page: Page::Settings,
        section: Section::Settings(settings::Tab::Osu),
    };
    pub const LOGS: Target = Target {
        page: Page::Troubleshooting,
        section: Section::Trouble(troubleshooting::Tab::Logs),
    };
    pub const CALIBRATION: Target = Target {
        page: Page::Keys,
        section: Section::Calibration,
    };

    /// `--page` names and their aliases. The first name for each target is
    /// the token a second launch sends to the running instance, so both ends
    /// of the single-instance handoff read this one table. Names from before
    /// the pages were regrouped (`device`, `logs`, `about`, `diagnostics`)
    /// still open where their content went: the daemon and people's shortcuts
    /// use them.
    pub(crate) const TOKENS: [(&'static str, Target); 31] = {
        use settings::Tab as S;
        use troubleshooting::Tab as T;
        const fn on(page: Page, section: Section) -> Target {
            Target { page, section }
        }
        [
            ("dashboard", Page::Dashboard.at()),
            ("stats", Page::Stats.at()),
            ("kpm", Page::Stats.at()),
            // What the tap rate was called before KPM
            ("ppm", Page::Stats.at()),
            ("keys", Page::Keys.at()),
            ("rapid-trigger", Page::Keys.at()),
            // The daemon opens this for a Hall Effect pad that needs calibrating
            ("calibrate", Target::CALIBRATION),
            ("calibration", Target::CALIBRATION),
            ("screen", Page::Screen.at()),
            ("display", Page::Screen.at()),
            ("designer", Page::Designer.at()),
            ("pad", Page::Pad.at()),
            ("device", Page::Pad.at()),
            ("settings", Page::Settings.at()),
            ("general", on(Page::Settings, Section::Settings(S::General))),
            ("updates", Target::UPDATES),
            ("osu", Target::OSU),
            ("tosu", Target::OSU),
            ("about", on(Page::Settings, Section::Settings(S::About))),
            ("license", on(Page::Settings, Section::Settings(S::About))),
            ("licenses", on(Page::Settings, Section::Settings(S::About))),
            ("troubleshooting", Page::Troubleshooting.at()),
            ("diagnostics", Page::Troubleshooting.at()),
            ("logs", Target::LOGS),
            ("monitor", Target::LOGS),
            (
                "key-test",
                on(Page::Troubleshooting, Section::Trouble(T::KeyTest)),
            ),
            (
                "test",
                on(Page::Troubleshooting, Section::Trouble(T::KeyTest)),
            ),
            (
                "testing",
                on(Page::Troubleshooting, Section::Trouble(T::KeyTest)),
            ),
            (
                "board-test",
                on(Page::Troubleshooting, Section::Trouble(T::BoardTest)),
            ),
            (
                "connection",
                on(Page::Troubleshooting, Section::Trouble(T::Connection)),
            ),
            (
                "report",
                on(Page::Troubleshooting, Section::Trouble(T::Report)),
            ),
        ]
    };

    pub fn from_token(token: &str) -> Option<Target> {
        let token = token.to_lowercase();
        Self::TOKENS
            .iter()
            .find(|(name, _)| *name == token)
            .map(|(_, target)| *target)
    }

    pub fn token(self) -> &'static str {
        Self::TOKENS
            .iter()
            .find(|(_, target)| *target == self)
            .or_else(|| Self::TOKENS.iter().find(|(_, t)| t.page == self.page))
            .map(|(name, _)| *name)
            .expect("every page has a token")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_token_round_trips() {
        for (_, pages) in Page::GROUPS {
            for (page, _) in pages {
                let token = page.at().token();
                assert_eq!(Target::from_token(token), Some(page.at()), "{page:?}");
            }
        }
        for (name, target) in Target::TOKENS {
            assert_eq!(Target::from_token(name), Some(target), "{name}");
            // What a second launch sends reaches the same place
            assert_eq!(Target::from_token(target.token()), Some(target), "{name}");
        }
        assert_eq!(Target::from_token("LOGS"), Some(Target::LOGS));
        assert_eq!(Target::from_token("nowhere"), None);
    }

    #[test]
    fn names_from_before_the_regrouping_open_where_their_content_went() {
        use settings::Tab as S;
        use troubleshooting::Tab as T;
        let at = |name: &str| Target::from_token(name).unwrap();
        assert_eq!(at("device").page, Page::Pad);
        assert_eq!(at("monitor"), Target::LOGS);
        assert_eq!(at("logs").section, Section::Trouble(T::Logs));
        assert_eq!(at("diagnostics").page, Page::Troubleshooting);
        assert_eq!(at("testing").section, Section::Trouble(T::KeyTest));
        assert_eq!(at("about").section, Section::Settings(S::About));
        assert_eq!(at("licenses").section, Section::Settings(S::About));
        assert_eq!(at("updates"), Target::UPDATES);
        assert_eq!(at("ppm").page, Page::Stats);
        assert_eq!(at("rapid-trigger").page, Page::Keys);
        // What the daemon launches for a pad that needs calibrating
        assert_eq!(at("calibrate"), Target::CALIBRATION);
        assert_eq!(at("calibration"), Target::CALIBRATION);
        assert_eq!(Target::CALIBRATION.token(), "calibrate");
    }
}
