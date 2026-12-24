//! `gecis --install-apk`: the Gecis app onto the phone. The APK isn't in this binary: the one released with this
//! version is downloaded the first time and kept in the cache.

use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

const URL: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/download/v",
    env!("CARGO_PKG_VERSION"),
    "/gecis.apk"
);

pub fn install(serial: Option<&str>) -> Result<()> {
    let apk = fetch()?;
    let adb = |args: &[&str]| {
        let mut cmd = Command::new("adb");
        if let Some(s) = serial {
            cmd.args(["-s", s]);
        }
        cmd.args(args).status().context("couldn't run adb: is it installed?")
    };
    println!("installing on the phone (it may ask you to allow it)");
    if !adb(&["install", "-r", &apk.to_string_lossy()])?.success() {
        bail!(
            "adb couldn't install the app. With several devices, name one: gecis --install-apk <adb serial>. If the \
             signatures don't match, uninstall the Gecis app from the phone first"
        );
    }
    adb(&["shell", "am", "start", "-a", "android.settings.ACCESSIBILITY_SETTINGS"])?;
    println!("installed. On the phone, turn on \"Gecis edge\" under Accessibility, then run gecis");
    Ok(())
}

/// The cached APK, downloaded if it isn't there yet.
fn fetch() -> Result<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".cache")))
        .context("HOME not set")?
        .join("gecis");
    let apk = cache.join(concat!("gecis-", env!("CARGO_PKG_VERSION"), ".apk"));
    if apk.exists() {
        return Ok(apk);
    }
    std::fs::create_dir_all(&cache)?;
    println!("downloading {URL}");
    let part = apk.with_extension("part"); // renamed once whole, so a broken download is never installed
    let ok = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--progress-bar",
            "--output",
        ])
        .arg(&part)
        .arg(URL)
        .status()
        .context("couldn't run curl: is it installed?")?
        .success();
    if !ok {
        let _ = std::fs::remove_file(&part);
        bail!("couldn't download the app");
    }
    std::fs::rename(&part, &apk)?;
    Ok(apk)
}
