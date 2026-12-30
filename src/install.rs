//! Et fast sted for Motiv: en kopi av programmet i brukerens egen programmappe, og en snarvei i
//! Start-menyen. Uten det slutter «Start med Windows» å virke når nedlastingen ryddes bort.

use crate::log;
use crate::sys::{self, wide};
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// 0.7.3 blir ett tall som kan sammenlignes.
pub fn number(v: &str) -> u32 {
    let mut p = v.trim().split('.').map(|x| x.parse::<u32>().unwrap_or(0).min(255));
    let mut next = || p.next().unwrap_or(0);
    next() << 16 | next() << 8 | next()
}

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

fn dir() -> Option<PathBuf> {
    Some(known(&FOLDERID_LocalAppData)?.join("Programs").join("Motiv"))
}

fn copy() -> Option<PathBuf> {
    Some(dir()?.join("Motiv.exe"))
}

fn shortcut() -> Option<PathBuf> {
    Some(known(&FOLDERID_Programs)?.join("Motiv.lnk"))
}

fn same(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn here() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

pub fn installed() -> bool {
    copy().is_some_and(|c| c.exists()) && shortcut().is_some_and(|s| s.exists())
}

/// Der Motiv bør startes fra: den faste kopien når den finnes, ellers filen som kjører.
pub fn home() -> PathBuf {
    copy().filter(|_| installed()).unwrap_or_else(here)
}

/// Kjører vi fra et annet sted enn vi hører hjemme?
pub fn away() -> bool {
    !same(&home(), &here())
}

/// Kjører vi rett fra en zip-fil? Windows pakker den da ut i en mappe som snart forsvinner.
pub fn fleeting() -> bool {
    here().to_string_lossy().to_lowercase().starts_with(&std::env::temp_dir().to_string_lossy().to_lowercase())
}

fn put() -> Result<PathBuf> {
    let none = || Error::from(ErrorKind::NotFound);
    let (d, to) = (dir().ok_or_else(none)?, copy().ok_or_else(none)?);
    if !same(&to, &here()) {
        std::fs::create_dir_all(&d)?;
        let new = d.join("Motiv.ny");
        std::fs::write(&new, std::fs::read(here())?)?;
        std::fs::rename(&new, &to)?;
    }
    std::fs::write(d.join("versjon.txt"), VERSION)?;
    Ok(to)
}

pub fn install() -> Result<()> {
    let auto = sys::autostart_of("Motiv");
    let to = put()?;
    let link = shortcut().ok_or(ErrorKind::NotFound)?;
    let make = || -> windows::core::Result<()> {
        unsafe {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let (exe, folder, file) = (wide(&to.display().to_string()), wide(&to.parent().unwrap().display().to_string()), wide(&link.display().to_string()));
            l.SetPath(PCWSTR(exe.as_ptr()))?;
            l.SetWorkingDirectory(PCWSTR(folder.as_ptr()))?;
            l.cast::<IPersistFile>()?.Save(PCWSTR(file.as_ptr()), true)
        }
    };
    make().map_err(|e| Error::other(e.to_string()))?;
    if auto {
        sys::set_autostart(true);
    }
    log!("installert i {}", to.display());
    Ok(())
}

/// Tar bort snarveien og kopien. Kjører vi fra kopien, blir selve filen liggende.
pub fn uninstall() {
    let auto = sys::autostart();
    if let Some(s) = shortcut() {
        let _ = std::fs::remove_file(s);
    }
    if let (Some(d), Some(c)) = (dir(), copy()) {
        if !same(&c, &here()) {
            let _ = std::fs::remove_file(c);
            let _ = std::fs::remove_file(d.join("versjon.txt"));
            let _ = std::fs::remove_dir(d);
        }
    }
    if auto {
        sys::set_autostart(true);
    }
    log!("tatt ut av Start-menyen");
}

/// En nyere Motiv startet et annet sted fra oppdaterer den faste kopien.
pub fn refresh() {
    if !installed() || !away() {
        return;
    }
    let old = dir().and_then(|d| std::fs::read_to_string(d.join("versjon.txt")).ok()).unwrap_or_default();
    if number(VERSION) > number(&old) {
        match put() {
            Ok(_) => log!("oppdaterte den faste kopien fra {} til {VERSION}", old.trim()),
            Err(e) => log!("kunne ikke oppdatere den faste kopien: {e}"),
        }
    }
}
