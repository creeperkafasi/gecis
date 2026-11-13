//! The computer's input devices: finding them, and following touchpads and mice frame by frame.

use std::time::SystemTime;

use evdev::raw_stream::RawDevice;
use evdev::{AbsoluteAxisCode as Abs, EventType, KeyCode as K, PropType, RelativeAxisCode as Rel};

use crate::hid;

pub enum Kind {
    Keyboard,
    Touchpad(Touchpad),
    Mouse(Mouse),
}

pub struct Device {
    pub dev: RawDevice,
    pub kind: Kind,
    pub dead: bool,
}

/// Readable keyboards (they type letters, or only have media keys: a laptop's hotkeys), touchpads and mice.
pub fn find() -> Vec<Device> {
    let mut out = vec![];
    for (_, dev) in evdev::raw_stream::enumerate() {
        let keys = dev.supported_keys();
        let has = |k: K| keys.is_some_and(|s| s.contains(k));
        let abs = dev.supported_absolute_axes();
        let rel = dev.supported_relative_axes();
        let kind = if has(K::KEY_A) && has(K::KEY_ENTER) && has(K::KEY_SPACE)
            || keys.is_some_and(|s| s.iter().any(|k| hid::consumer_bit(k.0).is_some()))
        {
            Kind::Keyboard
        } else if abs.is_some_and(|a| a.contains(Abs::ABS_MT_POSITION_X))
            && has(K::BTN_TOOL_FINGER)
            && dev.properties().contains(PropType::POINTER)
        {
            match Touchpad::new(&dev) {
                Some(t) => Kind::Touchpad(t),
                None => continue,
            }
        } else if rel.is_some_and(|r| r.contains(Rel::REL_X) && r.contains(Rel::REL_Y)) && has(K::BTN_LEFT) {
            Kind::Mouse(Mouse::default())
        } else {
            continue;
        };
        out.push(Device { dev, kind, dead: false });
    }
    out
}

fn button_bit(code: u16) -> Option<u8> {
    Some(match K(code) {
        K::BTN_LEFT => 0x01,
        K::BTN_RIGHT => 0x02,
        K::BTN_MIDDLE => 0x04,
        _ => return None,
    })
}

/// What one input frame did, for the edge.
pub struct Frame {
    /// movement of a lone finger (or the mouse) in mm, + = right / down
    pub dx_mm: f64,
    pub dy_mm: f64,
}

/// Follows a Linux multitouch (protocol B) touchpad slot by slot and turns each frame into one HID report.
pub struct Touchpad {
    max_x: i32,
    max_y: i32,
    res_x: f64,
    res_y: f64,
    slot: usize,
    fingers: Vec<(usize, [i32; 2])>, // slot → position while down, in touch order
    lifted: Vec<usize>,              // slots that came up this frame: sent once more with tip off
    buttons: u8,
    lone: Option<(usize, [i32; 2])>, // the only finger's slot and position at the last frame
}

impl Touchpad {
    fn new(dev: &RawDevice) -> Option<Touchpad> {
        let mut x = None;
        let mut y = None;
        for (code, info) in dev.get_absinfo().ok()? {
            if code == Abs::ABS_MT_POSITION_X {
                x = Some(info);
            } else if code == Abs::ABS_MT_POSITION_Y {
                y = Some(info);
            }
        }
        let (x, y) = (x?, y?);
        let res = |r: i32| if r > 0 { r as f64 } else { 32.0 }; // units per mm
        Some(Touchpad {
            max_x: x.maximum(),
            max_y: y.maximum(),
            res_x: res(x.resolution()),
            res_y: res(y.resolution()),
            slot: 0,
            fingers: vec![],
            lifted: vec![],
            buttons: 0,
            lone: None,
        })
    }

    pub fn descriptor(&self) -> Vec<u8> {
        // 0.1 mm
        let phys = |max: i32, res: f64| (max as f64 / res * 10.0).round() as i32;
        hid::touchpad_descriptor(
            self.max_x,
            self.max_y,
            phys(self.max_x, self.res_x),
            phys(self.max_y, self.res_y),
        )
    }

    pub fn fingers_down(&self) -> usize {
        self.fingers.len()
    }

    /// Where each finger is now, in mm.
    pub fn positions_mm(&self) -> Vec<(usize, f64, f64)> {
        self.fingers
            .iter()
            .map(|(s, [x, y])| (*s, *x as f64 / self.res_x, *y as f64 / self.res_y))
            .collect()
    }

    /// Feed one evdev event; at the end of a frame (SYN_REPORT) returns its HID report and what it did.
    pub fn event(&mut self, ty: EventType, code: u16, value: i32, time: SystemTime) -> Option<(Vec<u8>, Frame)> {
        match ty {
            EventType::ABSOLUTE => match Abs(code) {
                Abs::ABS_MT_SLOT => self.slot = value.max(0) as usize,
                Abs::ABS_MT_TRACKING_ID => {
                    if value < 0 {
                        self.fingers.retain(|(s, _)| *s != self.slot);
                        self.lifted.push(self.slot);
                    } else {
                        self.fingers.retain(|(s, _)| *s != self.slot);
                        self.fingers.push((self.slot, [0, 0]));
                        self.lifted.retain(|&s| s != self.slot);
                    }
                }
                Abs::ABS_MT_POSITION_X | Abs::ABS_MT_POSITION_Y => {
                    let axis = (code == Abs::ABS_MT_POSITION_Y.0) as usize;
                    if let Some((_, p)) = self.fingers.iter_mut().find(|(s, _)| *s == self.slot) {
                        p[axis] = value;
                    }
                }
                _ => {}
            },
            EventType::KEY => {
                if let Some(bit) = button_bit(code) {
                    self.buttons = if value != 0 {
                        self.buttons | bit
                    } else {
                        self.buttons & !bit
                    };
                }
            }
            EventType::SYNCHRONIZATION if code == 0 => {
                let lone = match self.fingers.as_slice() {
                    [(s, p)] if self.buttons == 0 => Some((*s, *p)),
                    _ => None,
                };
                let (dx_mm, dy_mm) = match (self.lone, lone) {
                    (Some((a, p0)), Some((b, p1))) if a == b => {
                        ((p1[0] - p0[0]) as f64 / self.res_x, (p1[1] - p0[1]) as f64 / self.res_y)
                    }
                    _ => (0.0, 0.0),
                };
                self.lone = lone;
                let t = time.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default();
                let scan = (t.as_secs() * 10000 + t.subsec_micros() as u64 / 100) as u32;
                return Some((self.report(scan), Frame { dx_mm, dy_mm }));
            }
            _ => {}
        }
        None
    }

    pub fn report(&mut self, scan_time: u32) -> Vec<u8> {
        let mut contacts: Vec<(u8, i32, i32, bool)> = self
            .fingers
            .iter()
            .map(|(s, [x, y])| (*s as u8, *x, *y, true))
            .collect();
        contacts.extend(self.lifted.drain(..).map(|s| (s as u8, 0, 0, false)));
        contacts.truncate(hid::CONTACTS);
        hid::touchpad_report(&contacts, scan_time, self.buttons)
    }

    /// Everything up, as the phone should see it when input leaves it.
    pub fn release(&mut self) -> Vec<u8> {
        let mut contacts: Vec<(u8, i32, i32, bool)> =
            self.fingers.iter().map(|(s, _)| (*s as u8, 0, 0, false)).collect();
        contacts.truncate(hid::CONTACTS);
        hid::touchpad_report(&contacts, 0, 0)
    }
}

/// One mouse frame: buttons, dx, dy, wheel, pan.
pub type MouseReport = (u8, i32, i32, i32, i32);

/// A relative mouse, summed per frame.
#[derive(Default)]
pub struct Mouse {
    pub buttons: u8,
    dx: i32,
    dy: i32,
    wheel: i32,
    pan: i32,
}

/// Mouse counts per mm, for the push resistance (a ~1000 cpi mouse).
const COUNTS_PER_MM: f64 = 40.0;

impl Mouse {
    /// At the end of a frame: (buttons, dx, dy, wheel, pan) and what it did.
    pub fn event(&mut self, ty: EventType, code: u16, value: i32) -> Option<(MouseReport, Frame)> {
        match ty {
            EventType::RELATIVE => match Rel(code) {
                Rel::REL_X => self.dx += value,
                Rel::REL_Y => self.dy += value,
                Rel::REL_WHEEL => self.wheel += value,
                Rel::REL_HWHEEL => self.pan += value,
                _ => {}
            },
            EventType::KEY => {
                if let Some(bit) = button_bit(code) {
                    self.buttons = if value != 0 {
                        self.buttons | bit
                    } else {
                        self.buttons & !bit
                    };
                }
            }
            EventType::SYNCHRONIZATION if code == 0 => {
                let out = (self.buttons, self.dx, self.dy, self.wheel, self.pan);
                let free = self.buttons == 0;
                let mm = |v: i32| if free { v as f64 / COUNTS_PER_MM } else { 0.0 };
                let frame = Frame {
                    dx_mm: mm(self.dx),
                    dy_mm: mm(self.dy),
                };
                (self.dx, self.dy, self.wheel, self.pan) = (0, 0, 0, 0);
                return Some((out, frame));
            }
            _ => {}
        }
        None
    }
}
