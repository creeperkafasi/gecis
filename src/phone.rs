//! The phone, over adb (USB or wireless). Two channels:
//!
//! - `adb shell hid -`: the virtual keyboard, media keys, touchpad and mouse (Android's uhid shell tool), as in
//!   immergreen-launcher's tools/pc-input.py.
//! - the Gecis app's socket (`adb forward` → `localabstract:gecis`, served by its accessibility service): the
//!   phone's side of the film, and where the phone's pointer touches its edge.
//!
//! and a third alongside: the shared clipboard's helper, run from the Gecis app's APK as the shell user (Clip.kt).
//!
//! A background thread keeps them open: when the stream dies or stalls (wireless adb on a roaming network), it waits
//! for the phone and reopens it, registering the devices afresh.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::compositor::Edge;
use crate::hid::{self, CONTACTS, KEYBOARD, MEDIA, MOUSE, TOUCHPAD};

/// The phone's touchpad driver sets the device's input mode at setup and waits for an answer before it takes touches;
/// the `hid` tool can't answer cleanly, so the request times out: the touchpad works this long after registering.
pub const TOUCHPAD_SETUP: Duration = Duration::from_millis(6500);
const RETRY: Duration = Duration::from_secs(2);
const HEARTBEAT: Duration = Duration::from_secs(5);
const PROBE: Duration = Duration::from_secs(4); // a round trip slower than this counts as a stalled connection
const PING: Duration = Duration::from_secs(1); // the Gecis app is pinged this often…
const LATENCIES: usize = 300; // round trips kept for the TUI's graph
const SILENT: Duration = Duration::from_millis(3500); // …and counts as gone after this long without a word

pub enum Event {
    /// the input stream came up or went down
    Up(bool),
    /// the Gecis app: the phone's screen size (px, current orientation)
    Screen { w: f64, h: f64 },
    /// the phone's pointer is on its facing edge at this point along it (px), or left it
    Edge(Option<f64>),
    /// where the phone is, seen from the computer's screen (its NFC sticker was touched, or it remembers)
    Side(Edge),
    /// the Gecis app started or stopped answering
    Answering(bool),
    /// the pointer broke back through the phone's edge here (the phone measures that push itself)
    Cross(f64),
    /// the phone's clipboard changed to this text
    Clip(String),
    /// … or to these files or images: (URI, MIME type), read with [Phone::fetch]
    Files(Vec<(String, String)>),
}

fn items(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| {
            let mime = i["mime"].as_str().unwrap_or("application/octet-stream");
            Some((i["uri"].as_str()?.to_string(), mime.to_string()))
        })
        .collect()
}

/// An ip:port serial, which `adb connect` can always reach again (unlike a phone adb found over mDNS).
fn is_address(serial: &str) -> bool {
    serial.contains(':') && !serial.contains("._adb")
}

/// Runs a command, giving up after `timeout`; its stdout.
fn run(cmd: &mut Command, timeout: Duration) -> String {
    let Ok(mut child) = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < timeout => thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
        }
    }
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut s, &mut out);
    }
    out
}

struct Stream {
    epoch: u64,
    child: Child,
    stdin: ChildStdin,
}

#[derive(Default)]
struct Keys {
    modifiers: u8,
    keys: Vec<u8>, // at most six, in press order
    media: u8,
    buttons: u8,
}

pub struct Phone {
    serial: Mutex<Option<String>>,
    chosen: bool, // else picked from `adb devices` on each attempt
    touchpad: Option<Vec<u8>>,
    side: Edge, // where the phone is until it says otherwise
    stream: Mutex<Option<Stream>>,
    control: Mutex<Option<(TcpStream, u16)>>,
    clip: Mutex<Option<Child>>,         // the clipboard helper…
    clip_in: Mutex<Option<ChildStdin>>, // …and where it reads (apart: a write stuck on it mustn't keep it from being killed)
    answering: AtomicBool,              // the Gecis app on `control` is talking
    heard: Mutex<Instant>,              // when it last did
    pinged: Mutex<VecDeque<Instant>>,   // pings it hasn't answered yet
    latency: Mutex<VecDeque<u64>>,      // its answers' round trips, ms
    revived: Mutex<Option<Instant>>,    // when its service was last restarted ([Phone::revive])
    keys: Mutex<Keys>,
    epoch: AtomicU64,
    up: AtomicBool,
    lost: (Mutex<bool>, Condvar),
    stopping: AtomicBool,
    events: Mutex<mpsc::Sender<Event>>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Phone {
    /// `touchpad`: the touchpad descriptor, if the computer has one. `side`: where the phone is until it says
    /// otherwise. `wake` pokes the main loop after each event.
    pub fn start(
        serial: Option<String>,
        touchpad: Option<Vec<u8>>,
        side: Edge,
        events: mpsc::Sender<Event>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Phone> {
        let phone = Arc::new(Phone {
            chosen: serial.is_some(),
            serial: Mutex::new(serial),
            touchpad,
            side,
            stream: Mutex::new(None),
            control: Mutex::new(None),
            clip: Mutex::new(None),
            clip_in: Mutex::new(None),
            answering: AtomicBool::new(false),
            heard: Mutex::new(Instant::now()),
            pinged: Mutex::default(),
            latency: Mutex::default(),
            revived: Mutex::new(None),
            keys: Mutex::new(Keys::default()),
            epoch: AtomicU64::new(0),
            up: AtomicBool::new(false),
            lost: (Mutex::new(false), Condvar::new()),
            stopping: AtomicBool::new(false),
            events: Mutex::new(events),
            wake: Box::new(wake),
        });
        let p = phone.clone();
        thread::spawn(move || p.keep_connected());
        phone
    }

    pub fn is_up(&self) -> bool {
        self.up.load(Ordering::SeqCst)
    }

    /// The Gecis app is connected and answering: the phone's edge works, so the pointer can come back by it.
    pub fn has_control(&self) -> bool {
        self.answering.load(Ordering::SeqCst)
    }

    fn emit(&self, e: Event) {
        let _ = self.events.lock().unwrap().send(e);
        (self.wake)();
    }

    /// Round trips to the Gecis app in ms, one a second, oldest first.
    pub fn latency(&self) -> Vec<u64> {
        self.latency.lock().unwrap().iter().copied().collect()
    }

    pub fn serial(&self) -> Option<String> {
        self.serial.lock().unwrap().clone()
    }

    fn adb(&self, args: &[&str], timeout: Duration) -> String {
        let mut cmd = Command::new("adb");
        if let Some(s) = self.serial()
            && !matches!(args[0], "connect" | "disconnect" | "devices")
        {
            cmd.args(["-s", &s]);
        }
        run(cmd.args(args), timeout)
    }

    fn keep_connected(self: Arc<Self>) {
        while !self.stopping.load(Ordering::SeqCst) {
            if self.reachable() {
                self.open();
                loop {
                    let (lock, cv) = &self.lost;
                    let guard = lock.lock().unwrap();
                    let (mut lost, _) = cv.wait_timeout_while(guard, HEARTBEAT, |l| !*l).unwrap();
                    if *lost {
                        *lost = false;
                        break;
                    }
                    drop(lost);
                    if !self.reachable() {
                        // the stream can't tell: writes still fit the pipe on a dead link
                        say!("phone connection stalled");
                        self.lose(self.epoch.load(Ordering::SeqCst));
                        if let Some(s) = self.serial().filter(|s| is_address(s)) {
                            self.adb(&["disconnect", &s], PROBE); // the next attempt connects afresh
                        }
                    } else if self.control.lock().unwrap().is_none() {
                        self.connect_control();
                    }
                }
            }
            if !self.stopping.load(Ordering::SeqCst) {
                thread::sleep(RETRY);
            }
        }
    }

    /// A round trip to the phone (not `adb get-state`: on a stalled Wi-Fi link adb still lists the phone).
    fn reachable(&self) -> bool {
        if let Some(s) = self.serial().filter(|s| is_address(s)) {
            self.adb(&["connect", &s], Duration::from_secs(10)); // a no-op when already connected
        }
        let answers =
            |serial: &str| run(Command::new("adb").args(["-s", serial, "shell", "echo", "ok"]), PROBE).trim() == "ok";
        if self.chosen {
            return self.serial().is_some_and(|s| answers(&s));
        }
        // several entries are usually one phone reached two ways: prefer the address, which survives roaming. Some
        // can be dead (wireless debugging restarted, and adb still lists the phone's old mDNS name): the first that
        // answers, then
        let out = self.adb(&["devices"], PROBE);
        let listed: Vec<&str> = out
            .lines()
            .skip(1)
            .filter(|l| l.ends_with("\tdevice"))
            .filter_map(|l| l.split('\t').next())
            .collect();
        let pick = listed
            .iter()
            .filter(|s| is_address(s))
            .chain(listed.iter().filter(|s| !is_address(s)))
            .find(|s| answers(s));
        if let Some(pick) = pick {
            *self.serial.lock().unwrap() = Some(pick.to_string());
        }
        pick.is_some()
    }

    fn open(self: &Arc<Self>) {
        let mut cmd = Command::new("adb");
        if let Some(s) = self.serial() {
            cmd.args(["-s", &s]);
        }
        let Ok(mut child) = cmd
            .args(["shell", "hid", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        // Never block on the phone: a write that doesn't fit the pipe means adb stopped moving data, and blocking
        // there would freeze the grabbed keyboard. Each message is under PIPE_BUF, so it goes whole or not at all.
        unsafe {
            let fd = stdin.as_raw_fd();
            libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK);
        }
        let epoch = self.epoch.fetch_add(1, Ordering::SeqCst) + 1;
        *self.stream.lock().unwrap() = Some(Stream { epoch, child, stdin });
        *self.keys.lock().unwrap() = Keys::default();
        // the tool reports the touchpad driver's SET_REPORT on stdout; keep the pipe drained (see TOUCHPAD_SETUP)
        let p = self.clone();
        thread::spawn(move || {
            let mut r = stdout;
            let mut buf = [0u8; 4096];
            while matches!(std::io::Read::read(&mut r, &mut buf), Ok(n) if n > 0) {}
            p.lose(epoch);
        });
        let dev = |name: &str, pid: u16, descriptor: Value| json!({"command": "register", "name": name, "vid": 0x18D1, "pid": pid, "bus": "usb", "descriptor": descriptor});
        self.send(
            KEYBOARD,
            dev("Computer keyboard (gecis)", 0x4EF0, json!(hid::KEYBOARD_DESCRIPTOR)),
        );
        self.send(
            MEDIA,
            dev("Computer media keys (gecis)", 0x4EF1, json!(hid::media_descriptor())),
        );
        self.send(
            MOUSE,
            dev("Computer mouse (gecis)", 0x4EF2, json!(hid::MOUSE_DESCRIPTOR)),
        );
        if let Some(desc) = &self.touchpad {
            let mut reg = dev("Computer touchpad (gecis)", 0x4EF3, json!(desc));
            // feature 2: up to CONTACTS contacts, pad type 0; feature 3: input mode (touchpad)
            reg["feature_reports"] = json!([{"id": 2, "data": [2, CONTACTS]}, {"id": 3, "data": [3, 3]}]);
            self.send(TOUCHPAD, reg);
        }
        if self.stream.lock().unwrap().as_ref().map(|s| s.epoch) != Some(epoch) {
            return; // died while registering
        }
        self.up.store(true, Ordering::SeqCst);
        let ready = if self.touchpad.is_some() {
            format!(", touchpad ready in ~{:.0}s", TOUCHPAD_SETUP.as_secs_f32())
        } else {
            String::new()
        };
        say!(
            "phone connected ({}){ready}",
            self.serial().unwrap_or("adb default".into())
        );
        self.emit(Event::Up(true));
        // lets the app's own Restart button bring its edge service back once the system has killed it
        self.adb(
            &[
                "shell",
                "pm",
                "grant",
                "dev.denizt.gecis",
                "android.permission.WRITE_SECURE_SETTINGS",
            ],
            PROBE,
        );
        self.connect_control();
        self.open_clip();
    }

    fn open_clip(self: &Arc<Self>) {
        let out = self.adb(&["shell", "pm", "path", "dev.denizt.gecis"], PROBE);
        let Some(apk) = out.lines().find_map(|l| l.trim().strip_prefix("package:")) else {
            say!("the Gecis app isn't installed: no shared clipboard");
            return;
        };
        let mut cmd = Command::new("adb");
        if let Some(s) = self.serial() {
            cmd.args(["-s", &s]);
        }
        let classpath = format!("CLASSPATH={apk}");
        let Ok(mut child) = cmd
            .args(["shell", &classpath, "app_process", "/", "dev.denizt.gecis.Clip"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let stdout = child.stdout.take().unwrap();
        *self.clip_in.lock().unwrap() = child.stdin.take();
        if let Some(mut old) = self.clip.lock().unwrap().replace(child) {
            let _ = old.kill();
            let _ = old.wait();
        }
        let p = self.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match v["t"].as_str() {
                    Some("clip") => {
                        if let Some(text) = v["text"].as_str() {
                            p.emit(Event::Clip(text.to_string()));
                        }
                    }
                    Some("files") => {
                        let items = items(&v["items"]);
                        if !items.is_empty() {
                            p.emit(Event::Files(items));
                        }
                    }
                    _ => {}
                }
            }
        });
    }

    fn close_clip(&self) {
        if let Some(mut c) = self.clip.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        *self.clip_in.lock().unwrap() = None;
    }

    /// The laptop's clipboard changed to this text: the phone's too. Blocks while adb is slow to take it.
    pub fn clip(&self, text: &str) {
        self.clip_send(json!({"t": "set", "text": text}));
    }

    /// … or to these files, already [put](Phone::put) on the phone: (URI, MIME type).
    pub fn clip_files(&self, items: &[(String, String)]) {
        let items: Vec<Value> = items
            .iter()
            .map(|(uri, mime)| json!({"uri": uri, "mime": mime}))
            .collect();
        self.clip_send(json!({"t": "files", "items": items}));
    }

    fn clip_send(&self, msg: Value) {
        let mut data = serde_json::to_vec(&msg).unwrap();
        data.push(b'\n');
        if let Some(w) = self.clip_in.lock().unwrap().as_mut() {
            let _ = w.write_all(&data);
        }
    }

    /// Runs the phone's `content` tool (as the shell user) with `input` on its stdin and its stdout to `output`; its
    /// stdout if piped, None if it failed (it says so on stderr, and exits 0 regardless).
    fn content(&self, args: &[&str], input: Option<&mut dyn Read>, output: Stdio) -> Option<Vec<u8>> {
        let mut cmd = Command::new("adb");
        if let Some(s) = self.serial() {
            cmd.args(["-s", &s]);
        }
        cmd.args(["shell", "-T", "content"]); // -T: no tty, so the bytes go through untouched
        for a in args {
            cmd.arg(format!("'{}'", a.replace('\'', r"'\''"))); // the phone's shell splits them again
        }
        let mut child = cmd
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(output)
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        if let Some(r) = input {
            let mut w = child.stdin.take().unwrap();
            if std::io::copy(r, &mut w).is_err() {
                let _ = child.kill();
            }
        }
        let out = child.wait_with_output().ok()?;
        (out.status.success() && out.stderr.is_empty()).then_some(out.stdout)
    }

    /// Writes a file to the phone at this URI (the Gecis app's provider, ClipFiles.kt).
    pub fn put(&self, uri: &str, data: &mut dyn Read) -> bool {
        self.content(&["write", "--uri", uri], Some(data), Stdio::null())
            .is_some()
    }

    /// Reads a file the phone's clipboard holds, into `to` (piped: returned).
    pub fn fetch(&self, uri: &str, to: Stdio) -> Option<Vec<u8>> {
        self.content(&["read", "--uri", uri], None, to)
    }

    /// The file name a URI's provider gives it.
    pub fn name(&self, uri: &str) -> Option<String> {
        let out = self.content(
            &["query", "--uri", uri, "--projection", "_display_name"],
            None,
            Stdio::piped(),
        )?;
        let out = String::from_utf8_lossy(&out);
        let name = out.lines().next()?.split_once("_display_name=")?.1.trim();
        (!name.is_empty() && name != "NULL").then(|| name.to_string())
    }

    fn lose(&self, epoch: u64) {
        let stream = {
            let mut s = self.stream.lock().unwrap();
            if s.as_ref().map(|s| s.epoch) != Some(epoch) {
                return;
            }
            s.take()
        };
        self.up.store(false, Ordering::SeqCst);
        if let Some(mut s) = stream {
            let _ = s.child.kill(); // the phone's `hid` goes with it, and its devices with that
            let _ = s.child.wait();
        }
        self.drop_control();
        self.close_clip();
        if !self.stopping.load(Ordering::SeqCst) {
            say!("phone connection lost; reconnecting…");
            self.emit(Event::Up(false));
        }
        let (lock, cv) = &self.lost;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    fn send(&self, device: u8, mut cmd: Value) {
        cmd["id"] = json!(device);
        let mut data = serde_json::to_vec(&cmd).unwrap();
        data.push(b'\n');
        let epoch = {
            let mut s = self.stream.lock().unwrap();
            let Some(stream) = s.as_mut() else { return };
            let n = unsafe { libc::write(stream.stdin.as_raw_fd(), data.as_ptr().cast(), data.len()) };
            if n == data.len() as isize {
                return;
            }
            stream.epoch
        };
        self.lose(epoch);
    }

    // ───── the Gecis app's socket ─────

    fn connect_control(self: &Arc<Self>) {
        let out = self.adb(&["forward", "tcp:0", "localabstract:gecis"], PROBE);
        let Ok(port) = out.trim().parse::<u16>() else { return };
        let stream = TcpStream::connect(("127.0.0.1", port)).ok().and_then(|s| {
            s.set_nodelay(true).ok()?;
            s.set_write_timeout(Some(Duration::from_millis(100))).ok()?;
            let mut hello = serde_json::to_vec(&json!({"t": "hello", "side": self.side.name()})).ok()?;
            hello.push(b'\n');
            (&s).write_all(&hello).ok()?;
            Some(s)
        });
        let Some(stream) = stream else {
            self.adb(&["forward", "--remove", &format!("tcp:{port}")], PROBE);
            return;
        };
        let reader = stream.try_clone().unwrap();
        *self.control.lock().unwrap() = Some((stream, port));
        *self.heard.lock().unwrap() = Instant::now();
        self.pinged.lock().unwrap().clear();
        // A connection that accepts but never answers (the app wedged) must not count: everything waits for its
        // first word, and it's pinged; silent for SILENT, it's dropped and connected afresh on the heartbeat.
        let p = self.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(PING);
                if p.control.lock().unwrap().as_ref().map(|c| c.1) != Some(port) {
                    return;
                }
                if p.heard.lock().unwrap().elapsed() > SILENT {
                    say!("the Gecis app stopped answering; reconnecting");
                    p.drop_control_if(port);
                    return;
                }
                p.pinged.lock().unwrap().push_back(Instant::now());
                p.control(json!({"t": "ping"}));
            }
        });
        let p = self.clone();
        thread::spawn(move || {
            let mut answered = false;
            for line in BufReader::new(reader).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                answered = true;
                *p.heard.lock().unwrap() = Instant::now();
                if !p.answering.swap(true, Ordering::SeqCst) {
                    say!("Gecis app connected: the phone's side of the edge is live");
                    p.emit(Event::Answering(true));
                }
                match v["t"].as_str() {
                    Some("screen") => p.emit(Event::Screen {
                        w: v["w"].as_f64().unwrap_or(1080.0),
                        h: v["h"].as_f64().unwrap_or(2400.0),
                    }),
                    Some("edge") => p.emit(Event::Edge(v["y"].as_f64())),
                    Some("cross") => p.emit(Event::Cross(v["y"].as_f64().unwrap_or(0.0))),
                    Some("pong") => {
                        if let Some(sent) = p.pinged.lock().unwrap().pop_front() {
                            let mut l = p.latency.lock().unwrap();
                            if l.len() == LATENCIES {
                                l.pop_front();
                            }
                            l.push_back(sent.elapsed().as_millis() as u64);
                        }
                    }
                    Some("side") => {
                        if let Some(side) = v["side"].as_str().and_then(Edge::parse) {
                            p.emit(Event::Side(side));
                        }
                    }
                    _ => {}
                }
            }
            // the Gecis app's service isn't running (accessibility service off?) or went away: retried on the heartbeat
            p.drop_control_if(port);
            if !answered {
                p.revive();
            }
        });
    }

    /// The Gecis app's socket refused us though its edge service is turned on: turns it off and on again. After
    /// Android kills the app, the service can stay enabled but never bound again ("crashed"), or bound without its
    /// socket.
    fn revive(&self) {
        let last = *self.revived.lock().unwrap();
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(20)) {
            self.restart_service();
        }
    }

    /// Turns the app's edge service off and on again, if it's on.
    pub fn restart_service(&self) {
        const SERVICE: &str = "dev.denizt.gecis/dev.denizt.gecis.EdgeService";
        *self.revived.lock().unwrap() = Some(Instant::now()); // it's gone for a moment: no reviving meanwhile
        let key = "enabled_accessibility_services";
        let on = self
            .adb(&["shell", "settings", "get", "secure", key], PROBE)
            .trim()
            .to_string();
        if !on.split(':').any(|s| s == SERVICE) {
            say!("the phone's \"Gecis edge\" accessibility service is off: turn it on there");
            return;
        }
        let off: Vec<&str> = on.split(':').filter(|s| !s.is_empty() && *s != SERVICE).collect();
        let off = off.join(":");
        // one command, so losing the link in between can't leave it off; apart, or the system may only see the second
        let restart = format!("settings put secure {key} '{off}'; sleep 1; settings put secure {key} '{on}'");
        self.adb(&["shell", &restart], Duration::from_secs(10));
        say!("restarted the Gecis app's edge service");
    }

    /// Puts the phone on another side of the screen, as touching it to that side's sticker does: the app remembers
    /// it, moves its own edge and tells us.
    pub fn move_to(&self, side: Edge) {
        if !self.has_control() {
            self.emit(Event::Side(side));
            return;
        }
        let uri = format!("gecis://side/{}", side.name());
        self.adb(
            &[
                "shell",
                "am",
                "start",
                "-a",
                "android.nfc.action.NDEF_DISCOVERED",
                "-d",
                &uri,
            ],
            PROBE,
        );
    }

    /// Drops the connection to the Gecis app if it is still the one on `port`.
    fn drop_control_if(&self, port: u16) {
        if self.control.lock().unwrap().as_ref().map(|c| c.1) == Some(port) {
            self.drop_control();
        }
    }

    fn drop_control(&self) {
        if self.answering.swap(false, Ordering::SeqCst) {
            say!("Gecis app disconnected");
            self.emit(Event::Answering(false));
            self.emit(Event::Edge(None));
        }
        if let Some((s, port)) = self.control.lock().unwrap().take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
            let serial = self.serial();
            thread::spawn(move || {
                let mut cmd = Command::new("adb");
                if let Some(s) = serial {
                    cmd.args(["-s", &s]);
                }
                run(cmd.args(["forward", "--remove", &format!("tcp:{port}")]), PROBE);
            });
        }
    }

    /// A message for the Gecis app's side of the film.
    pub fn control(&self, msg: Value) {
        let mut c = self.control.lock().unwrap();
        if let Some((s, _)) = c.as_mut() {
            let mut data = serde_json::to_vec(&msg).unwrap();
            data.push(b'\n');
            if s.write_all(&data).is_err() {
                let _ = s.shutdown(std::net::Shutdown::Both); // the reader notices and cleans up
            }
        }
    }

    // ───── input ─────

    pub fn key(&self, code: u16, down: bool) {
        let mut k = self.keys.lock().unwrap();
        if let Some(bit) = hid::consumer_bit(code) {
            k.media = if down { k.media | bit } else { k.media & !bit };
            let r = k.media;
            drop(k);
            self.send(MEDIA, json!({"command": "report", "report": [r]}));
            return;
        }
        if let Some(bit) = hid::modifier_bit(code) {
            k.modifiers = if down { k.modifiers | bit } else { k.modifiers & !bit };
        } else if let Some(usage) = hid::usage(code) {
            if down && !k.keys.contains(&usage) {
                k.keys.push(usage);
            } else if !down {
                k.keys.retain(|&u| u != usage);
            }
        } else {
            return;
        }
        let mut report = vec![k.modifiers, 0];
        report.extend(k.keys.iter().take(6));
        report.resize(8, 0);
        drop(k);
        self.send(KEYBOARD, json!({"command": "report", "report": report}));
    }

    pub fn touch(&self, report: Vec<u8>) {
        self.send(TOUCHPAD, json!({"command": "report", "report": report}));
    }

    pub fn mouse(&self, buttons: Option<u8>, dx: i32, dy: i32, wheel: i32, pan: i32) {
        let b = {
            let mut k = self.keys.lock().unwrap();
            if let Some(b) = buttons {
                k.buttons = b;
            }
            k.buttons
        };
        self.send(
            MOUSE,
            json!({"command": "report", "report": hid::mouse_report(b, dx, dy, wheel, pan)}),
        );
    }

    /// Puts the pointer at the start (top or left end) of the phone's `facing` edge, then `steps` mouse counts along
    /// it. Android accelerates a report that comes within ~60 ms of the last one and moves an isolated one by a fixed
    /// gain, so the phone itself waits between the two (the `hid` tool's delay: no Wi-Fi jitter).
    pub fn place(&self, facing: Edge, steps: i32) {
        let out = facing.sign() as i32; // towards the edge, along its axis
        let (corner, step) = if facing.sideways() {
            ((out * 30000, -30000), (out * 400, steps))
        } else {
            ((-30000, out * 30000), (steps, out * 400))
        };
        self.mouse(Some(0), corner.0, corner.1, 0, 0);
        self.send(MOUSE, json!({"command": "delay", "duration": 90}));
        self.mouse(None, step.0, step.1, 0, 0);
    }

    pub fn release_keys(&self) {
        *self.keys.lock().unwrap() = Keys::default();
        self.send(
            KEYBOARD,
            json!({"command": "report", "report": [0, 0, 0, 0, 0, 0, 0, 0]}),
        );
        self.send(MEDIA, json!({"command": "report", "report": [0]}));
        self.send(
            MOUSE,
            json!({"command": "report", "report": hid::mouse_report(0, 0, 0, 0, 0)}),
        );
    }

    pub fn close(&self) {
        self.release_keys();
        self.stopping.store(true, Ordering::SeqCst);
        self.drop_control();
        self.close_clip();
        if let Some(mut s) = self.stream.lock().unwrap().take() {
            drop(s.stdin);
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(3) {
                if let Ok(Some(_)) = s.child.try_wait() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let _ = s.child.kill();
        }
        let (lock, cv) = &self.lost;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
}
