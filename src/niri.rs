//! Niri's IPC socket: the monitor whose outer side is the crossing edge.
//! The cursor goes through Wayland, in `overlay.rs`: the overlay notices it on the edge, hides it and warps it.

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;

use crate::compositor::{Edge, Monitor, pick_edge_monitor};

pub struct Niri {
    socket: PathBuf,
    /// Global bounding rectangle `[x, y, w, h]` across all active outputs, for `zwlr_virtual_pointer_v1`.
    bounds: RefCell<[f64; 4]>,
}

impl Niri {
    pub fn new() -> Result<Niri> {
        let socket = PathBuf::from(std::env::var_os("NIRI_SOCKET").context("not running under Niri")?);
        Ok(Niri {
            socket,
            bounds: RefCell::new([0.0, 0.0, 1.0, 1.0]),
        })
    }

    fn request(&self, req: &str) -> Result<Value> {
        let mut stream = UnixStream::connect(&self.socket).context("Niri IPC socket")?;
        stream.set_read_timeout(Some(Duration::from_millis(500)))?;
        stream.set_write_timeout(Some(Duration::from_millis(500)))?;
        stream.write_all(req.as_bytes())?;
        stream.write_all(b"\n")?;
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line)?;
        let v: Value = serde_json::from_str(&line).context("invalid JSON from Niri IPC")?;
        if let Some(err) = v.get("Err") {
            return Err(anyhow!("Niri IPC error: {err}"));
        }
        v.get("Ok")
            .cloned()
            .ok_or_else(|| anyhow!("unexpected Niri IPC reply: {v}"))
    }

    fn fetch_monitors(&self) -> Result<Vec<Monitor>> {
        let v = self.request("\"Outputs\"")?;
        let (mons, bounds) = parse_outputs(&v)?;
        if let Some(b) = bounds {
            *self.bounds.borrow_mut() = b;
        }
        Ok(mons)
    }

    pub fn bounds(&self) -> [f64; 4] {
        *self.bounds.borrow()
    }

    pub fn edge_monitor(&self, edge: Edge) -> Result<Monitor> {
        let mons = self.fetch_monitors()?;
        pick_edge_monitor(mons, edge)
    }
}

fn parse_outputs(v: &Value) -> Result<(Vec<Monitor>, Option<[f64; 4]>)> {
    let outputs = v
        .get("Outputs")
        .and_then(|o| o.as_object())
        .ok_or_else(|| anyhow!("no outputs in Niri reply"))?;

    let mut mons = Vec::new();
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (key, out) in outputs {
        let logical = &out["logical"];
        if logical.is_null() {
            continue;
        }
        let name = out["name"].as_str().unwrap_or(key).to_string();
        let x = logical["x"].as_f64().unwrap_or(0.0);
        let y = logical["y"].as_f64().unwrap_or(0.0);
        let w = logical["width"].as_f64().unwrap_or(0.0);
        let h = logical["height"].as_f64().unwrap_or(0.0);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
        mons.push(Monitor { name, x, y, w, h });
    }
    let bounds = (!mons.is_empty()).then(|| [min_x, min_y, (max_x - min_x).max(1.0), (max_y - min_y).max(1.0)]);
    Ok((mons, bounds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_outputs_and_picks_outermost() {
        let reply = json!({
            "Outputs": {
                "DP-1": {
                    "name": "DP-1",
                    "logical": { "x": 1920, "y": 0, "width": 2560, "height": 1440 }
                },
                "eDP-1": {
                    "name": "eDP-1",
                    "logical": { "x": 0, "y": 360, "width": 1920, "height": 1080 }
                },
                "HDMI-A-1": {
                    "name": "HDMI-A-1",
                    "logical": null
                }
            }
        });
        let (mons, bounds) = parse_outputs(&reply).unwrap();
        assert_eq!(mons.len(), 2);
        assert_eq!(bounds, Some([0.0, 0.0, 4480.0, 1440.0]));
        assert_eq!(pick_edge_monitor(mons.clone(), Edge::Left).unwrap().name, "eDP-1");
        assert_eq!(pick_edge_monitor(mons, Edge::Right).unwrap().name, "DP-1");
    }
}
