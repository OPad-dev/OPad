//! The beep the key test plays on chatter: Windows' own, or a WAV played
//! by the desktop's player on Linux

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn Beep(dwFreq: u32, dwDuration: u32) -> i32;
}

/// A beep is playing: one more during it is dropped, so a chatter storm
/// does not start a thread and a player per bounce (D5-06)
pub(super) static BEEPING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Claims `playing` for a new beep; false while one still plays
pub(super) fn start_beep(playing: &std::sync::atomic::AtomicBool) -> bool {
    !playing.swap(true, std::sync::atomic::Ordering::AcqRel)
}

#[cfg(windows)]
pub fn play_chatter_beep() {
    if !start_beep(&BEEPING) {
        return;
    }
    std::thread::spawn(|| {
        unsafe {
            Beep(1760, 40);
        }
        BEEPING.store(false, std::sync::atomic::Ordering::Release);
    });
}

/// 40 ms of a 1760 Hz sine as a 16-bit mono WAV, the same tone as Windows' Beep
#[cfg(target_os = "linux")]
pub(super) fn chatter_beep_wav() -> Vec<u8> {
    const RATE: u32 = 44_100;
    let samples: Vec<i16> = (0..RATE * 40 / 1000)
        .map(|n| {
            let t = n as f32 / RATE as f32;
            (0.2 * i16::MAX as f32 * (2.0 * std::f32::consts::PI * 1760.0 * t).sin()) as i16
        })
        .collect();
    let data_len = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data_len as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes()); // byte rate
    wav.extend_from_slice(&2u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

#[cfg(target_os = "linux")]
pub(super) const BEEP_WAV_NAME: &str = "chatter-beep.wav";

/// Writes the beep's WAV into `dir` (the app's state directory) and returns
/// its path. Written to a new file and renamed over the name, so a symlink
/// planted there is replaced rather than written through (D5-06).
#[cfg(target_os = "linux")]
pub(super) fn write_beep_wav(dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(BEEP_WAV_NAME);
    let temp = dir.join(format!("{BEEP_WAV_NAME}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut f| f.write_all(&chatter_beep_wav()))
        .and_then(|()| std::fs::rename(&temp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.map(|()| path)
}

/// Plays the beep through the desktop's own player (PipeWire, PulseAudio or
/// ALSA's aplay, whichever exists) rather than linking an audio library: a
/// linked libasound made opad-gui refuse to start on systems without it, the
/// AppImage included, for the sake of a diagnostic beep.
#[cfg(target_os = "linux")]
pub fn play_chatter_beep() {
    if !start_beep(&BEEPING) {
        return;
    }
    std::thread::spawn(|| {
        play_beep_now();
        BEEPING.store(false, std::sync::atomic::Ordering::Release);
    });
}

#[cfg(target_os = "linux")]
pub(super) fn play_beep_now() {
    static WAV: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let wav = WAV.get_or_init(|| {
        let dir = opad_model::paths::state_dir().ok()?;
        write_beep_wav(&dir)
            .map_err(|e| tracing::warn!("Could not write the chatter beep: {e}"))
            .ok()
    });
    if let Some(path) = wav {
        for player in ["pw-play", "paplay", "aplay"] {
            let mut cmd = std::process::Command::new(player);
            if player == "aplay" {
                cmd.arg("-q");
            }
            let spawned = cmd
                .arg(path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            if let Ok(mut child) = spawned {
                let _ = child.wait();
                return;
            }
        }
    }
    // No player: the terminal bell, if there is a terminal
    print!("\x07");
    let _ = std::io::Write::flush(&mut std::io::stdout());
}

#[cfg(all(test, target_os = "linux"))]
mod wav_tests {
    #[test]
    fn the_chatter_beep_is_a_well_formed_40ms_wav() {
        let wav = super::chatter_beep_wav();
        let u32_at = |i: usize| u32::from_le_bytes(wav[i..i + 4].try_into().unwrap());
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32_at(4) as usize, wav.len() - 8);
        assert_eq!(u32_at(24), 44_100);
        assert_eq!(&wav[36..40], b"data");
        // 40 ms of 16-bit mono at 44.1 kHz
        assert_eq!(u32_at(40), 1764 * 2);
        assert_eq!(wav.len(), 44 + 1764 * 2);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// The beep's WAV goes into the app's own directory, and a symlink left
    /// at its name is replaced, not written through (D5-06)
    #[cfg(target_os = "linux")]
    #[test]
    fn the_beep_never_writes_through_a_planted_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        std::os::unix::fs::symlink(&victim, state.join(BEEP_WAV_NAME)).unwrap();

        let path = write_beep_wav(&state).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert!(!std::fs::symlink_metadata(&path).unwrap().is_symlink());
        assert!(std::fs::read(&path).unwrap().starts_with(b"RIFF"));
        // A second write (the next run) replaces it again
        assert_eq!(write_beep_wav(&state).unwrap(), path);
        assert_eq!(
            std::fs::read_dir(&state).unwrap().count(),
            1,
            "no temp left"
        );
    }

    /// One beep at a time: a chatter storm does not start a player per bounce
    #[test]
    fn a_beep_is_dropped_while_one_plays() {
        let playing = std::sync::atomic::AtomicBool::new(false);
        assert!(start_beep(&playing));
        assert!(!start_beep(&playing));
        playing.store(false, std::sync::atomic::Ordering::Release);
        assert!(start_beep(&playing));
    }
}
