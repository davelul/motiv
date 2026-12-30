//! Småting mot Windows: strenger, sen lasting av DLL-er, logg, mapper og oppstart.

use std::ffi::c_void;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::Mutex;
use windows::core::{Interface, Result, GUID, HRESULT, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|&c| c == 0).unwrap_or(w.len())])
}

/// Henter en funksjon fra en system-DLL først når den trengs. Slik lastes
/// verken Media Foundation, Direct2D eller shaderkompilatoren uten grunn.
pub unsafe fn proc<T: Copy>(dll: &str, name: &'static [u8]) -> Result<T> {
    assert!(std::mem::size_of::<T>() == std::mem::size_of::<usize>() && name.ends_with(b"\0"));
    let w = wide(dll);
    let module = LoadLibraryExW(PCWSTR(w.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
    match GetProcAddress(module, PCSTR(name.as_ptr())) {
        Some(f) => Ok(std::mem::transmute_copy(&f)),
        None => Err(windows::core::Error::from_thread()),
    }
}

/// Kaller en COM-fabrikk på formen `f(iid, ut)`.
pub unsafe fn out<T: Interface>(f: impl FnOnce(*const GUID, *mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut p = std::ptr::null_mut();
    f(&T::IID, &mut p).ok()?;
    Ok(T::from_raw(p))
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("Motiv")
}

fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(data_dir).join("Motiv")
}

/// Søkesvar og miniatyrer. Kan slettes når som helst.
pub fn cache_dir() -> PathBuf {
    local().join("hurtiglager")
}

/// Det som er lastet ned fra Utforsk.
pub fn library_dir() -> PathBuf {
    local().join("bibliotek")
}

/// yt-dlp, ffmpeg og Deno, når brukeren har hentet dem.
pub fn tools_dir() -> PathBuf {
    local().join("verktoy")
}

/// Ligger filen i mappen vi selv laster ned til?
pub fn is_ours(path: &str) -> bool {
    lies_in(path, &library_dir())
}

/// Ligger filen i hurtiglageret, så den kan hentes på nytt når som helst?
pub fn is_cached(path: &str) -> bool {
    lies_in(path, &cache_dir())
}

fn lies_in(path: &str, dir: &std::path::Path) -> bool {
    std::path::Path::new(path).parent().is_some_and(|p| p.to_string_lossy().to_lowercase() == dir.to_string_lossy().to_lowercase())
}

#[repr(C)]
struct Blob {
    len: u32,
    data: *mut u8,
}

/// Låser (eller åpner) data til denne Windows-brukeren, så nøkkelen ikke ligger i klartekst.
fn seal(data: &[u8], lock: bool) -> Option<Vec<u8>> {
    type F = unsafe extern "system" fn(*const Blob, *const c_void, *const c_void, *const c_void, *const c_void, u32, *mut Blob) -> i32;
    unsafe {
        let f: F = proc("crypt32.dll", if lock { b"CryptProtectData\0" } else { b"CryptUnprotectData\0" }).ok()?;
        let src = Blob { len: data.len() as u32, data: data.as_ptr() as _ };
        let mut out = Blob { len: 0, data: std::ptr::null_mut() };
        const NO_UI: u32 = 1;
        let none = std::ptr::null();
        if f(&src, none, none, none, none, NO_UI, &mut out) == 0 || out.data.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
        LocalFree(Some(HLOCAL(out.data as _)));
        Some(v)
    }
}

fn key_path() -> PathBuf {
    data_dir().join("pixabay.nokkel")
}

pub fn pixabay_key() -> Option<String> {
    String::from_utf8(seal(&std::fs::read(key_path()).ok()?, false)?).ok()
}

pub fn set_pixabay_key(key: Option<&str>) {
    let r = match key {
        Some(k) => seal(k.as_bytes(), true).map(|d| std::fs::write(key_path(), d)).unwrap_or(Err(std::io::ErrorKind::Other.into())),
        None => std::fs::remove_file(key_path()),
    };
    if let Err(e) = r {
        log(&format!("nøkkelen kunne ikke lagres: {e}"));
    }
}

static LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

pub fn log_open() {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("motiv.log");
    let _ = std::fs::rename(&path, dir.join("motiv.forrige.log"));
    *LOG.lock().unwrap() = std::fs::File::create(path).ok();
}

pub fn log(msg: &str) {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed();
    if let Some(f) = LOG.lock().unwrap().as_mut() {
        let _ = writeln!(f, "{:>9.3}s  {msg}", t.as_secs_f64());
    }
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::sys::log(&format!($($a)*)) };
}

const RUN: PCWSTR = windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = windows::core::w!("Motiv");

fn run_command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default();
    format!("\"{exe}\" --tray")
}

/// Starter et program med dette navnet med Windows?
pub fn autostart_of(name: &str) -> bool {
    let n = wide(name);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN, PCWSTR(n.as_ptr()), RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

pub fn remove_autostart(name: &str) {
    let n = wide(name);
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, PCWSTR(n.as_ptr()));
    }
}

pub fn autostart() -> bool {
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, RUN, NAME, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut len))
    };
    ok == ERROR_SUCCESS && from_wide(&buf) == run_command()
}

pub fn set_autostart(on: bool) {
    unsafe {
        let r = if on {
            let v = wide(&run_command());
            RegSetKeyValueW(HKEY_CURRENT_USER, RUN, NAME, REG_SZ.0, Some(v.as_ptr() as _), (v.len() * 2) as u32)
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, NAME)
        };
        if r != ERROR_SUCCESS {
            log!("oppstart med Windows: feil {}", r.0);
        }
    }
}

static ECO: AtomicBool = AtomicBool::new(false);
static HURRY: AtomicU32 = AtomicU32::new(0);

/// EcoQoS: Windows kjører oss på sparekjerner og lav klokkefrekvens.
pub fn set_eco(on: bool) {
    ECO.store(on, SeqCst);
    unsafe { throttle(GetCurrentProcess(), on && HURRY.load(SeqCst) == 0) };
}

/// Sparemodusen hviler så lenge noen har en slik, for da venter brukeren på noe.
pub struct Hurry(());

pub fn hurry() -> Hurry {
    if HURRY.fetch_add(1, SeqCst) == 0 {
        unsafe { throttle(GetCurrentProcess(), false) };
    }
    Hurry(())
}

impl Drop for Hurry {
    fn drop(&mut self) {
        if HURRY.fetch_sub(1, SeqCst) == 1 {
            unsafe { throttle(GetCurrentProcess(), ECO.load(SeqCst)) };
        }
    }
}

pub unsafe fn throttle(process: HANDLE, on: bool) {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        // Den andre biten står på uten verdi: be aldri Windows om grovere timere.
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: if on { PROCESS_POWER_THROTTLING_EXECUTION_SPEED } else { 0 },
    };
    unsafe {
        let _ = SetProcessInformation(
            process,
            ProcessPowerThrottling,
            &state as *const _ as _,
            std::mem::size_of_val(&state) as u32,
        );
    }
}
