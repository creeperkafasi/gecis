//! The shared clipboard, laptop side, through wl-clipboard: `wl-paste --watch` says when the laptop's clipboard changes
//! and what's on it goes to the phone; the phone's comes back ([crate::phone::Event::Clip], [crate::phone::Event::Files])
//! and goes in with `wl-copy`.
//!
//! - text as text;
//! - an image (a screenshot, "copy image") as the image;
//! - files (copied in a file manager: `text/uri-list`) as files. To the phone, they're written into the Gecis app
//!   (ClipFiles.kt), whose URIs go on its clipboard; from it, they're saved under ~/.cache/gecis/clip and offered as a
//!   `text/uri-list`, which file managers paste. A single image from the phone goes in as the image.
//!
//! Both sides remember the last clip they saw, so a clip from the other side isn't sent back.

use std::collections::hash_map::DefaultHasher;
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::phone::Phone;

const AUTHORITY: &str = "dev.denizt.gecis.clip";
/// Copies bigger than this (all files together) stay on their side.
const MAX_BYTES: u64 = 512 << 20;

static LAST: Mutex<Option<String>> = Mutex::new(None);

/// Whether the clip `key` stands for is one we haven't seen last (and remembers it).
fn fresh(key: String) -> bool {
    let mut last = LAST.lock().unwrap();
    if last.as_deref() == Some(key.as_str()) {
        return false;
    }
    *last = Some(key);
    true
}

fn image_key(data: &[u8]) -> String {
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    format!("image:{:x}", h.finish())
}

pub fn watch(phone: Arc<Phone>) {
    thread::spawn(move || {
        let mut cmd = Command::new("wl-paste");
        cmd.args(["--watch", "echo"]) // a line on each change, and one for what's there now
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // it would outlive us otherwise; this thread lives as long as we do
        unsafe {
            cmd.pre_exec(|| {
                (libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == 0)
                    .then_some(())
                    .ok_or_else(std::io::Error::last_os_error)
            })
        };
        let Ok(mut child) = cmd.spawn() else {
            println!("no wl-paste: install wl-clipboard to share the clipboard with the phone");
            return;
        };
        for _ in BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
        {
            changed(&phone);
        }
    });
}

/// What's on the laptop's clipboard, as `wl-paste --type <mime>` gives it.
fn paste(mime: &str) -> Option<Vec<u8>> {
    let out = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

/// The laptop's clipboard changed: what's on it, to the phone.
fn changed(phone: &Phone) {
    let types = Command::new("wl-paste")
        .arg("--list-types")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let types: Vec<&str> = types.lines().collect();

    if types.contains(&"text/uri-list")
        && let Some(list) = paste("text/uri-list")
    {
        let list = String::from_utf8_lossy(&list).into_owned();
        let files = local_files(&list);
        if !files.is_empty() {
            if fresh(format!("files:{list}")) {
                to_phone_files(phone, &files);
            }
            return;
        }
    }

    let image = types
        .iter()
        .find(|t| **t == "image/png")
        .or(types.iter().find(|t| t.starts_with("image/")));
    if let Some(mime) = image
        && let Some(data) = paste(mime)
    {
        if fresh(image_key(&data)) {
            let ext = mime
                .strip_prefix("image/")
                .unwrap_or("png")
                .split('+')
                .next()
                .unwrap_or("png");
            to_phone(
                phone,
                &[(format!("image.{ext}"), mime.to_string(), Source::Bytes(&data))],
            );
        }
        return;
    }

    // empty, or not text
    if let Some(text) = paste("text")
        && let Ok(text) = String::from_utf8(text)
        && fresh(format!("text:{text}"))
    {
        phone.clip(&text);
    }
}

/// The files a `text/uri-list` names (folders and other URIs left out).
fn local_files(list: &str) -> Vec<PathBuf> {
    list.lines()
        .filter_map(|l| l.trim().strip_prefix("file://"))
        .filter_map(|l| l.find('/').map(|i| decode(&l[i..]))) // past any host
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect()
}

enum Source<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

fn to_phone_files(phone: &Phone, files: &[PathBuf]) {
    let total: u64 = files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
    if total > MAX_BYTES {
        println!(
            "copied {} MB of files: too much to send the phone (up to {} MB)",
            total >> 20,
            MAX_BYTES >> 20
        );
        return;
    }
    let items: Vec<_> = files
        .iter()
        .map(|f| {
            let name = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
            (name, mime_of(f), Source::Path(f))
        })
        .collect();
    to_phone(phone, &items);
}

/// Writes these (name, MIME type, contents) into the Gecis app and puts them on the phone's clipboard.
fn to_phone(phone: &Phone, items: &[(String, String, Source)]) {
    if !phone.is_up() {
        return;
    }
    let id = format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let mut put = Vec::new();
    for (name, mime, src) in items {
        let uri = format!("content://{AUTHORITY}/{id}/{}", encode(name));
        let ok = match src {
            Source::Path(p) => File::open(p).is_ok_and(|mut f| phone.put(&uri, &mut f)),
            Source::Bytes(b) => phone.put(&uri, &mut &b[..]),
        };
        if !ok {
            println!("couldn't send {name} to the phone's clipboard (is the Gecis app up to date?)");
            return;
        }
        put.push((uri, mime.clone()));
    }
    phone.clip_files(&put);
}

fn mime_of(path: &Path) -> String {
    Command::new("file")
        .args(["--brief", "--mime-type"])
        .arg(path)
        .stderr(Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|m| m.trim().to_string())
        .filter(|m| m.contains('/'))
        .unwrap_or_else(|| "application/octet-stream".into())
}

/// The phone's clipboard changed: puts its text in the laptop's.
pub fn copy(text: String) {
    if !fresh(format!("text:{text}")) {
        return;
    }
    thread::spawn(move || wl_copy(None, text.as_bytes()));
}

/// The phone's clipboard changed to files or images (URI, MIME type): fetches them into the laptop's.
pub fn files(phone: Arc<Phone>, items: Vec<(String, String)>) {
    thread::spawn(move || {
        if let [(uri, mime)] = &items[..]
            && mime.starts_with("image/")
        {
            if let Some(data) = phone.fetch(uri, Stdio::piped())
                && !data.is_empty()
                && fresh(image_key(&data))
            {
                wl_copy(Some(mime), &data);
            }
            return;
        }
        let Some(dir) = clip_dir() else { return };
        let Some(paths) = fetch_into(&phone, &items, &dir) else {
            return;
        };
        let list: String = paths
            .iter()
            .map(|p| format!("file://{}\r\n", encode(&p.to_string_lossy())))
            .collect();
        if fresh(format!("files:{list}")) {
            wl_copy(Some("text/uri-list"), list.as_bytes());
        }
    });
}

/// Fetches the phone's files (URI, MIME type) into `dir`, under the names the phone gives them (made unique there).
fn fetch_into(phone: &Phone, items: &[(String, String)], dir: &Path) -> Option<Vec<PathBuf>> {
    let mut paths = vec![];
    for (i, (uri, _)) in items.iter().enumerate() {
        let name = phone
            .name(uri)
            .map(|n| n.replace('/', "_"))
            .filter(|n| n != "." && n != "..")
            .unwrap_or_else(|| format!("file{}", i + 1));
        let name = unique(&name, |n| dir.join(n).exists());
        let path = dir.join(&name);
        let f = File::create(&path).ok()?;
        if phone.fetch(uri, Stdio::from(f)).is_none() {
            println!("couldn't read {name} from the phone");
            let _ = std::fs::remove_file(&path);
            return None;
        }
        paths.push(path);
    }
    Some(paths)
}

/// `name`, or `name (2)`, `name (3)`… before its extension, whichever isn't `taken`.
fn unique(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    std::iter::once(name.to_string())
        .chain((2..).map(|k| format!("{stem} ({k}){ext}")))
        .find(|n| !taken(n))
        .unwrap()
}

/// A fresh folder for files from the phone, under ~/.cache/gecis/clip; older ones go (the last two kept, in case one
/// is being pasted).
fn clip_dir() -> Option<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    let root = cache.join("gecis/clip");
    if let Ok(entries) = std::fs::read_dir(&root) {
        let mut old: Vec<_> = entries.flatten().collect();
        old.sort_by_key(|e| std::cmp::Reverse(e.metadata().and_then(|m| m.modified()).ok()));
        for e in old.iter().skip(1) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let id = format!(
        "{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    );
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

fn wl_copy(mime: Option<&str>, data: &[u8]) {
    let mut cmd = Command::new("wl-copy");
    if let Some(m) = mime {
        cmd.args(["--type", m]);
    }
    let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    let _ = child.stdin.take().unwrap().write_all(data);
    let _ = child.wait(); // it forks off to serve the clipboard
}

/// Percent-encodes all but unreserved characters and `/`.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
