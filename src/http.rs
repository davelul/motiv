//! Liten HTTP-klient oppå WinHTTP, som følger med Windows. Tilkoblinger holdes
//! åpne og gjenbrukes, så bare det aller første søket må koble opp.

use crate::t;
use crate::sys::{proc, wide};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

type H = *mut c_void;

/// WINHTTP_OPTION_DECOMPRESSION: 0 ingen, 1 gzip
const UNPACK: u32 = 118;
/// Windows klarte ikke å pakke ut svaret (E_ABORT)
const GARBLED: Fail = Fail::Other(0x8000_4004);

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Fail {
    Offline,
    Timeout,
    Canceled,
    Status(u16, String),
    Other(u32),
}

impl Fail {
    pub fn text(&self) -> String {
        match self {
            Fail::Offline => t!("Får ikke kontakt. Sjekk nettforbindelsen.", "Can't connect. Check your internet connection.").into(),
            Fail::Timeout => t!("Siden svarer ikke akkurat nå.", "The site isn't responding right now.").into(),
            // Avbrøt brukeren selv, trengs ingen tekst.
            Fail::Canceled => String::new(),
            Fail::Status(429, _) => t!("Mange søk på kort tid. Vent et halvt minutt.", "Many searches in a short time. Wait half a minute.").into(),
            Fail::Status(c, _) if *c >= 500 => t!("Siden har problemer akkurat nå.", "The site is having problems right now.").into(),
            Fail::Status(c, _) => t!("Siden svarte med feil {c}.", "The site answered with error {c}.",),
            Fail::Other(c) => t!("Nettverksfeil {c:#x}.", "Network error {c:#x}.",),
        }
    }
}

struct Api {
    open: unsafe extern "system" fn(*const u16, u32, *const u16, *const u16, u32) -> H,
    connect: unsafe extern "system" fn(H, *const u16, u16, u32) -> H,
    request: unsafe extern "system" fn(H, *const u16, *const u16, *const u16, *const u16, *const *const u16, u32) -> H,
    send: unsafe extern "system" fn(H, *const u16, u32, *const c_void, u32, u32, usize) -> i32,
    receive: unsafe extern "system" fn(H, *mut c_void) -> i32,
    headers: unsafe extern "system" fn(H, u32, *const u16, *mut c_void, *mut u32, *mut u32) -> i32,
    read: unsafe extern "system" fn(H, *mut c_void, u32, *mut u32) -> i32,
    option: unsafe extern "system" fn(H, u32, *const c_void, u32) -> i32,
    add: unsafe extern "system" fn(H, *const u16, u32, u32) -> i32,
    timeouts: unsafe extern "system" fn(H, i32, i32, i32, i32) -> i32,
    close: unsafe extern "system" fn(H) -> i32,
}

pub struct Http {
    api: Api,
    session: usize,
    hosts: Mutex<HashMap<(String, u16), usize>>,
}

/// En del av en fil
pub struct Part {
    pub body: Vec<u8>,
    /// Hvor stor hele filen er
    pub size: u64,
    /// Adressen vi endte på etter videresendinger
    pub url: String,
}

struct Handle<'a>(H, &'a Api);

impl Drop for Handle<'_> {
    fn drop(&mut self) {
        unsafe { (self.1.close)(self.0) };
    }
}

fn last() -> Fail {
    match unsafe { windows::Win32::Foundation::GetLastError() }.0 {
        12007 | 12029 | 12030 => Fail::Offline,
        12002 => Fail::Timeout,
        c => Fail::Other(c),
    }
}

impl Http {
    pub fn new() -> windows::core::Result<Http> {
        unsafe {
            const DLL: &str = "winhttp.dll";
            let api = Api {
                open: proc(DLL, b"WinHttpOpen\0")?,
                connect: proc(DLL, b"WinHttpConnect\0")?,
                request: proc(DLL, b"WinHttpOpenRequest\0")?,
                send: proc(DLL, b"WinHttpSendRequest\0")?,
                receive: proc(DLL, b"WinHttpReceiveResponse\0")?,
                headers: proc(DLL, b"WinHttpQueryHeaders\0")?,
                read: proc(DLL, b"WinHttpReadData\0")?,
                option: proc(DLL, b"WinHttpSetOption\0")?,
                add: proc(DLL, b"WinHttpAddRequestHeaders\0")?,
                timeouts: proc(DLL, b"WinHttpSetTimeouts\0")?,
                close: proc(DLL, b"WinHttpCloseHandle\0")?,
            };
            let agent = wide(concat!("Motiv/", env!("CARGO_PKG_VERSION")));
            const AUTOMATIC_PROXY: u32 = 4;
            let s = (api.open)(agent.as_ptr(), AUTOMATIC_PROXY, std::ptr::null(), std::ptr::null(), 0);
            if s.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            (api.timeouts)(s, 6000, 8000, 10000, 15000);
            // HTTP/2 og gzip der Windows kan det. Eldre utgaver sier bare nei takk. «deflate» tilbys
            // ikke: tjenere sender den med zlib-hode, slik standarden sier, og det kan ikke Windows lese.
            for (option, value) in [(133u32, 1u32), (UNPACK, 1)] {
                (api.option)(s, option, &value as *const u32 as _, 4);
            }
            Ok(Http { api, session: s as usize, hosts: Default::default() })
        }
    }

    fn host(&self, name: &str, port: u16) -> Result<H, Fail> {
        let mut hosts = self.hosts.lock().unwrap();
        if let Some(h) = hosts.get(&(name.to_string(), port)) {
            return Ok(*h as H);
        }
        let w = wide(name);
        let h = unsafe { (self.api.connect)(self.session as H, w.as_ptr(), port, 0) };
        if h.is_null() {
            return Err(last());
        }
        hosts.insert((name.to_string(), port), h as usize);
        Ok(h)
    }

    /// Henter `url` bit for bit. `sink` får (ventet lengde, bit) og svarer om vi skal fortsette.
    pub fn stream(&self, url: &str, sink: &mut dyn FnMut(Option<u64>, &[u8]) -> bool) -> Result<(), Fail> {
        // En gjenbrukt tilkobling kan være lukket i den andre enden. Da holder det å prøve igjen.
        let mut begun = false;
        let mut once = |begun: &mut bool, packed: bool| {
            self.attempt(url, packed, &mut |n, b| {
                *begun = true;
                sink(n, b)
            })
        };
        match once(&mut begun, true) {
            Err(Fail::Offline) if !begun => once(&mut begun, true),
            // Da ber vi om det samme upakket.
            Err(GARBLED) if !begun => once(&mut begun, false),
            r => r,
        }
    }

    /// Gjør klar en forespørsel, uten å sende den.
    fn prepare(&self, url: &str) -> Result<Handle<'_>, Fail> {
        let (secure, rest) = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => (true, r),
            (_, Some(r)) => (false, r),
            _ => return Err(Fail::Other(0)),
        };
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let (host, port) = match host.split_once(':') {
            Some((h, p)) => (h, p.parse().map_err(|_| Fail::Other(1))?),
            None => (host, if secure { 443 } else { 80 }),
        };
        let conn = self.host(host, port)?;
        let path = wide(if path.is_empty() { "/" } else { path });
        const SECURE: u32 = 0x0080_0000;
        let get = wide("GET");
        let req = unsafe { (self.api.request)(conn, get.as_ptr(), path.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null(), if secure { SECURE } else { 0 }) };
        if req.is_null() { Err(last()) } else { Ok(Handle(req, &self.api)) }
    }

    /// Sender forespørselen og gir statuskoden.
    unsafe fn send(&self, req: &Handle) -> Result<u16, Fail> {
        let a = &self.api;
        if (a.send)(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0 || (a.receive)(req.0, std::ptr::null_mut()) == 0 {
            return Err(last());
        }
        Ok(self.number(req, 19).unwrap_or(0) as u16)
    }

    unsafe fn number(&self, req: &Handle, what: u32) -> Option<u32> {
        const AS_NUMBER: u32 = 0x2000_0000;
        let (mut v, mut n) = (0u32, 4u32);
        ((self.api.headers)(req.0, what | AS_NUMBER, std::ptr::null(), &mut v as *mut u32 as _, &mut n, std::ptr::null_mut()) != 0).then_some(v)
    }

    /// Lar oss følge videresendinger selv, så vi vet hvor vi havner.
    unsafe fn stay(&self, req: &Handle) {
        const DISABLE: u32 = 63;
        const REDIRECTS: u32 = 2;
        (self.api.option)(req.0, DISABLE, &REDIRECTS as *const u32 as _, 4);
    }

    unsafe fn location(&self, req: &Handle) -> Result<String, Fail> {
        const LOCATION: u32 = 33;
        let mut b = vec![0u16; 8192];
        let mut n = b.len() as u32 * 2;
        if (self.api.headers)(req.0, LOCATION, std::ptr::null(), b.as_mut_ptr() as _, &mut n, std::ptr::null_mut()) == 0 {
            return Err(last());
        }
        Ok(crate::sys::from_wide(&b))
    }

    /// Dit `url` sender oss videre, eller None når den ikke gjør det.
    pub fn redirect(&self, url: &str) -> Result<Option<String>, Fail> {
        unsafe {
            let req = self.prepare(url)?;
            self.stay(&req);
            match self.send(&req)? {
                300..=399 => self.location(&req).map(Some),
                200 => Ok(None),
                c => Err(Fail::Status(c, String::new())),
            }
        }
    }

    /// Henter bytene fra og med `from`, høyst `len` av dem. `seen` øker etter hvert som de kommer.
    pub fn part(&self, url: &str, headers: &[(String, String)], from: u64, len: u64, seen: &AtomicU64) -> Result<Part, Fail> {
        let mut url = url.to_string();
        for _ in 0..8 {
            match self.piece(&url, headers, from, len, seen)? {
                Ok((body, size)) => return Ok(Part { body, size, url }),
                Err(to) if to.starts_with("https://") || to.starts_with("http://") && url.starts_with("http://") => url = to,
                // Uten tjenernavn gjelder den samme tjener.
                Err(to) if to.starts_with('/') => {
                    let host = url.find("://").and_then(|i| url[i + 3..].find('/').map(|j| i + 3 + j)).unwrap_or(url.len());
                    url = format!("{}{to}", &url[..host]);
                }
                Err(_) => break,
            }
        }
        Err(Fail::Other(11))
    }

    /// Ett forsøk: (bytene, hele størrelsen), eller adressen vi blir sendt videre til.
    #[allow(clippy::type_complexity)]
    fn piece(&self, url: &str, headers: &[(String, String)], from: u64, len: u64, seen: &AtomicU64) -> Result<Result<(Vec<u8>, u64), String>, Fail> {
        let a = &self.api;
        unsafe {
            let req = self.prepare(url)?;
            self.stay(&req);
            (a.option)(req.0, UNPACK, &0u32 as *const u32 as _, 4);
            const ADD_OR_REPLACE: u32 = 0xA000_0000;
            let range = ("Range".to_string(), format!("bytes={from}-{}", from + len - 1));
            for (k, v) in headers.iter().chain([&range]) {
                if !format!("{k}{v}").contains(['\r', '\n']) {
                    (a.add)(req.0, wide(&format!("{k}: {v}")).as_ptr(), u32::MAX, ADD_OR_REPLACE);
                }
            }
            match self.send(&req)? {
                206 => {}
                300..=399 => return self.location(&req).map(Err),
                c => return Err(Fail::Status(c, String::new())),
            }
            const CONTENT_RANGE: u32 = 53;
            let mut b = [0u16; 128];
            let mut n = 256;
            let size: u64 = if (a.headers)(req.0, CONTENT_RANGE, std::ptr::null(), b.as_mut_ptr() as _, &mut n, std::ptr::null_mut()) != 0 {
                crate::sys::from_wide(&b).rsplit('/').next().and_then(|s| s.trim().parse().ok())
            } else {
                None
            }
            .ok_or(Fail::Other(3))?;
            let want = size.saturating_sub(from).min(len) as usize;
            let mut body = vec![0u8; want];
            let mut at = 0;
            while at < want {
                let mut n = 0;
                if (a.read)(req.0, body[at..].as_mut_ptr() as _, (want - at).min(256 << 10) as u32, &mut n) == 0 {
                    return Err(last());
                }
                if n == 0 {
                    return Err(Fail::Offline);
                }
                at += n as usize;
                seen.fetch_add(n as u64, Relaxed);
            }
            Ok(Ok((body, size)))
        }
    }

    fn attempt(&self, url: &str, packed: bool, sink: &mut dyn FnMut(Option<u64>, &[u8]) -> bool) -> Result<(), Fail> {
        let a = &self.api;
        unsafe {
            let req = self.prepare(url)?;
            if !packed {
                (a.option)(req.0, UNPACK, &0u32 as *const u32 as _, 4);
            }
            let status = self.send(&req)?;
            let length = self.number(&req, 5).map(|n| n as u64);
            let ok = status == 200;
            let mut problem = Vec::new();
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let mut n = 0;
                if (a.read)(req.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut n) == 0 {
                    return Err(last());
                }
                if n == 0 {
                    break;
                }
                let part = &buf[..n as usize];
                if !ok {
                    problem.extend_from_slice(&part[..part.len().min(300)]);
                    if problem.len() >= 300 {
                        break;
                    }
                } else if !sink(length, part) {
                    return Err(Fail::Canceled);
                }
            }
            if ok { Ok(()) } else { Err(Fail::Status(status, String::from_utf8_lossy(&problem).into_owned())) }
        }
    }

    pub fn get(&self, url: &str, limit: usize) -> Result<Vec<u8>, Fail> {
        let mut out = Vec::new();
        self.stream(url, &mut |_, b| {
            out.extend_from_slice(b);
            out.len() <= limit
        })?;
        Ok(out)
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            for h in self.hosts.lock().unwrap().values() {
                (self.api.close)(*h as H);
            }
            (self.api.close)(self.session as H);
        }
    }
}
