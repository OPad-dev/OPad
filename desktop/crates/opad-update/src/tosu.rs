//! The bundled tosu updater (§U-1).
//!
//! **What "stable" means here, written down so it is not reinterpreted later:**
//! the newest tosu GitHub release with `prerelease == false` and
//! `draft == false`. Nothing else is stable, whatever its version number looks
//! like.
//!
//! **What this code actually installs, and why it is not that query.** §U-0.3
//! forbids trusting an artifact because it arrived over HTTPS from GitHub, and
//! tosu's binaries are not ours to sign. So a tosu version becomes installable
//! only once it appears in our own signed release manifest, with a SHA-256 we
//! put there. Meeting §U-1's "within a day of a new stable release" is
//! therefore a release-automation duty: watch upstream for a release matching
//! the definition above, record it, re-sign the manifest. The daemon's side of
//! that promise is checking daily, which it does.
//!
//! **We only ever update a tosu we own** (§T-2). A tosu on `$PATH`, one the
//! user pointed `$OPAD_TOSU_PATH` at, or one a package manager installed is
//! reported and left alone — replacing it would desynchronise dpkg/rpm/pacman
//! and overwrite a choice the user made deliberately.

use crate::download::{stage_bytes, write_atomic};
use crate::manifest::{Artifact, ReleaseManifest, TOSU};
use crate::origin::InstallOrigin;
use crate::version::is_newer;
use crate::{DeferReason, UpdateError};
use opad_model::paths;
use std::path::{Path, PathBuf};

/// Records the version we installed, so the next check knows what is on disk.
/// tosu's own `--version` is not relied on: the answer must be available
/// without executing a binary we are about to replace.
pub const VERSION_FILE: &str = "VERSION";
/// The §T-3 notice, rewritten on every swap so a self-updated install stays
/// compliant instead of citing the version it originally shipped with.
pub const NOTICE_FILE: &str = "NOTICE";
/// Our build revision of the installed upstream version (`tosu-v4.26.2-r2`
/// is revision 2). Absent means 0: the tosu the app package bundled.
pub const REVISION_FILE: &str = "REVISION";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TosuAction {
    /// Nothing to do
    UpToDate { version: String },
    /// A newer tosu exists but this install must not touch the binary (§T-2)
    NotifyOnly {
        installed: String,
        available: String,
    },
    /// Wait; the reason is shown in the GUI
    Defer { reason: DeferReason },
    Install {
        from: String,
        to: String,
        /// Our build revision of `to`, recorded beside it
        revision: u32,
        artifact: Artifact,
    },
}

/// The whole decision, with no IO, so every branch is testable.
pub fn plan(
    manifest: &ReleaseManifest,
    installed: Option<&str>,
    installed_revision: u32,
    origin: InstallOrigin,
    target: &str,
    gate: Result<(), DeferReason>,
) -> Result<TosuAction, UpdateError> {
    let installed = installed.unwrap_or("").trim();
    // A feed without tosu is normal (no tosu release yet, or a rollout this
    // install is not in)
    let Some(component) = manifest.component(TOSU) else {
        return Ok(TosuAction::UpToDate {
            version: installed.to_string(),
        });
    };

    // Only a strictly newer version, or a rebuild of the same version with a
    // higher revision, is an update: a rolled-back feed must not downgrade,
    // and `v4.2.0` against `4.2.0` is cosmetic
    if !installed.is_empty() && !is_newer_build(component, installed, installed_revision) {
        return Ok(TosuAction::UpToDate {
            version: installed.to_string(),
        });
    }

    // Checked before the gate: "a newer version exists" is news the user
    // can act on even mid-map, and it changes nothing on disk.
    if !origin.owns_bundled_tosu() {
        // The package's own tosu build comes and goes with the package, and
        // records no revision: a rebuild of the same version (`-r1`) is not
        // news for it, only a newer upstream version is
        if !installed.is_empty() && !is_newer(&component.version, installed) {
            return Ok(TosuAction::UpToDate {
                version: installed.to_string(),
            });
        }
        return Ok(TosuAction::NotifyOnly {
            installed: installed.to_string(),
            available: component.version.clone(),
        });
    }

    if let Err(reason) = gate {
        return Ok(TosuAction::Defer { reason });
    }

    let artifact =
        manifest
            .artifact_for(TOSU, target, None)
            .ok_or_else(|| UpdateError::NoArtifact {
                component: TOSU.to_string(),
                target: "this platform",
            })?;

    Ok(TosuAction::Install {
        from: installed.to_string(),
        to: component.version.clone(),
        revision: component.revision,
        artifact: artifact.clone(),
    })
}

/// A newer upstream version, or the same one rebuilt with a higher revision
fn is_newer_build(
    component: &crate::manifest::Component,
    installed: &str,
    installed_revision: u32,
) -> bool {
    if is_newer(&component.version, installed) {
        return true;
    }
    let same_version = !is_newer(installed, &component.version);
    same_version && component.revision > installed_revision
}

/// The revision recorded next to the bundled binary; 0 when none is
pub fn installed_revision(bundled_dir: &Path) -> u32 {
    std::fs::read_to_string(bundled_dir.join(REVISION_FILE))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// The version recorded next to the bundled binary, if there is one
pub fn installed_version(bundled_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(bundled_dir.join(VERSION_FILE)).ok()?;
    let trimmed = text.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

pub fn bundled_dir() -> Result<PathBuf, UpdateError> {
    paths::bundled_tosu_dir().map_err(|e| {
        UpdateError::Io(std::io::Error::other(format!(
            "Cannot locate the bundled tosu directory: {e}"
        )))
    })
}

/// Writes the binary, its version and its §T-3 notice as one step.
///
/// The binary goes in first, and VERSION/NOTICE (each replaced atomically)
/// only once it is in place. If staging or the rename fails, the old tosu and
/// the VERSION naming it are untouched, so the next check retries. If the
/// process dies between the rename and VERSION, VERSION still names the old
/// version and the next check reinstalls the same binary: harmless, where the
/// reverse order could record a version that never reached the disk.
pub fn install(
    bundled_dir: &Path,
    binary_bytes: &[u8],
    artifact: &Artifact,
    version: &str,
    revision: u32,
    upstream_tag: Option<&str>,
) -> Result<(), UpdateError> {
    let binary = bundled_dir.join(paths::TOSU_BINARY);
    let staged = stage_bytes(&binary, binary_bytes, &artifact.sha256, "tosu")?;
    staged.install_to(&binary)?;

    let notice = notice_text(version, upstream_tag, &artifact.url);
    write_atomic(&bundled_dir.join(NOTICE_FILE), notice.as_bytes())?;
    // REVISION before VERSION: dying between the two leaves VERSION naming
    // the old version, so the next check simply installs again
    write_atomic(
        &bundled_dir.join(REVISION_FILE),
        format!("{revision}\n").as_bytes(),
    )?;
    write_atomic(
        &bundled_dir.join(VERSION_FILE),
        format!("{version}\n").as_bytes(),
    )?;
    Ok(())
}

/// The §T-3 notice: upstream project, author, license, exact bundled version
/// and where the binary came from, plus the replacement rights LGPL-3.0 grants
/// the user — which the `$OPAD_TOSU_PATH` override is what satisfies.
pub fn notice_text(version: &str, upstream_tag: Option<&str>, url: &str) -> String {
    let tag = upstream_tag.unwrap_or(version);
    format!(
        "tosu\n\
         ====\n\n\
         This copy of tosu is redistributed with OPad.\n\n\
         Project:   tosu (https://github.com/tosuapp/tosu)\n\
         Author:    Mikhail Babynichev and the tosu contributors\n\
         License:   GNU Lesser General Public License v3.0\n\
         Version:   {version}\n\
         Upstream:  {tag}\n\
         Obtained:  {url}\n\n\
         The full licence text is in LICENSE next to this file.\n\n\
         Corresponding source for this exact version is published alongside the\n\
         OPad release this binary came from, under the upstream tag above.\n\n\
         LGPL-3.0 gives you the right to replace this component with your own\n\
         build. OPad supports that directly: choose your own tosu in the app\n\
         (Settings, osu! connection), or set $OPAD_TOSU_PATH in opad-daemon's\n\
         environment. A tosu found that way is used as is and is never updated\n\
         or overwritten by OPad.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ArtifactKind, Component};
    use crate::verify::sha256_bytes;
    use std::collections::BTreeMap;

    fn manifest(version: &str) -> ReleaseManifest {
        let mut components = BTreeMap::new();
        components.insert(
            TOSU.to_string(),
            Component {
                version: version.to_string(),
                upstream_tag: Some(format!("v{version}")),
                notes: None,
                artifacts: vec![Artifact {
                    target: "linux-x86_64".to_string(),
                    kind: ArtifactKind::Binary,
                    url: "https://example.invalid/tosu".to_string(),
                    sha256: "00".to_string(),
                    size: None,
                    board: None,
                }],
                ..Default::default()
            },
        );
        ReleaseManifest {
            schema: crate::manifest::SUPPORTED_SCHEMA,
            generated: "2026-09-16T00:00:00Z".to_string(),
            components,
            ..Default::default()
        }
    }

    #[test]
    fn a_package_install_is_not_told_about_a_rebuild_of_its_own_version() {
        // The bug in the Updates page: "tosu 4.26.2 — 4.26.2 available". The
        // package's tosu has no revision file, so the feed's r1 read as newer
        let mut feed = manifest("4.26.2");
        feed.components.get_mut(TOSU).unwrap().revision = 1;
        for origin in [InstallOrigin::Deb, InstallOrigin::Rpm, InstallOrigin::Aur] {
            let action = plan(&feed, Some("4.26.2"), 0, origin, "linux-x86_64", Ok(())).unwrap();
            assert!(
                matches!(action, TosuAction::UpToDate { .. }),
                "{origin:?}: {action:?}"
            );
        }
        // A newer upstream version is still news
        let action = plan(
            &manifest("4.27.0"),
            Some("4.26.2"),
            0,
            InstallOrigin::Deb,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        assert!(
            matches!(action, TosuAction::NotifyOnly { .. }),
            "{action:?}"
        );
    }

    #[test]
    fn a_matching_version_does_nothing() {
        let action = plan(
            &manifest("4.1.0"),
            Some("4.1.0"),
            0,
            InstallOrigin::AppImage,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        assert_eq!(
            action,
            TosuAction::UpToDate {
                version: "4.1.0".into()
            }
        );
    }

    #[test]
    fn an_older_or_cosmetically_different_manifest_version_changes_nothing() {
        // A rolled-back manifest must not downgrade an install we own
        let action = plan(
            &manifest("4.1.0"),
            Some("4.2.0"),
            0,
            InstallOrigin::AppImage,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        assert_eq!(
            action,
            TosuAction::UpToDate {
                version: "4.2.0".into()
            }
        );
        // Nor may a leading v, on either side, reinstall it every day
        for (available, installed) in [("v4.2.0", "4.2.0"), ("4.2.0", "v4.2.0")] {
            let action = plan(
                &manifest(available),
                Some(installed),
                0,
                InstallOrigin::AppImage,
                "linux-x86_64",
                Ok(()),
            )
            .unwrap();
            assert!(
                matches!(action, TosuAction::UpToDate { .. }),
                "{available} vs {installed}: {action:?}"
            );
        }
        // An older package-manager tosu is not even worth a notice
        let action = plan(
            &manifest("4.1.0"),
            Some("4.2.0"),
            0,
            InstallOrigin::Deb,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        assert!(matches!(action, TosuAction::UpToDate { .. }));
    }

    #[test]
    fn a_package_manager_install_is_told_but_never_touched() {
        // §T-2: pacman/apt/dnf own that binary.
        for origin in [
            InstallOrigin::Deb,
            InstallOrigin::Rpm,
            InstallOrigin::Aur,
            InstallOrigin::Unknown,
        ] {
            let action = plan(
                &manifest("4.2.0"),
                Some("4.1.0"),
                0,
                origin,
                "linux-x86_64",
                Ok(()),
            )
            .unwrap();
            assert_eq!(
                action,
                TosuAction::NotifyOnly {
                    installed: "4.1.0".into(),
                    available: "4.2.0".into()
                },
                "{origin:?}"
            );
        }
    }

    #[test]
    fn an_update_waits_for_the_map_to_end() {
        let action = plan(
            &manifest("4.2.0"),
            Some("4.1.0"),
            0,
            InstallOrigin::AppImage,
            "linux-x86_64",
            Err(DeferReason::Playing),
        )
        .unwrap();
        assert_eq!(
            action,
            TosuAction::Defer {
                reason: DeferReason::Playing
            }
        );
    }

    #[test]
    fn notifying_happens_even_mid_map_because_it_writes_nothing() {
        let action = plan(
            &manifest("4.2.0"),
            Some("4.1.0"),
            0,
            InstallOrigin::Deb,
            "linux-x86_64",
            Err(DeferReason::Playing),
        )
        .unwrap();
        assert!(matches!(action, TosuAction::NotifyOnly { .. }));
    }

    #[test]
    fn a_newer_version_on_an_install_we_own_is_installed() {
        let action = plan(
            &manifest("4.2.0"),
            Some("4.1.0"),
            0,
            InstallOrigin::AppImage,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        match action {
            TosuAction::Install {
                from, to, artifact, ..
            } => {
                assert_eq!(from, "4.1.0");
                assert_eq!(to, "4.2.0");
                assert_eq!(artifact.url, "https://example.invalid/tosu");
            }
            other => panic!("expected an install, got {other:?}"),
        }
    }

    #[test]
    fn a_first_install_with_no_recorded_version_still_installs() {
        let action = plan(
            &manifest("4.2.0"),
            None,
            0,
            InstallOrigin::Windows,
            "linux-x86_64",
            Ok(()),
        )
        .unwrap();
        assert!(matches!(action, TosuAction::Install { .. }));
    }

    #[test]
    fn a_platform_with_no_artifact_is_an_error_not_a_silent_skip() {
        let err = plan(
            &manifest("4.2.0"),
            Some("4.1.0"),
            0,
            InstallOrigin::AppImage,
            "windows-aarch64",
            Ok(()),
        )
        .unwrap_err();
        assert!(matches!(err, UpdateError::NoArtifact { .. }));
    }

    #[test]
    fn a_higher_revision_of_the_same_version_is_installed() {
        let mut m = manifest("4.2.0");
        m.components.get_mut(TOSU).unwrap().revision = 2;
        let target = "linux-x86_64";
        let install = |installed_revision| {
            plan(
                &m,
                Some("4.2.0"),
                installed_revision,
                InstallOrigin::AppImage,
                target,
                Ok(()),
            )
            .unwrap()
        };
        assert!(matches!(
            install(1),
            TosuAction::Install { revision: 2, .. }
        ));
        assert!(matches!(install(2), TosuAction::UpToDate { .. }));
        assert!(matches!(install(3), TosuAction::UpToDate { .. }));
        // An older version is never installed, whatever its revision
        assert!(matches!(
            plan(
                &m,
                Some("4.3.0"),
                0,
                InstallOrigin::AppImage,
                target,
                Ok(())
            )
            .unwrap(),
            TosuAction::UpToDate { .. }
        ));
    }

    #[test]
    fn a_feed_without_tosu_changes_nothing() {
        let m = ReleaseManifest::default();
        assert!(matches!(
            plan(
                &m,
                Some("4.2.0"),
                0,
                InstallOrigin::AppImage,
                "linux-x86_64",
                Ok(())
            )
            .unwrap(),
            TosuAction::UpToDate { .. }
        ));
    }

    #[test]
    fn the_revision_is_recorded_beside_the_version() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            installed_revision(dir.path()),
            0,
            "a bundled tosu has no REVISION file"
        );
        let bytes = b"tosu";
        let artifact = Artifact {
            target: "linux-x86_64".to_string(),
            kind: ArtifactKind::Binary,
            url: "https://example.invalid/tosu".to_string(),
            sha256: sha256_bytes(bytes),
            size: None,
            board: None,
        };
        install(dir.path(), bytes, &artifact, "4.2.0", 3, None).unwrap();
        assert_eq!(installed_revision(dir.path()), 3);
    }

    #[test]
    fn installing_writes_the_binary_version_and_notice_together() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = b"#!/bin/sh\necho tosu\n";
        let artifact = Artifact {
            target: "linux-x86_64".into(),
            kind: ArtifactKind::Binary,
            url: "https://example.invalid/tosu-4.2.0".into(),
            sha256: sha256_bytes(bytes),
            size: None,
            board: None,
        };

        install(dir.path(), bytes, &artifact, "4.2.0", 1, Some("v4.2.0")).unwrap();

        assert_eq!(
            std::fs::read(dir.path().join(paths::TOSU_BINARY)).unwrap(),
            bytes
        );
        assert_eq!(installed_version(dir.path()).as_deref(), Some("4.2.0"));

        let notice = std::fs::read_to_string(dir.path().join(NOTICE_FILE)).unwrap();
        assert!(notice.contains("4.2.0"));
        assert!(notice.contains("v4.2.0"));
        assert!(notice.contains("Lesser General Public License v3.0"));
        assert!(notice.contains("Mikhail Babynichev"));
        assert!(notice.contains("OPAD_TOSU_PATH"));
        assert!(notice.contains("https://example.invalid/tosu-4.2.0"));
    }

    #[test]
    fn a_corrupted_download_leaves_the_previous_tosu_running() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join(paths::TOSU_BINARY);
        std::fs::write(&binary, b"the working tosu").unwrap();
        std::fs::write(dir.path().join(VERSION_FILE), "4.1.0\n").unwrap();

        let artifact = Artifact {
            target: "linux-x86_64".into(),
            kind: ArtifactKind::Binary,
            url: "https://example.invalid/tosu".into(),
            sha256: sha256_bytes(b"what we were promised"),
            size: None,
            board: None,
        };
        let err = install(dir.path(), b"what we got", &artifact, "4.2.0", 1, None).unwrap_err();
        assert!(matches!(err, UpdateError::HashMismatch { .. }));

        // "Never leave the directory without a working binary."
        assert_eq!(std::fs::read(&binary).unwrap(), b"the working tosu");
        assert_eq!(installed_version(dir.path()).as_deref(), Some("4.1.0"));
    }

    #[test]
    fn a_failed_binary_swap_leaves_version_and_notice_alone() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the binary goes makes the rename fail, as a
        // Windows sharing violation on a still-running tosu.exe would
        let binary = dir.path().join(paths::TOSU_BINARY);
        std::fs::create_dir(&binary).unwrap();
        std::fs::write(binary.join("busy"), b"x").unwrap();
        std::fs::write(dir.path().join(VERSION_FILE), "4.1.0\n").unwrap();

        let bytes = b"tosu 4.2.0";
        let artifact = Artifact {
            target: "linux-x86_64".into(),
            kind: ArtifactKind::Binary,
            url: "https://example.invalid/tosu".into(),
            sha256: sha256_bytes(bytes),
            size: None,
            board: None,
        };
        assert!(install(dir.path(), bytes, &artifact, "4.2.0", 1, None).is_err());

        // The next check must still see 4.1.0 and retry
        assert_eq!(installed_version(dir.path()).as_deref(), Some("4.1.0"));
        assert!(!dir.path().join(NOTICE_FILE).exists());
    }

    #[test]
    fn no_recorded_version_reads_as_none_not_as_an_empty_version() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(installed_version(dir.path()), None);
        std::fs::write(dir.path().join(VERSION_FILE), "  \n").unwrap();
        assert_eq!(installed_version(dir.path()), None);
    }
}
