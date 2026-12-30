//! Verktøyene bak YouTube-klippene: yt-dlp, ffmpeg og Deno (som yt-dlp trenger for YouTube).
//! De hentes fra de offisielle utgivelsene på GitHub når brukeren ber om det, og yt-dlp
//! holdes fersk, siden YouTube stadig endrer seg.

use super::remote::Remote;
use super::zip;
use crate::http::{Fail, Http};
use crate::{log, sys, t};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Omtrent hvor mye som må hentes, til framdriften før vi vet det nøyaktig
const ROUGHLY: [u64; 3] = [68_000_000, 44_000_000, 24_000_000];

const FFMPEG: &[&str] = &[
    "https://github.com/yt-dlp/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
];
const DENO: &[&str] = &["https://github.com/denoland/deno/releases/latest/download/deno-x86_64-pc-windows-msvc.zip"];
/// «Nightly» er kanalen yt-dlp selv anbefaler til vanlig bruk.
const YTDLP: &[&str] = &["https://github.com/yt-dlp/yt-dlp-nightly-builds", "https://github.com/yt-dlp/yt-dlp"];

pub fn dir() -> PathBuf {
    sys::tools_dir()
}

pub fn ffmpeg() -> PathBuf {
    dir().join("ffmpeg.exe")
}

pub fn deno() -> PathBuf {
    dir().join("deno.exe")
}

fn stamp() -> PathBuf {
    dir().join("yt-dlp.txt")
}

pub fn ytdlp() -> Option<PathBuf> {
    let tag = std::fs::read_to_string(stamp()).ok()?;
    let p = dir().join(format!("yt-dlp-{}", tag.trim())).join("yt-dlp.exe");
    p.is_file().then_some(p)
}

pub fn ready() -> bool {
    ffmpeg().is_file() && deno().is_file() && ytdlp().is_some()
}

/// Bytter ut GitHub med en lokal tjener under testing.
fn mirror(url: &str) -> String {
    #[cfg(feature = "selftest")]
    if let Ok(m) = std::env::var("MOTIV_MIRROR") {
        return url.replace("https://github.com", &m);
    }
    url.to_string()
}

fn disk(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::StorageFull => t!("Disken er full.", "The disk is full.").into(),
        _ => t!("Kan ikke lagre filen ({e}).", "Can't save the file ({e}).",),
    }
}

pub struct Fetcher<'a> {
    pub http: &'a Arc<Http>,
    pub stop: &'a AtomicBool,
    /// Kalles med (hentet, i alt)
    pub told: &'a (dyn Fn(u64, u64) + Sync),
}

impl Fetcher<'_> {
    /// Henter det som mangler, alt samtidig.
    pub fn all(&self) -> Result<(), String> {
        std::fs::create_dir_all(dir()).map_err(disk)?;
        borrow_from_klipp();
        let missing = [!ffmpeg().is_file(), !deno().is_file(), ytdlp().is_none()];
        let total: u64 = missing.iter().zip(ROUGHLY).filter(|m| *m.0).map(|m| m.1).sum();
        let done = AtomicU64::new(0);
        let told = |n: u64| {
            let d = done.fetch_add(n, Relaxed) + n;
            (self.told)(d.min(total), total);
            !self.stop.load(Relaxed)
        };
        (self.told)(0, total);
        let problem = Mutex::new(None);
        std::thread::scope(|s| {
            for i in (0..3).filter(|i| missing[*i]) {
                let (problem, told) = (&problem, &told);
                s.spawn(move || {
                    let r = match i {
                        0 => self.one(FFMPEG, "ffmpeg.exe", told),
                        1 => self.one(DENO, "deno.exe", told),
                        _ => self.ytdlp(None, told).map(|_| ()),
                    };
                    if let Err(e) = r {
                        log!("verktøy: {e}");
                        problem.lock().unwrap().get_or_insert(e);
                    }
                });
            }
        });
        problem.into_inner().unwrap().map_or(Ok(()), Err)
    }

    /// Én fil ut av et arkiv. Bare den delen av arkivet hentes.
    fn one(&self, urls: &[&str], file: &str, told: &dyn Fn(u64) -> bool) -> Result<(), String> {
        let mut last = String::new();
        for u in urls {
            let remote = Remote::new(self.http, &mirror(u), &[]);
            let r = open(&remote).and_then(|list| {
                let e = list.iter().find(|e| e.name.rsplit('/').next() == Some(file)).ok_or(Fail::Other(6))?;
                let head = remote.read(e.at, 30, &|_| true)?;
                let from = e.at + zip::head(&head).ok_or(Fail::Other(7))?;
                Ok((e.clone(), remote.read(from, e.packed, told)?))
            });
            remote.close();
            match r {
                Ok((e, data)) => {
                    let data = zip::unpack(&e, &data).ok_or_else(|| Fail::Other(8).text())?;
                    return put(&dir().join(file), &data).map_err(disk);
                }
                Err(Fail::Canceled) => return Err(String::new()),
                Err(e) => last = e.text(),
            }
        }
        Err(last)
    }

    /// Nyeste yt-dlp, hvis den er nyere enn `have`. Gir true når en ny ble tatt i bruk.
    fn ytdlp(&self, have: Option<&str>, told: &dyn Fn(u64) -> bool) -> Result<bool, String> {
        let mut last = String::new();
        for repo in YTDLP {
            // Den faste adressen til nyeste utgave sender oss til en med navnet på utgaven i.
            let tag = match self.http.redirect(&mirror(&format!("{repo}/releases/latest/download/yt-dlp_win.zip"))) {
                Ok(to) => to.and_then(|u| Some(u.split_once("/releases/download/")?.1.split('/').next()?.to_string())).unwrap_or_default(),
                Err(e) => {
                    last = e.text();
                    continue;
                }
            };
            if tag.is_empty() || tag == "latest" || !tag.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)) {
                log!("uventet utgave av yt-dlp: {tag:?}");
                last = Fail::Other(9).text();
                continue;
            }
            if have == Some(tag.as_str()) {
                let _ = std::fs::write(stamp(), &tag);
                return Ok(false);
            }
            match self.unpack(&mirror(&format!("{repo}/releases/download/{tag}/yt-dlp_win.zip")), &tag, told) {
                Ok(()) => return Ok(true),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn unpack(&self, url: &str, tag: &str, told: &dyn Fn(u64) -> bool) -> Result<(), String> {
        let remote = Remote::new(self.http, url, &[]);
        let got = remote.size(0).and_then(|n| remote.read(0, n, told));
        remote.close();
        let data = got.map_err(|e| e.text())?;
        let bad = || Fail::Other(8).text();
        let (at, len) = zip::directory(&data).ok_or_else(bad)?;
        let list = data.get(at as usize..(at + len) as usize).and_then(zip::entries).ok_or_else(bad)?;
        let tmp = dir().join("yt-dlp.del");
        let _ = std::fs::remove_dir_all(&tmp);
        for e in &list {
            let Some(rel) = zip::inside(&e.name) else { continue };
            let from = e.at as usize + data.get(e.at as usize..).and_then(zip::head).ok_or_else(bad)? as usize;
            let file = data.get(from..from + e.packed as usize).and_then(|d| zip::unpack(e, d)).ok_or_else(bad)?;
            let to = tmp.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).and_then(|_| std::fs::write(&to, file)).map_err(disk)?;
        }
        if !tmp.join("yt-dlp.exe").is_file() {
            return Err(bad());
        }
        let home = dir().join(format!("yt-dlp-{tag}"));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::rename(&tmp, &home).and_then(|_| std::fs::write(stamp(), tag)).map_err(disk)?;
        log!("yt-dlp {tag} er klar");
        Ok(())
    }

    /// Ser etter ny yt-dlp. Gir true hvis en ny ble tatt i bruk.
    pub fn refresh(&self) -> bool {
        let have = std::fs::read_to_string(stamp()).unwrap_or_default();
        self.ytdlp(Some(have.trim()), &|_| !self.stop.load(Relaxed)).unwrap_or_else(|e| {
            log!("fant ikke ny yt-dlp: {e}");
            false
        })
    }

    /// En gang i døgnet: rydd bort gamle utgaver og se etter en ny.
    pub fn daily(&self) {
        let keep = ytdlp().and_then(|p| Some(p.parent()?.to_path_buf()));
        for e in std::fs::read_dir(dir()).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("yt-dlp-") && Some(e.path()) != keep {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let age = std::fs::metadata(stamp()).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok());
        if age.is_none_or(|a| a > Duration::from_secs(20 * 3600)) {
            self.refresh();
        }
    }
}

fn open(remote: &Arc<Remote>) -> Result<Vec<zip::Entry>, Fail> {
    let size = remote.size(0)?;
    let n = size.min(66_000);
    let tail = remote.read(size - n, n, &|_| true)?;
    let (at, len) = zip::directory(&tail).ok_or(Fail::Other(10))?;
    if at + len > size {
        return Err(Fail::Other(10));
    }
    zip::entries(&remote.read(at, len, &|_| true)?).ok_or(Fail::Other(10))
}

fn put(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("del");
    std::fs::write(&part, data)?;
    std::fs::rename(&part, path)
}

/// Har brukeren allerede klippeprogrammet «Klipp», ligger de store filene der fra før.
fn borrow_from_klipp() {
    let Some(theirs) = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Klipp").join("bin")) else { return };
    for name in ["ffmpeg.exe", "deno.exe"] {
        let (from, to, part) = (theirs.join(name), dir().join(name), dir().join(format!("{name}.del")));
        if !to.exists() && from.is_file() && std::fs::copy(&from, &part).and_then(|_| std::fs::rename(&part, &to)).is_ok() {
            log!("lånte {name} fra Klipp");
        }
    }
}
