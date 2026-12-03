//! Where the key test reads the switches from: the pad's own keyboard
//! interfaces through evdev on Linux, `GetAsyncKeyState` polling on Windows

use super::*;

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn GetAsyncKeyState(vKey: i32) -> i16;
}

#[cfg(windows)]
pub(super) fn is_key_down(vk: i32) -> bool {
    unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }
}

#[cfg(target_os = "linux")]
pub(super) const EVDEV_RESCAN_INTERVAL: Duration = Duration::from_secs(2);

/// The keys a binding can name (HID usage page 7) that the key test knows,
/// as (HID usage, evdev code, Windows virtual-key): letters, digits, Enter
/// to `/`, the arrows and the modifiers. Others are not tested.
#[rustfmt::skip]
pub(super) const KEY_TABLE: &[(u32, u16, i32)] = &[
    (0x04, 30, 0x41), (0x05, 48, 0x42), (0x06, 46, 0x43), (0x07, 32, 0x44),
    (0x08, 18, 0x45), (0x09, 33, 0x46), (0x0A, 34, 0x47), (0x0B, 35, 0x48),
    (0x0C, 23, 0x49), (0x0D, 36, 0x4A), (0x0E, 37, 0x4B), (0x0F, 38, 0x4C),
    (0x10, 50, 0x4D), (0x11, 49, 0x4E), (0x12, 24, 0x4F), (0x13, 25, 0x50),
    (0x14, 16, 0x51), (0x15, 19, 0x52), (0x16, 31, 0x53), (0x17, 20, 0x54),
    (0x18, 22, 0x55), (0x19, 47, 0x56), (0x1A, 17, 0x57), (0x1B, 45, 0x58),
    (0x1C, 21, 0x59), (0x1D, 44, 0x5A),
    // 1-9, then 0
    (0x1E, 2, 0x31), (0x1F, 3, 0x32), (0x20, 4, 0x33), (0x21, 5, 0x34),
    (0x22, 6, 0x35), (0x23, 7, 0x36), (0x24, 8, 0x37), (0x25, 9, 0x38),
    (0x26, 10, 0x39), (0x27, 11, 0x30),
    // Enter, Esc, Backspace, Tab, Space, - = [ ] \ ; ' ` , . /
    (0x28, 28, 0x0D), (0x29, 1, 0x1B), (0x2A, 14, 0x08), (0x2B, 15, 0x09),
    (0x2C, 57, 0x20), (0x2D, 12, 0xBD), (0x2E, 13, 0xBB), (0x2F, 26, 0xDB),
    (0x30, 27, 0xDD), (0x31, 43, 0xDC), (0x33, 39, 0xBA), (0x34, 40, 0xDE),
    (0x35, 41, 0xC0), (0x36, 51, 0xBC), (0x37, 52, 0xBE), (0x38, 53, 0xBF),
    // Right, Left, Down, Up
    (0x4F, 106, 0x27), (0x50, 105, 0x25), (0x51, 108, 0x28), (0x52, 103, 0x26),
    // Left and right Ctrl, Shift, Alt
    (0xE0, 29, 0xA2), (0xE1, 42, 0xA0), (0xE2, 56, 0xA4), (0xE4, 97, 0xA3),
    (0xE5, 54, 0xA1), (0xE6, 100, 0xA5),
];

pub(super) fn key_entry(usage: u32) -> Option<&'static (u32, u16, i32)> {
    KEY_TABLE.iter().find(|(u, ..)| *u == usage)
}

/// The evdev key code of a HID usage the pad sends
#[cfg(target_os = "linux")]
pub(super) fn hid_usage_to_evdev(usage: u32) -> Option<evdev::KeyCode> {
    key_entry(usage).map(|&(_, code, _)| evdev::KeyCode::new(code))
}

/// The Windows virtual-key code of a HID usage the pad sends
#[cfg(any(windows, test))]
pub(super) fn hid_usage_to_vk(usage: u32) -> Option<i32> {
    key_entry(usage).map(|&(.., vk)| vk)
}

/// The HID usage of a key the app's window was told about: a character, or
/// a named key the table knows. Left and right modifiers look the same
/// here, so they are left to the pad's own input device.
pub fn iced_key_usage(key: &iced::keyboard::Key) -> Option<u32> {
    use iced::keyboard::{key::Named, Key};
    match key {
        Key::Character(c) => opad_model::char_to_hid_usage(c),
        Key::Named(named) => match named {
            Named::Enter => Some(0x28),
            Named::Escape => Some(0x29),
            Named::Backspace => Some(0x2A),
            Named::Tab => Some(0x2B),
            Named::Space => Some(0x2C),
            Named::ArrowRight => Some(0x4F),
            Named::ArrowLeft => Some(0x50),
            Named::ArrowDown => Some(0x51),
            Named::ArrowUp => Some(0x52),
            _ => None,
        },
        _ => None,
    }
}

/// The HID usages the key test watches (0: none): key 3 only on a pad that
/// has it
pub fn watched_keys(usages: [u32; 3], key_count: usize) -> [u32; 3] {
    let [k1, k2, k3] = usages;
    [k1, k2, if key_count >= 3 { k3 } else { 0 }]
}

/// Every input device of the pad that reports one of the bound keys. Linux
/// makes one per HID interface, and the pad sends key 1 on its keyboard
/// interface and key 2 on the second one, so reading only one misses a key.
#[cfg(target_os = "linux")]
pub(super) fn open_opad_evdevs(codes: &[Option<evdev::KeyCode>]) -> Vec<evdev::Device> {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let found: Vec<evdev::Device> = evdev::enumerate()
        .map(|(_, dev)| dev)
        .filter(|dev| {
            let id = dev.input_id();
            let keys = dev.supported_keys();
            reads_pad_keys(
                id.vendor(),
                id.product(),
                |code| keys.is_some_and(|k| k.contains(code)),
                codes,
            )
        })
        .collect();
    if found.is_empty() && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!(
            "Cannot open the OPad's input device, so switch diagnostics see no presses. \
             Is the pad plugged in and 70-opad.rules installed (it grants access to it)?"
        );
    }
    found
}

/// Whether an input device is one of the pad's (its USB IDs; 0x4001 is
/// release-candidate firmware before it had OPad's own PID) and reports one
/// of the bound keys: its mouse and media collections do not
#[cfg(target_os = "linux")]
pub(super) fn reads_pad_keys(
    vendor: u16,
    product: u16,
    reports: impl Fn(evdev::KeyCode) -> bool,
    codes: &[Option<evdev::KeyCode>],
) -> bool {
    vendor == 0x303a
        && matches!(product, 0x8415 | 0x4001)
        && codes.iter().flatten().any(|c| reports(*c))
}

/// Every press and release of the keys on the pad's input devices, in
/// order and stamped with the kernel's own event time. Reading the key state
/// every few ms instead lost a 5 ms ghost tap and its 5 ms gap between two
/// reads, so the chatter check never saw it.
#[cfg(target_os = "linux")]
pub(super) fn linux_key_events(
    keys: &[u32; 3],
    tx: &tokio::sync::mpsc::UnboundedSender<DiagnosticsMessage>,
) {
    use std::time::SystemTime;
    let codes = keys.map(hid_usage_to_evdev);
    let mut devs: Vec<evdev::Device> = Vec::new();
    let mut last_scan: Option<Instant> = None;
    let mut last: [Option<bool>; 3] = [None; 3];
    let send = |i: usize, is_down: bool, at: Instant, last: &mut [Option<bool>; 3]| {
        if last[i] != Some(is_down) {
            last[i] = Some(is_down);
            let _ = tx.send(DiagnosticsMessage::KeyEvent {
                key_idx: i as u8 + 1,
                is_down,
                at,
            });
        }
    };
    while !tx.is_closed() {
        if devs.is_empty() && !last_scan.is_some_and(|t| t.elapsed() < EVDEV_RESCAN_INTERVAL) {
            last_scan = Some(Instant::now());
            devs = open_opad_evdevs(&codes);
            devs.retain(|d| d.set_nonblocking(true).is_ok());
            // The first reading of each key is always sent: down on any device
            if !devs.is_empty() {
                let states: Vec<_> = devs.iter().filter_map(|d| d.get_key_state().ok()).collect();
                for (i, code) in codes.iter().enumerate() {
                    if let Some(code) = code {
                        let down = states.iter().any(|k| k.contains(*code));
                        send(i, down, Instant::now(), &mut last);
                    }
                }
            }
        }
        // Each device's events since the last look, merged in kernel time
        let (now, wall) = (Instant::now(), SystemTime::now());
        let mut changes: Vec<(Instant, usize, bool)> = Vec::new();
        let mut lost = false;
        for dev in &mut devs {
            match dev.fetch_events() {
                Ok(events) => {
                    for ev in events {
                        let evdev::EventSummary::Key(_, code, value) = ev.destructure() else {
                            continue;
                        };
                        if value == 2 {
                            continue; // autorepeat
                        }
                        let age = wall.duration_since(ev.timestamp()).unwrap_or_default();
                        let at = now.checked_sub(age).unwrap_or(now);
                        for (i, c) in codes.iter().enumerate() {
                            if *c == Some(code) {
                                changes.push((at, i, value == 1));
                            }
                        }
                    }
                }
                Err(e) => lost |= e.kind() != std::io::ErrorKind::WouldBlock,
            }
        }
        changes.sort_by_key(|(at, ..)| *at);
        for (at, i, is_down) in changes {
            send(i, is_down, at, &mut last);
        }
        if lost {
            devs.clear(); // unplugged: look for it again
        }
        std::thread::sleep(SWITCH_POLL_INTERVAL);
    }
}

/// Whether each key is down, from the global async key state
#[cfg(windows)]
pub(super) fn switch_states(keys: &[u32; 3]) -> [Option<bool>; 3] {
    keys.map(|k| hid_usage_to_vk(k).map(is_key_down))
}

/// How often the switch tester samples the keys (Windows), or collects the
/// pad's queued key events (Linux, each stamped with its own time)
pub(super) const SWITCH_POLL_INTERVAL: Duration = Duration::from_millis(4);

/// Watches the two keys on a thread of its own and yields a `KeyEvent` only
/// when one changes, so the UI is not woken 250 times a second for nothing.
/// Linux reads every transition from the pad's input device
/// ([`linux_key_events`]); Windows samples the async key state every
/// [`SWITCH_POLL_INTERVAL`] and can miss a change shorter than that. The first
/// reading of each key is always sent. The thread stops once the subscription
/// is dropped.
pub fn switch_input_stream(
    keys: &[u32; 3],
) -> impl futures_util::Stream<Item = DiagnosticsMessage> {
    let keys = *keys;
    iced::stream::channel(
        64,
        move |mut output: iced::futures::channel::mpsc::Sender<DiagnosticsMessage>| async move {
            use iced::futures::SinkExt;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            #[cfg(target_os = "linux")]
            std::thread::spawn(move || linux_key_events(&keys, &tx));
            #[cfg(windows)]
            std::thread::spawn(move || {
                let mut last: [Option<bool>; 3] = [None; 3];
                while !tx.is_closed() {
                    let now = switch_states(&keys);
                    for (i, state) in now.into_iter().enumerate() {
                        if let Some(is_down) = state {
                            if last[i] != Some(is_down) {
                                last[i] = Some(is_down);
                                let _ = tx.send(DiagnosticsMessage::KeyEvent {
                                    key_idx: i as u8 + 1,
                                    is_down,
                                    at: Instant::now(),
                                });
                            }
                        }
                    }
                    std::thread::sleep(SWITCH_POLL_INTERVAL);
                }
            });
            while let Some(event) = rx.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        },
    )
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use evdev::KeyCode;

    #[test]
    fn every_pad_interface_with_a_bound_key_is_read() {
        let codes = [Some(KeyCode::KEY_Z), Some(KeyCode::KEY_X), None];
        // Interface 0's keyboard (key 1) and interface 3's (key 2): both
        let kbd = |c: KeyCode| (KeyCode::KEY_A.code()..=KeyCode::KEY_Z.code()).contains(&c.code());
        assert!(reads_pad_keys(0x303a, 0x8415, kbd, &codes));
        // The release-candidate PID too
        assert!(reads_pad_keys(0x303a, 0x4001, kbd, &codes));
        // The same interface's mouse or consumer collection reports no letter
        assert!(!reads_pad_keys(0x303a, 0x8415, |_| false, &codes));
        // Another device, even with the same keys
        assert!(!reads_pad_keys(0x303a, 0x1001, kbd, &codes));
        assert!(!reads_pad_keys(0x046d, 0x8415, kbd, &codes));
        // Key 3 alone is enough
        let only_c = |c: KeyCode| c == KeyCode::KEY_C;
        assert!(!reads_pad_keys(0x303a, 0x8415, only_c, &codes));
        let with_k3 = [
            Some(KeyCode::KEY_Z),
            Some(KeyCode::KEY_X),
            Some(KeyCode::KEY_C),
        ];
        assert!(reads_pad_keys(0x303a, 0x8415, only_c, &with_k3));
    }

    #[test]
    fn key_three_is_watched_only_on_a_three_key_pad() {
        assert_eq!(watched_keys([0x1D, 0x1B, 0x06], 2), [0x1D, 0x1B, 0]);
        assert_eq!(watched_keys([0x1D, 0x1B, 0x06], 3), [0x1D, 0x1B, 0x06]);
    }

    /// The tester goes by the HID usage the pad sends, so a binding set by
    /// opadctl outside the letters (Space, an arrow) is tested too
    #[test]
    fn bindings_are_watched_by_their_hid_usage() {
        use iced::keyboard::{key::Named, Key};
        assert_eq!(hid_usage_to_evdev(0x1D), Some(KeyCode::KEY_Z));
        assert_eq!(hid_usage_to_evdev(0x04), Some(KeyCode::KEY_A));
        assert_eq!(hid_usage_to_evdev(0x1E), Some(KeyCode::KEY_1));
        assert_eq!(hid_usage_to_evdev(0x27), Some(KeyCode::KEY_0));
        assert_eq!(hid_usage_to_evdev(0x2C), Some(KeyCode::KEY_SPACE));
        assert_eq!(hid_usage_to_evdev(0x52), Some(KeyCode::KEY_UP));
        assert_eq!(hid_usage_to_evdev(0), None);
        assert_eq!(hid_usage_to_vk(0x1D), Some(0x5A));
        assert_eq!(hid_usage_to_vk(0x27), Some(0x30));
        assert_eq!(hid_usage_to_vk(0x2C), Some(0x20));
        assert_eq!(hid_usage_to_vk(0x50), Some(0x25));
        assert_eq!(hid_usage_to_vk(0), None);
        assert_eq!(iced_key_usage(&Key::Character("z".into())), Some(0x1D));
        assert_eq!(iced_key_usage(&Key::Character("7".into())), Some(0x24));
        assert_eq!(iced_key_usage(&Key::Named(Named::Space)), Some(0x2C));
        assert_eq!(iced_key_usage(&Key::Named(Named::F1)), None);
    }
}
