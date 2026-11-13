//! The virtual devices the phone sees (through Android's `hid` shell command and /dev/uhid), and the Linux → HID
//! key tables. Ported from immergreen-launcher's tools/pc-input.py.

use evdev::KeyCode as K;

pub const KEYBOARD: u8 = 1;
pub const TOUCHPAD: u8 = 2;
pub const MEDIA: u8 = 3;
pub const MOUSE: u8 = 4;

fn lo(v: i32) -> u8 {
    (v & 0xFF) as u8
}

fn hi(v: i32) -> u8 {
    ((v >> 8) & 0xFF) as u8
}

// ───────────── keyboard ─────────────

/// Boot-protocol keyboard: report = [modifiers, 0, key1..key6].
pub const KEYBOARD_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95,
    0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07,
    0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xC0,
];

pub fn modifier_bit(code: u16) -> Option<u8> {
    Some(match K(code) {
        K::KEY_LEFTCTRL => 0x01,
        K::KEY_LEFTSHIFT => 0x02,
        K::KEY_LEFTALT => 0x04,
        K::KEY_LEFTMETA => 0x08,
        K::KEY_RIGHTCTRL => 0x10,
        K::KEY_RIGHTSHIFT => 0x20,
        K::KEY_RIGHTALT => 0x40,
        K::KEY_RIGHTMETA => 0x80,
        _ => return None,
    })
}

/// Linux key code → HID keyboard usage (the inverse of the kernel's hid-input table, for the keys a laptop has).
pub fn usage(code: u16) -> Option<u8> {
    const LETTERS: [K; 26] = [
        K::KEY_A,
        K::KEY_B,
        K::KEY_C,
        K::KEY_D,
        K::KEY_E,
        K::KEY_F,
        K::KEY_G,
        K::KEY_H,
        K::KEY_I,
        K::KEY_J,
        K::KEY_K,
        K::KEY_L,
        K::KEY_M,
        K::KEY_N,
        K::KEY_O,
        K::KEY_P,
        K::KEY_Q,
        K::KEY_R,
        K::KEY_S,
        K::KEY_T,
        K::KEY_U,
        K::KEY_V,
        K::KEY_W,
        K::KEY_X,
        K::KEY_Y,
        K::KEY_Z,
    ];
    const DIGITS: [K; 10] = [
        K::KEY_1,
        K::KEY_2,
        K::KEY_3,
        K::KEY_4,
        K::KEY_5,
        K::KEY_6,
        K::KEY_7,
        K::KEY_8,
        K::KEY_9,
        K::KEY_0,
    ];
    const FKEYS: [K; 12] = [
        K::KEY_F1,
        K::KEY_F2,
        K::KEY_F3,
        K::KEY_F4,
        K::KEY_F5,
        K::KEY_F6,
        K::KEY_F7,
        K::KEY_F8,
        K::KEY_F9,
        K::KEY_F10,
        K::KEY_F11,
        K::KEY_F12,
    ];
    const KEYPAD: [K; 10] = [
        K::KEY_KP1,
        K::KEY_KP2,
        K::KEY_KP3,
        K::KEY_KP4,
        K::KEY_KP5,
        K::KEY_KP6,
        K::KEY_KP7,
        K::KEY_KP8,
        K::KEY_KP9,
        K::KEY_KP0,
    ];
    let k = K(code);
    if let Some(i) = LETTERS.iter().position(|&l| l == k) {
        return Some(0x04 + i as u8);
    }
    if let Some(i) = DIGITS.iter().position(|&d| d == k) {
        return Some(0x1E + i as u8);
    }
    if let Some(i) = FKEYS.iter().position(|&f| f == k) {
        return Some(0x3A + i as u8);
    }
    if let Some(i) = KEYPAD.iter().position(|&d| d == k) {
        return Some(0x59 + i as u8);
    }
    Some(match k {
        K::KEY_ENTER => 0x28,
        K::KEY_ESC => 0x29,
        K::KEY_BACKSPACE => 0x2A,
        K::KEY_TAB => 0x2B,
        K::KEY_SPACE => 0x2C,
        K::KEY_MINUS => 0x2D,
        K::KEY_EQUAL => 0x2E,
        K::KEY_LEFTBRACE => 0x2F,
        K::KEY_RIGHTBRACE => 0x30,
        K::KEY_BACKSLASH => 0x31,
        K::KEY_SEMICOLON => 0x33,
        K::KEY_APOSTROPHE => 0x34,
        K::KEY_GRAVE => 0x35,
        K::KEY_COMMA => 0x36,
        K::KEY_DOT => 0x37,
        K::KEY_SLASH => 0x38,
        K::KEY_CAPSLOCK => 0x39,
        K::KEY_SYSRQ => 0x46,
        K::KEY_SCROLLLOCK => 0x47,
        K::KEY_PAUSE => 0x48,
        K::KEY_INSERT => 0x49,
        K::KEY_HOME => 0x4A,
        K::KEY_PAGEUP => 0x4B,
        K::KEY_DELETE => 0x4C,
        K::KEY_END => 0x4D,
        K::KEY_PAGEDOWN => 0x4E,
        K::KEY_RIGHT => 0x4F,
        K::KEY_LEFT => 0x50,
        K::KEY_DOWN => 0x51,
        K::KEY_UP => 0x52,
        K::KEY_NUMLOCK => 0x53,
        K::KEY_KPSLASH => 0x54,
        K::KEY_KPASTERISK => 0x55,
        K::KEY_KPMINUS => 0x56,
        K::KEY_KPPLUS => 0x57,
        K::KEY_KPENTER => 0x58,
        K::KEY_KPDOT => 0x63,
        K::KEY_102ND => 0x64,   // the ISO key next to Left Shift (< > on a Turkish Q keyboard)
        K::KEY_COMPOSE => 0x65, // the menu key
        _ => return None,
    })
}

// ───────────── media keys ─────────────

/// A consumer control: one byte, one bit per key, in this order. Android handles these itself.
const CONSUMER: [(K, u8); 8] = [
    (K::KEY_VOLUMEUP, 0xE9),
    (K::KEY_VOLUMEDOWN, 0xEA),
    (K::KEY_MUTE, 0xE2),
    (K::KEY_PLAYPAUSE, 0xCD),
    (K::KEY_NEXTSONG, 0xB5),
    (K::KEY_PREVIOUSSONG, 0xB6),
    (K::KEY_BRIGHTNESSUP, 0x6F),
    (K::KEY_BRIGHTNESSDOWN, 0x70),
];

pub fn consumer_bit(code: u16) -> Option<u8> {
    CONSUMER.iter().position(|&(k, _)| k.0 == code).map(|i| 1 << i)
}

pub fn media_descriptor() -> Vec<u8> {
    let mut d = vec![
        0x05,
        0x0C,
        0x09,
        0x01,
        0xA1,
        0x01,
        0x15,
        0x00,
        0x25,
        0x01,
        0x75,
        0x01,
        0x95,
        CONSUMER.len() as u8,
    ];
    for (_, usage) in CONSUMER {
        d.extend([0x09, usage]);
    }
    d.extend([0x81, 0x02, 0xC0]);
    d
}

// ───────────── mouse ─────────────

/// A relative mouse: report = [buttons, x lo, x hi, y lo, y hi, wheel, pan]. Used to place the phone's pointer on
/// arrival (it shares one pointer with the touchpad) and to forward real mice.
pub const MOUSE_DESCRIPTOR: &[u8] = &[
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x09, 0x01, 0xA1, 0x00, // Mouse, Pointer
    0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, // buttons 1-3
    0x95, 0x01, 0x75, 0x05, 0x81, 0x03, // padding
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x16, 0x01, 0x80, 0x26, 0xFF, 0x7F, 0x75, 0x10, 0x95, 0x02, 0x81,
    0x06, // x, y: 16-bit relative
    0x09, 0x38, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, // wheel
    0x05, 0x0C, 0x0A, 0x38, 0x02, 0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x01, 0x81, 0x06, // AC Pan
    0xC0, 0xC0,
];

pub fn mouse_report(buttons: u8, dx: i32, dy: i32, wheel: i32, pan: i32) -> Vec<u8> {
    let dx = dx.clamp(-32767, 32767);
    let dy = dy.clamp(-32767, 32767);
    vec![
        buttons,
        lo(dx),
        hi(dx),
        lo(dy),
        hi(dy),
        wheel.clamp(-127, 127) as u8,
        pan.clamp(-127, 127) as u8,
    ]
}

// ───────────── touchpad ─────────────

pub const CONTACTS: usize = 5;

/// A Windows-style precision touchpad: CONTACTS × (confidence, tip, id, x, y), scan time, contact count, 3 buttons.
/// Physical sizes are in 0.1 mm, so the phone's kernel derives the real resolution and Android's speeds are right.
pub fn touchpad_descriptor(max_x: i32, max_y: i32, phys_x: i32, phys_y: i32) -> Vec<u8> {
    let finger: Vec<u8> = [
        &[0x05, 0x0D, 0x09, 0x22, 0xA1, 0x02][..], // Finger, logical collection
        &[
            0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0x09, 0x47, 0x81, 0x02, 0x09, 0x42, 0x81, 0x02,
        ], // confidence, tip
        &[0x95, 0x06, 0x81, 0x03],                 // 6 bits of padding
        &[0x75, 0x08, 0x25, 0x0F, 0x95, 0x01, 0x09, 0x51, 0x81, 0x02], // contact id
        &[
            0x05,
            0x01,
            0x15,
            0x00,
            0x26,
            lo(max_x),
            hi(max_x),
            0x75,
            0x10,
            0x95,
            0x01,
            0x55,
            0x0E,
            0x65,
            0x11,
        ],
        &[0x35, 0x00, 0x46, lo(phys_x), hi(phys_x), 0x09, 0x30, 0x81, 0x02], // x
        &[
            0x26,
            lo(max_y),
            hi(max_y),
            0x46,
            lo(phys_y),
            hi(phys_y),
            0x09,
            0x31,
            0x81,
            0x02,
        ], // y
        &[0xC0],
    ]
    .concat();
    let mut d = vec![0x05, 0x0D, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x01]; // Touch Pad, application collection, report 1
    for _ in 0..CONTACTS {
        d.extend(&finger);
    }
    d.extend([
        0x55, 0x0C, 0x66, 0x01, 0x10, 0x47, 0xFF, 0xFF, 0x00, 0x00, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x75, 0x10, 0x95,
        0x01, 0x05, 0x0D, 0x09, 0x56, 0x81, 0x02, // scan time (100 µs)
    ]);
    d.extend([0x55, 0x00, 0x65, 0x00, 0x35, 0x00, 0x45, 0x00]); // units off again
    d.extend([0x09, 0x54, 0x15, 0x00, 0x25, 0x7F, 0x95, 0x01, 0x75, 0x08, 0x81, 0x02]); // contact count
    d.extend([
        0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x03, 0x81, 0x02, 0x95, 0x05,
        0x81, 0x03, // buttons 1-3, padding
    ]);
    d.extend([
        0x05, 0x0D, 0x85, 0x02, 0x09, 0x55, 0x09, 0x59, 0x15, 0x00, 0x25, 0x0F, 0x75, 0x04, 0x95, 0x02, 0xB1,
        0x02, // feature 2: contact count max, pad type
    ]);
    d.push(0xC0);
    d.extend([
        0x05, 0x0D, 0x09, 0x0E, 0xA1, 0x01, 0x85, 0x03, 0x09, 0x22, 0xA1, 0x02, 0x09, 0x52, 0x15, 0x00, 0x25, 0x0A,
        0x75, 0x08, 0x95, 0x01, 0xB1, 0x02, 0xC0, 0xC0, // configuration: feature 3, input mode
    ]);
    d
}

/// One touchpad frame as a report: CONTACTS × (flags, id, x, y), scan time, contact count, buttons.
pub fn touchpad_report(contacts: &[(u8, i32, i32, bool)], scan_time: u32, buttons: u8) -> Vec<u8> {
    let mut r = vec![1u8];
    for i in 0..CONTACTS {
        match contacts.get(i) {
            Some(&(slot, x, y, tip)) => {
                r.extend([
                    0x01 | if tip { 0x02 } else { 0 },
                    slot & 0x0F,
                    lo(x),
                    hi(x),
                    lo(y),
                    hi(y),
                ]);
            }
            None => r.extend([0; 6]),
        }
    }
    let t = (scan_time & 0xFFFF) as i32;
    r.extend([lo(t), hi(t), contacts.len().min(CONTACTS) as u8, buttons]);
    r
}
