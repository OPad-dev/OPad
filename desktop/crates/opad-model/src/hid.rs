//! HID keyboard usages as text

/// Helper converting standard HID usage to character representation
pub(crate) fn hid_usage_to_char(usage: u32) -> String {
    match usage {
        0x04..=0x1D => {
            let ch = (b'A' + (usage - 0x04) as u8) as char;
            ch.to_string()
        }
        0x1E..=0x27 => {
            let num = (usage - 0x1E + 1) % 10;
            num.to_string()
        }
        _ => format!("0x{:02X}", usage),
    }
}

/// Helper converting string/character to HID keyboard usage
pub fn char_to_hid_usage(ch: &str) -> Option<u32> {
    let s = ch.trim().to_uppercase();
    if s.len() == 1 {
        let c = s.chars().next()?;
        if c.is_ascii_alphabetic() {
            return Some(0x04 + (c as u32 - 'A' as u32));
        }
        if c.is_ascii_digit() {
            if c == '0' {
                return Some(0x27);
            }
            return Some(0x1E + (c as u32 - '1' as u32));
        }
    }
    if let Some(rest) = s.strip_prefix("0X") {
        return u32::from_str_radix(rest, 16).ok();
    }
    None
}
