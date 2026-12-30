//! Holder G-Sync unna bakgrunnen.
//!
//! Med G-Sync for vinduer kan skjermen følge bakgrunnens 24–30 bilder i sekundet,
//! og da blir hele skrivebordet tregt. Skjermdriveren har én innstilling per program
//! for dette, og her settes den for Motiv.exe og ingen andre. Å lagre den krever
//! administrator, så det gjøres av en egen, kort kjøring som Windows spør om lov til.

use crate::log;
use crate::sys::{from_wide, wide};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, Ordering::SeqCst};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_HIDE};

const PROFILE: &str = "Motiv live wallpaper";
/// «G-SYNC» for ett program: VRR_APP_OVERRIDE_ID i NvApiDriverSettings.h
const SETTING: u32 = 0x10A8_79CF;
const ALLOW: u32 = 0;
const FORCE_OFF: u32 = 1;

type Text = [u16; 2048];
type Handle = *mut c_void;

fn text(s: &str) -> Text {
    let mut t = [0; 2048];
    for (to, c) in t.iter_mut().take(2047).zip(s.encode_utf16()) {
        *to = c;
    }
    t
}

const fn version<T>(n: u32) -> u32 {
    std::mem::size_of::<T>() as u32 | n << 16
}

#[repr(C)]
struct Profile {
    version: u32,
    name: Text,
    gpus: u32,
    predefined: u32,
    apps: u32,
    settings: u32,
}

#[repr(C)]
struct Application {
    version: u32,
    predefined: u32,
    name: Text,
    friendly: Text,
    launcher: Text,
    file_in_folder: Text,
    flags: u32,
    command: Text,
}

#[repr(C)]
struct Setting {
    version: u32,
    name: Text,
    id: u32,
    kind: u32,
    location: u32,
    is_predefined: u32,
    has_predefined: u32,
    predefined: [u32; 1025],
    current: [u32; 1025],
}

// Størrelsene er en del av avtalen med driveren.
const _: () = assert!(version::<Profile>(1) == 0x11014 && version::<Application>(4) == 0x4500C && version::<Setting>(1) == 0x13020);

fn boxed<T>(version: u32) -> Box<T> {
    // Alle tre er rene tall, begynner med versjonen, og er for store for stabelen.
    unsafe {
        let mut b = Box::<T>::new_zeroed();
        *(b.as_mut_ptr() as *mut u32) = version;
        b.assume_init()
    }
}

/// En åpen samtale med skjermdriveren
struct Driver {
    dll: HMODULE,
    find: unsafe extern "C" fn(u32) -> *const c_void,
    session: Handle,
}

type Outcome<T> = Result<T, i32>;
const NO_DRIVER: i32 = -3;
const DECLINED: i32 = 1;

macro_rules! call {
    ($d:expr, $id:literal, $($t:ty = $v:expr),*) => {{
        let p = ($d.find)($id);
        if p.is_null() {
            Err(NO_DRIVER)
        } else {
            let f: unsafe extern "C" fn($($t),*) -> i32 = std::mem::transmute(p);
            match f($($v),*) {
                0 => Ok(()),
                e => Err(e),
            }
        }
    }};
}

impl Driver {
    unsafe fn open() -> Outcome<Driver> {
        let dll = LoadLibraryExW(w!("nvapi64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|_| NO_DRIVER)?;
        let Some(f) = GetProcAddress(dll, windows::core::s!("nvapi_QueryInterface")) else {
            let _ = FreeLibrary(dll);
            return Err(NO_DRIVER);
        };
        let mut d = Driver { dll, find: std::mem::transmute(f), session: std::ptr::null_mut() };
        call!(d, 0x0150e828,)?; // Initialize
        call!(d, 0x0694d52e, *mut Handle = &mut d.session)?; // CreateSession
        call!(d, 0x375dbd6b, Handle = d.session)?; // LoadSettings
        Ok(d)
    }

    unsafe fn by_app(&self, exe: &Text) -> Option<Handle> {
        let (mut app, mut p) = (boxed::<Application>(version::<Application>(4)), std::ptr::null_mut());
        call!(self, 0xeee566b2, Handle = self.session, *const Text = exe, *mut Handle = &mut p, *mut Application = &mut *app).ok()?;
        Some(p)
    }

    unsafe fn by_name(&self) -> Option<Handle> {
        let mut p = std::ptr::null_mut();
        call!(self, 0x7e4a9a0b, Handle = self.session, *const Text = &text(PROFILE), *mut Handle = &mut p).ok()?;
        Some(p)
    }

    unsafe fn name_of(&self, p: Handle) -> Option<String> {
        let mut i = boxed::<Profile>(version::<Profile>(1));
        call!(self, 0x61cd6fd6, Handle = self.session, Handle = p, *mut Profile = &mut *i).ok()?;
        Some(from_wide(&i.name))
    }

    /// Holdes G-Sync unna dette programmet nå?
    unsafe fn is_off(&self, exe: &Text) -> bool {
        let Some(p) = self.by_app(exe) else { return false };
        let mut s = boxed::<Setting>(version::<Setting>(1));
        call!(self, 0x73bf8338, Handle = self.session, Handle = p, u32 = SETTING, *mut Setting = &mut *s).is_ok() && s.current[0] != ALLOW
    }

    unsafe fn change(&self, exe: &Text, off: bool) -> Outcome<()> {
        if off {
            let p = match self.by_app(exe) {
                Some(p) => p,
                None => {
                    let p = match self.by_name() {
                        Some(p) => p,
                        None => {
                            let (mut i, mut p) = (boxed::<Profile>(version::<Profile>(1)), std::ptr::null_mut());
                            i.name = text(PROFILE);
                            call!(self, 0xcc176068, Handle = self.session, *mut Profile = &mut *i, *mut Handle = &mut p)?;
                            p
                        }
                    };
                    let mut a = boxed::<Application>(version::<Application>(4));
                    (a.name, a.friendly) = (*exe, text("Motiv"));
                    call!(self, 0x4347a9de, Handle = self.session, Handle = p, *mut Application = &mut *a)?;
                    p
                }
            };
            let mut s = boxed::<Setting>(version::<Setting>(1));
            (s.id, s.current[0]) = (SETTING, FORCE_OFF);
            call!(self, 0x577dd202, Handle = self.session, Handle = p, *mut Setting = &mut *s)?;
        } else {
            let Some(p) = self.by_app(exe) else { return Ok(()) };
            // Har brukeren laget profilen selv, kan den holde på mer. Da tas bare dette bort.
            if self.name_of(p).as_deref() == Some(PROFILE) {
                call!(self, 0x17093206, Handle = self.session, Handle = p)?;
            } else {
                call!(self, 0xe4a26362, Handle = self.session, Handle = p, u32 = SETTING)?;
            }
        }
        call!(self, 0xfcbc7e14, Handle = self.session) // SaveSettings
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                let _ = call!(self, 0xdad9cff8, Handle = self.session);
            }
            let _ = call!(self, 0xd22bdd7e,);
            let _ = FreeLibrary(self.dll);
        }
    }
}

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

/// Driveren vil ha stien slik: c:/mappe/motiv.exe
fn driver_path() -> Text {
    text(&exe().replace('\\', "/").to_lowercase())
}

fn read() -> Outcome<bool> {
    unsafe { Ok(Driver::open()?.is_off(&driver_path())) }
}

fn write(off: bool) -> Outcome<()> {
    unsafe { Driver::open()?.change(&driver_path(), off)? };
    // Sjekker i en ny samtale at det virkelig ble lagret.
    if read()? == off { Ok(()) } else { Err(-1) }
}

/// Den korte kjøringen med administrator: `Motiv.exe --gsync=av` eller `--gsync=paa`.
pub fn errand() -> Option<i32> {
    let a = std::env::args().nth(1)?;
    Some(match a.strip_prefix("--gsync=")? {
        "av" => write(true),
        "paa" => write(false),
        _ => Err(-5),
    }
    .err()
    .unwrap_or(0))
}

fn ask_windows(off: bool) -> Outcome<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let (file, args) = (wide(&exe()), if off { w!("--gsync=av") } else { w!("--gsync=paa") });
        let mut i = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: args,
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        let mut code = -1i32 as u32;
        let r = ShellExecuteExW(&mut i);
        if r.is_ok() && !i.hProcess.is_invalid() {
            if WaitForSingleObject(i.hProcess, 30_000) == WAIT_OBJECT_0 {
                let _ = GetExitCodeProcess(i.hProcess, &mut code);
            }
            let _ = CloseHandle(i.hProcess);
        }
        CoUninitialize();
        match r {
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Err(DECLINED),
            Err(e) => Err(e.code().0),
            Ok(()) if code == 0 => Ok(()),
            Ok(()) => Err(code as i32),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    /// Ikke NVIDIA, eller vi vet det ikke ennå
    Unknown,
    /// Holdes G-Sync unna?
    Known(bool),
    /// Windows spør brukeren
    Asking(bool),
}

/// 0 ukjent, 1 leser, 2 nei, 3 ja, 4 spør om nei, 5 spør om ja
static STATE: AtomicU8 = AtomicU8::new(0);
static TROUBLE: AtomicI32 = AtomicI32::new(0);
static RESTART: AtomicBool = AtomicBool::new(false);

fn settle(main: isize, msg: u32, r: Outcome<bool>) {
    STATE.store(r.map_or(1, |off| 2 + off as u8), SeqCst);
    unsafe {
        let _ = PostMessageW(Some(HWND(main as _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// Leser innstillingen i bakgrunnen første gang noen spør. `msg` sendes når svaret er klart.
pub fn state(main: HWND, msg: u32) -> State {
    match STATE.load(SeqCst) {
        0 => {
            STATE.store(1, SeqCst);
            let main = main.0 as isize;
            if crate::gpu::NAME.lock().unwrap().to_uppercase().contains("NVIDIA") {
                std::thread::spawn(move || {
                    let r = read();
                    match r {
                        Ok(off) => log!("G-Sync for Motiv: {}", if off { "holdes unna" } else { "som driveren vil" }),
                        Err(e) => log!("G-Sync for Motiv: driveren svarte {e}"),
                    }
                    settle(main, msg, r);
                });
            }
            State::Unknown
        }
        1 => State::Unknown,
        n @ (2 | 3) => State::Known(n == 3),
        n => State::Asking(n == 5),
    }
}

pub fn set(main: HWND, msg: u32, off: bool) {
    if !matches!(STATE.load(SeqCst), 2 | 3) {
        return;
    }
    STATE.store(4 + off as u8, SeqCst);
    TROUBLE.store(0, SeqCst);
    let main = main.0 as isize;
    std::thread::spawn(move || {
        // Kjører Motiv allerede som administrator, trengs ikke spørsmålet.
        let r = write(off).or_else(|_| ask_windows(off));
        let now = read();
        log!("G-Sync for Motiv {}: {r:?}, nå {now:?}", if off { "holdes unna" } else { "slippes til" });
        match r {
            Ok(()) => RESTART.store(!RESTART.load(SeqCst), SeqCst),
            Err(e) => TROUBLE.store(e, SeqCst),
        }
        settle(main, msg, now);
    });
}

/// Driveren leser innstillingen når programmet starter.
pub fn needs_restart() -> bool {
    RESTART.load(SeqCst)
}

/// Hva som gikk galt sist, om noe: `Some(None)` når brukeren sa nei til Windows.
pub fn trouble() -> Option<Option<i32>> {
    match TROUBLE.load(SeqCst) {
        0 => None,
        DECLINED => Some(None),
        e => Some(Some(e)),
    }
}
