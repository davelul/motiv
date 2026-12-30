//! Motiv het Nordlys til og med 0.4. Første gang tar vi over innstillinger, nøkkel og nedlastinger derfra.

use crate::config::{Config, Language};
use crate::log;
use crate::sys;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};

const OLD: &str = "Nordlys";

fn folder(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(|p| PathBuf::from(p).join(OLD))
}

/// Ber en Nordlys som kjører om å avslutte. Låsen dens beholdes, så de to aldri tegner samtidig.
pub fn take_over() {
    unsafe {
        let running = |keep: &mut Option<HANDLE>| {
            let h = CreateMutexW(None, true, w!(r"Local\Nordlys"));
            let taken = GetLastError() == ERROR_ALREADY_EXISTS;
            match h {
                Ok(h) if taken => {
                    let _ = CloseHandle(h);
                }
                Ok(h) => *keep = Some(h),
                Err(_) => {}
            }
            taken
        };
        let mut keep = None;
        if running(&mut keep) {
            if let Ok(h) = FindWindowW(w!("NordlysHoved"), PCWSTR::null()) {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(50));
                if !running(&mut keep) {
                    break;
                }
            }
        }
    }
}

/// Bytter ut starten på en filsti, uansett store og små bokstaver.
fn moved(path: &str, from: &Path, to: &Path) -> Option<String> {
    let from = from.display().to_string();
    let head = path.get(..from.len())?;
    (head.to_lowercase() == from.to_lowercase() && path[from.len()..].starts_with(['\\', '/'])).then(|| format!("{}{}", to.display(), &path[from.len()..]))
}

/// Flytter mappene og returnerer innstillingene derfra. None når det ikke er noe å ta over.
pub fn settings() -> Option<Config> {
    let old = folder("APPDATA")?;
    let text = std::fs::read(old.join("nordlys.ini")).ok()?;
    let mut c = Config::from_text(&String::from_utf8_lossy(&text));
    log!("tar over fra Nordlys: {} bakgrunner", c.library.len());

    if let Some(local) = folder("LOCALAPPDATA") {
        let new = sys::library_dir();
        let (from, base) = (local.join("bibliotek"), new.parent().unwrap().to_path_buf());
        let _ = std::fs::create_dir_all(&base);
        match std::fs::rename(&from, &new) {
            Ok(()) => {
                let fix = |p: &mut String| {
                    if let Some(n) = moved(p, &from, &new) {
                        *p = n;
                    }
                };
                fix(&mut c.shared);
                c.monitors.iter_mut().for_each(|m| fix(&mut m.1));
                c.library.iter_mut().for_each(|i| fix(&mut i.path));
            }
            // Da blir filene liggende der de er, og virker fortsatt.
            Err(e) if from.exists() => log!("nedlastingene ble liggende i den gamle mappen: {e}"),
            Err(_) => {}
        }
        let _ = std::fs::rename(local.join("hurtiglager"), sys::cache_dir());
        let _ = std::fs::remove_dir(&local);
    }

    let _ = std::fs::rename(old.join("pixabay.nokkel"), sys::data_dir().join("pixabay.nokkel"));
    if sys::autostart_of(OLD) {
        sys::remove_autostart(OLD);
        sys::set_autostart(true);
    }
    // Nordlys var bare på norsk.
    c.language = Language::Norwegian;
    Some(c)
}

/// Rydder bort de gamle filene når innstillingene er trygt lagret under det nye navnet.
pub fn tidy() {
    let Some(old) = folder("APPDATA") else { return };
    for f in ["nordlys.ini", "nordlys.log", "nordlys.forrige.log", "shader.cache", "flow.cache", "between.cache"] {
        let _ = std::fs::remove_file(old.join(f));
    }
    // Bare hvis den er tom; andres filer får ligge.
    let _ = std::fs::remove_dir(&old);
}
