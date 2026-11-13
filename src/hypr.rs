//! Hyprland's IPC socket: where the cursor is, the monitor whose outer side is the crossing edge, hiding and warping
//! the cursor. Requests are synchronous on Hyprland's side but cheap (a cursorpos round trip is ~0.1 ms).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

/// A side of a screen: where the phone is, seen from the computer's screen, or which of the phone's edges faces it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn parse(s: &str) -> Option<Edge> {
        Some(match s {
            "left" => Edge::Left,
            "right" => Edge::Right,
            "top" => Edge::Top,
            "bottom" => Edge::Bottom,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Right => "right",
            Edge::Top => "top",
            Edge::Bottom => "bottom",
        }
    }

    pub fn opposite(self) -> Edge {
        match self {
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
        }
    }

    /// A left or right edge: pushed sideways, runs vertically.
    pub fn sideways(self) -> bool {
        matches!(self, Edge::Left | Edge::Right)
    }

    /// +1 when moving towards the edge is positive along its axis (x for sideways edges, y otherwise).
    pub fn sign(self) -> f64 {
        match self {
            Edge::Left | Edge::Top => -1.0,
            Edge::Right | Edge::Bottom => 1.0,
        }
    }

    /// The component of a movement that goes towards this edge.
    pub fn into(self, dx: f64, dy: f64) -> f64 {
        (if self.sideways() { dx } else { dy }) * self.sign()
    }
}

/// The monitor on the crossing side, in layout coordinates (logical pixels).
#[derive(Clone, Debug)]
pub struct Monitor {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Monitor {
    /// How long `edge` is.
    pub fn length(&self, edge: Edge) -> f64 {
        if edge.sideways() { self.h } else { self.w }
    }

    /// Where along `edge` the point (x, y) is, if it is on that edge.
    pub fn on_edge(&self, edge: Edge, x: f64, y: f64) -> Option<f64> {
        let inside = x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h;
        let on = match edge {
            Edge::Left => x <= self.x + 0.5,
            Edge::Right => x >= self.x + self.w - 1.5,
            Edge::Top => y <= self.y + 0.5,
            Edge::Bottom => y >= self.y + self.h - 1.5,
        };
        (inside && on).then(|| if edge.sideways() { y - self.y } else { x - self.x })
    }

    /// The point just inside `edge`, `along` it.
    pub fn just_inside(&self, edge: Edge, along: f64) -> (f64, f64) {
        let along = along.clamp(0.0, self.length(edge) - 1.0);
        match edge {
            Edge::Left => (self.x + 2.0, self.y + along),
            Edge::Right => (self.x + self.w - 3.0, self.y + along),
            Edge::Top => (self.x + along, self.y + 2.0),
            Edge::Bottom => (self.x + along, self.y + self.h - 3.0),
        }
    }
}

pub struct Hypr {
    socket: PathBuf,
}

impl Hypr {
    pub fn new() -> Result<Hypr> {
        let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR not set")?;
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").context("not running under Hyprland")?;
        Ok(Hypr {
            socket: PathBuf::from(runtime).join("hypr").join(sig).join(".socket.sock"),
        })
    }

    fn request(&self, req: &str) -> Result<String> {
        let mut s = UnixStream::connect(&self.socket).context("Hyprland socket")?;
        s.write_all(req.as_bytes())?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        Ok(out)
    }

    pub fn cursor(&self) -> Result<(f64, f64)> {
        let v: Value = serde_json::from_str(&self.request("j/cursorpos")?)?;
        Ok((v["x"].as_f64().unwrap_or(0.0), v["y"].as_f64().unwrap_or(0.0)))
    }

    /// The outermost monitor towards `edge`; its outer side is where the phone sits.
    pub fn edge_monitor(&self, edge: Edge) -> Result<Monitor> {
        let v: Value = serde_json::from_str(&self.request("j/monitors")?)?;
        let mons: Vec<Monitor> = v
            .as_array()
            .ok_or_else(|| anyhow!("no monitors"))?
            .iter()
            .filter(|m| !m["disabled"].as_bool().unwrap_or(false))
            .map(|m| {
                let scale = m["scale"].as_f64().unwrap_or(1.0);
                let (pw, ph) = (m["width"].as_f64().unwrap_or(0.0), m["height"].as_f64().unwrap_or(0.0));
                let rotated = m["transform"].as_i64().unwrap_or(0) % 2 == 1;
                let (pw, ph) = if rotated { (ph, pw) } else { (pw, ph) };
                Monitor {
                    name: m["name"].as_str().unwrap_or("").to_string(),
                    x: m["x"].as_f64().unwrap_or(0.0),
                    y: m["y"].as_f64().unwrap_or(0.0),
                    w: (pw / scale).round(),
                    h: (ph / scale).round(),
                }
            })
            .collect();
        let key = |m: &Monitor| match edge {
            Edge::Left => -m.x,
            Edge::Right => m.x + m.w,
            Edge::Top => -m.y,
            Edge::Bottom => m.y + m.h,
        };
        mons.into_iter()
            .max_by(|a, b| key(a).total_cmp(&key(b)))
            .ok_or_else(|| anyhow!("no monitors"))
    }

    pub fn set_cursor_hidden(&self, hidden: bool) {
        let _ = self.request(&format!("eval hl.config({{cursor={{invisible={hidden}}}}})"));
    }

    pub fn move_cursor(&self, x: f64, y: f64) {
        let _ = self.request(&format!(
            "dispatch hl.dsp.cursor.move({{x={}, y={}}})",
            x.round(),
            y.round()
        ));
    }
}
