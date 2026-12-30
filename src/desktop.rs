//! Alt som handler om selve skrivebordet: skjermer, laget bak ikonene og
//! hvilke vinduer som ligger over.

use crate::t;
use crate::geometry::{Rect, Side, Win};
use crate::log;
use crate::sys::from_wide;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, PartialEq, Debug)]
pub struct Monitor {
    /// Stabil ID som overlever omstart
    pub id: String,
    pub name: String,
    pub full: Rect,
    pub work: Rect,
    pub primary: bool,
    /// Oppdateringer per sekund
    pub hz: u32,
    /// Er navnet en plassering, som «Venstre skjerm»?
    pub placed: bool,
}

impl Monitor {
    /// Navnet midt i en setning
    pub fn inline(&self) -> String {
        match (self.placed, crate::lang::english()) {
            (false, _) => self.name.clone(),
            (true, true) => format!("the {}", self.name.to_lowercase()),
            (true, false) => self.name.to_lowercase(),
        }
    }
}

/// To like skjermer heter det samme. Da er det mer nyttig å vite hvor de står.
pub fn tell_apart(list: &mut [Monitor]) {
    let names: Vec<String> = list.iter().map(|m| m.name.clone()).collect();
    let full: Vec<Rect> = list.iter().map(|m| m.full).collect();
    for (m, side) in list.iter_mut().zip(crate::geometry::sides(&names.iter().map(String::as_str).collect::<Vec<_>>(), &full)) {
        m.name = match side {
            None => continue,
            Some(Side::Left) => t!("Venstre skjerm", "Left screen").into(),
            Some(Side::Right) => t!("Høyre skjerm", "Right screen").into(),
            Some(Side::Upper) => t!("Øvre skjerm", "Upper screen").into(),
            Some(Side::Lower) => t!("Nedre skjerm", "Lower screen").into(),
            Some(Side::Number(n)) => t!("Skjerm {}", "Screen {}", n),
        };
        m.placed = !matches!(side, Some(Side::Number(_)));
    }
}

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

/// (GDI-navn, produktnavn), for eksempel ("\\.\DISPLAY1", "DELL U2723QE").
fn friendly_names() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
            != ERROR_SUCCESS
        {
            return out;
        }
        for p in paths.iter().take(np as usize) {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = std::mem::size_of_val(&src) as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            let mut dst = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            dst.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            dst.header.size = std::mem::size_of_val(&dst) as u32;
            dst.header.adapterId = p.targetInfo.adapterId;
            dst.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) == 0 && DisplayConfigGetDeviceInfo(&mut dst.header) == 0 {
                out.push((from_wide(&src.viewGdiDeviceName), from_wide(&dst.monitorFriendlyDeviceName)));
            }
        }
    }
    out
}

pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, p: LPARAM) -> BOOL {
        (*(p.0 as *mut Vec<HMONITOR>)).push(m);
        true.into()
    }
    let mut handles: Vec<HMONITOR> = Vec::new();
    let names = friendly_names();
    let mut list = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut handles as *mut _ as isize));
        for h in handles {
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of_val(&mi) as u32;
            if !GetMonitorInfoW(h, &mut mi as *mut _ as _).as_bool() {
                continue;
            }
            let gdi = from_wide(&mi.szDevice);
            let mut dd = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
            const INTERFACE_NAME: u32 = 1;
            let dev = EnumDisplayDevicesW(PCWSTR(mi.szDevice.as_ptr()), 0, &mut dd, INTERFACE_NAME).as_bool();
            let id = if dev { from_wide(&dd.DeviceID) } else { String::new() };
            let name = names.iter().find(|(g, n)| *g == gdi && !n.is_empty()).map(|(_, n)| n.clone());
            let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
            let known = EnumDisplaySettingsW(PCWSTR(mi.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool();
            list.push(Monitor {
                id: if id.is_empty() { gdi } else { id },
                name: name.unwrap_or_default(),
                full: rect(mi.monitorInfo.rcMonitor),
                work: rect(mi.monitorInfo.rcWork),
                primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                // 0 og 1 betyr «standard»
                hz: if known && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 60 },
                placed: false,
            });
        }
    }
    // Kun for testing: del én skjerm i to.
    #[cfg(feature = "split-screen")]
    if let Some(m) = list.pop() {
        for i in 0..2 {
            let half = |r: Rect| Rect::new(if i == 0 { r.l } else { r.l + r.w() / 2 }, r.t, if i == 0 { r.l + r.w() / 2 } else { r.r }, r.b);
            list.push(Monitor { id: format!("{}-{i}", m.id), name: "XG27UCDMG".into(), full: half(m.full), work: half(m.work), primary: i == 0, hz: m.hz, placed: false });
        }
    }
    list.sort_by_key(|m| (m.full.l, m.full.t));
    // To like skjermer kan i sjeldne tilfeller ha samme ID.
    for i in 1..list.len() {
        if list[..i].iter().any(|m| m.id == list[i].id) {
            list[i].id = format!("{}#{i}", list[i].id);
        }
    }
    for (i, m) in list.iter_mut().enumerate() {
        if m.name.is_empty() {
            m.name = t!("Skjerm {}", "Screen {}", i + 1);
        }
    }
    list
}

/// Der bakgrunnsvinduene skal bo.
#[derive(Clone, Copy, Debug)]
pub enum Host {
    /// Windows 11 24H2 og nyere: barn av Progman, rett under ikonlaget.
    Raised { progman: HWND, icons: HWND },
    /// Eldre: et eget WorkerW-vindu bak ikonene.
    Worker(HWND),
    /// Uten vanlig skrivebord (annet skall): bakerst av alle vinduer.
    Bottom,
}

pub fn find_host() -> Host {
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        let found = &mut *(p.0 as *mut (HWND, HWND));
        if let Ok(icons) = FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), None) {
            found.0 = icons;
            found.1 = FindWindowExW(None, Some(h), w!("WorkerW"), None).unwrap_or_default();
            return false.into();
        }
        true.into()
    }
    unsafe {
        let Ok(progman) = FindWindowW(w!("Progman"), None) else {
            log!("skrivebord: fant ikke Progman, legger oss bakerst");
            return Host::Bottom;
        };
        // Udokumentert, men brukt av alle slike programmer: be Windows skille
        // ikonene fra bakgrunnen.
        SendMessageTimeoutW(progman, 0x052C, WPARAM(0xD), LPARAM(1), SMTO_NORMAL, 1000, None);
        let raised = GetWindowLongPtrW(progman, GWL_EXSTYLE) as u32 & WS_EX_NOREDIRECTIONBITMAP.0 != 0;
        let mut found = (HWND::default(), HWND::default());
        let _ = EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize));
        let host = if raised && !found.0.is_invalid() {
            Host::Raised { progman, icons: found.0 }
        } else if !found.1.is_invalid() {
            Host::Worker(found.1)
        } else {
            Host::Bottom
        };
        log!("skrivebord: {host:?}");
        host
    }
}

pub const CLASS: PCWSTR = w!("MotivBakgrunn");

unsafe extern "system" fn wall_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let _ = ValidateRect(Some(h), None);
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}

pub fn register() {
    unsafe {
        let c = WNDCLASSW {
            lpfnWndProc: Some(wall_proc),
            hInstance: GetModuleHandleW(None).unwrap_or_default().into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassW(&c);
    }
}

/// Lager et skjult vindu på riktig sted. Det vises når første bilde er klart.
pub fn create(host: &Host, r: &Rect) -> windows::core::Result<HWND> {
    unsafe {
        let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let inst = GetModuleHandleW(None)?;
        let h = CreateWindowExW(
            if matches!(host, Host::Raised { .. }) { ex | WS_EX_LAYERED } else { ex },
            CLASS, w!("Motiv"), WS_POPUP | WS_DISABLED, r.l, r.t, r.w(), r.h(), None, None, Some(inst.into()), None,
        )?;
        let child = || {
            SetWindowLongPtrW(h, GWL_STYLE, (WS_CHILD | WS_DISABLED).0 as isize);
        };
        let res = match *host {
            Host::Raised { progman, .. } => {
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA);
                child();
                SetParent(h, Some(progman)).map(|_| ())
            }
            Host::Worker(w) => {
                child();
                SetParent(h, Some(w)).map(|_| ())
            }
            Host::Bottom => Ok(()),
        };
        if let Err(e) = res {
            log!("skrivebord: SetParent feilet: {e}");
            let _ = DestroyWindow(h);
            return Err(e);
        }
        arrange(host, h, r);
        Ok(h)
    }
}

/// Et skjult barnevindu inni `parent`, til forhåndsvisning. Motoren tegner i det som på en skjerm.
pub fn stage(parent: HWND, r: &Rect) -> windows::core::Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        CreateWindowExW(Default::default(), CLASS, None, WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS, r.l, r.t, r.w(), r.h(), Some(parent), None, Some(inst.into()), None)
    }
}

pub const SAVER: PCWSTR = w!("MotivSparer");

/// Et vindu over alt annet på skjermen, til skjermspareren. Helt gjennomsiktig til å begynne med.
pub fn cover(r: &Rect) -> windows::core::Result<HWND> {
    unsafe {
        let inst = GetModuleHandleW(None)?;
        let h = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED, SAVER, w!("Motiv"), WS_POPUP, r.l, r.t, r.w(), r.h(), None, None, Some(inst.into()), None)?;
        opacity(h, 0);
        Ok(h)
    }
}

pub fn opacity(h: HWND, alpha: u8) {
    unsafe {
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// Plasserer vinduet på skjermen og i riktig rekkefølge.
pub fn arrange(host: &Host, h: HWND, r: &Rect) {
    unsafe {
        let (after, parent) = match *host {
            Host::Raised { progman, icons } => (icons, progman),
            Host::Worker(w) => (HWND_TOP, w),
            Host::Bottom => (HWND_BOTTOM, HWND::default()),
        };
        let mut pt = [POINT { x: r.l, y: r.t }];
        if !parent.is_invalid() {
            MapWindowPoints(None, Some(parent), &mut pt);
        }
        let _ = SetWindowPos(h, Some(after), pt[0].x, pt[0].y, r.w(), r.h(), SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        // Windows' eget bakgrunnslag skal ligge under vårt.
        if let Host::Raised { progman, .. } = *host {
            if let Ok(ww) = FindWindowExW(Some(progman), None, w!("WorkerW"), None) {
                let _ = SetWindowPos(ww, Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

/// Får Windows til å tegne den vanlige bakgrunnen igjen. Rører ikke innstillingen for den.
pub fn restore(host: &Host) {
    if let Host::Worker(w) = *host {
        unsafe {
            let _ = RedrawWindow(Some(w), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
        }
    }
}

fn class_of(h: HWND) -> String {
    let mut b = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut b) } as usize;
    String::from_utf16_lossy(&b[..n])
}

/// Er dette et vanlig programvindu brukeren ser foran skrivebordet?
unsafe fn counts(h: HWND) -> Option<Rect> {
    if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
        return None;
    }
    let ex = WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32);
    // Overlegg man klikker gjennom (FPS-målere, opptak) dekker ingenting.
    if ex.contains(WS_EX_TRANSPARENT) || (ex.contains(WS_EX_NOACTIVATE) && ex.contains(WS_EX_TOOLWINDOW)) {
        return None;
    }
    if ex.contains(WS_EX_LAYERED) {
        let (mut alpha, mut how) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
        if GetLayeredWindowAttributes(h, None, Some(&mut alpha), Some(&mut how)).is_ok()
            && how.contains(LWA_ALPHA)
            && alpha < 32
        {
            return None;
        }
    }
    let mut pid = 0;
    GetWindowThreadProcessId(h, Some(&mut pid));
    // Vårt eget vindu pauser ikke, så du ser hva du endrer. Fyller det skjermen, er det ingenting å se.
    if pid == GetCurrentProcessId() && !IsZoomed(h).as_bool() {
        return None;
    }
    // Vinduer på andre virtuelle skrivebord og sovende apper er «cloaked».
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
    if cloaked != 0 {
        return None;
    }
    let mut r = RECT::default();
    if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, 16).is_err() {
        GetWindowRect(h, &mut r).ok()?;
    }
    let r = rect(r);
    if r.w() < 2 || r.h() < 2 {
        return None;
    }
    if matches!(
        class_of(h).as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland" | "XamlExplorerHostIslandWindow" | "Windows.UI.Core.CoreWindow"
            | "ForegroundStaging" | "#32769"
    ) {
        return None;
    }
    Some(r)
}

/// Alle programvinduer, øverste først.
pub fn windows_above() -> Vec<Win> {
    struct Scan {
        front: HWND,
        list: Vec<Win>,
    }
    unsafe extern "system" fn each(h: HWND, p: LPARAM) -> BOOL {
        let s = &mut *(p.0 as *mut Scan);
        if let Some(rect) = counts(h) {
            s.list.push(Win { rect, focused: h == s.front });
        }
        true.into()
    }
    unsafe {
        let front = GetForegroundWindow();
        // En dialogboks tilhører vinduet den ble åpnet fra.
        let mut s = Scan { front: GetAncestor(front, GA_ROOT), list: Vec::new() };
        let _ = EnumWindows(Some(each), LPARAM(&mut s as *mut _ as isize));
        s.list
    }
}
