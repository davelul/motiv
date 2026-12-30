//! Rask henting av store filer over HTTP.
//!
//! [`Remote`] deler filen i biter og henter flere samtidig. YouTube struper lange
//! forespørsler, men ikke korte, så dette går mye fortere enn om ffmpeg henter selv.
//! [`Proxy`] gir ffmpeg en adresse på denne maskinen som leser gjennom `Remote`.

use crate::http::{Fail, Http};
use crate::log;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Størrelsen på bitene, hvor mange som hentes samtidig, og hvor mange som får ligge i minnet
const CHUNK: u64 = 2 << 20;
const PARALLEL: usize = 8;
const KEEP: usize = 32;
/// Så lenge kan en fersk adresse svare 403 uten at det betyr nei
const GRACE: Duration = Duration::from_secs(6);

enum Slot {
    Pending,
    /// Biten, og når den sist ble brukt
    Ready(Arc<Vec<u8>>, u64),
}

#[derive(Default)]
struct State {
    slots: HashMap<u64, Slot>,
    queue: VecDeque<u64>,
    workers: usize,
    size: Option<u64>,
    error: Option<Fail>,
    landed: Option<String>,
    tick: u64,
}

pub struct Remote {
    http: Arc<Http>,
    url: String,
    headers: Vec<(String, String)>,
    st: Mutex<State>,
    cv: Condvar,
    closed: AtomicBool,
    pub fetched: AtomicU64,
    /// Øker så lenge det skjer noe
    pub pulse: AtomicU64,
    /// Når adressen begynner å virke
    ready: Instant,
}

impl Remote {
    pub fn new(http: &Arc<Http>, url: &str, headers: &[(String, String)]) -> Arc<Remote> {
        Self::from(http, url, headers, Instant::now().checked_sub(GRACE).unwrap_or_else(Instant::now))
    }

    /// En fil som først kan hentes fra `ready`.
    pub fn from(http: &Arc<Http>, url: &str, headers: &[(String, String)], ready: Instant) -> Arc<Remote> {
        Arc::new(Remote {
            http: http.clone(), url: url.into(), headers: headers.to_vec(), st: Default::default(),
            cv: Condvar::new(), closed: AtomicBool::new(false), fetched: AtomicU64::new(0), pulse: AtomicU64::new(0), ready,
        })
    }

    pub fn close(&self) {
        self.closed.store(true, Release);
        let mut st = self.st.lock().unwrap();
        st.queue.clear();
        st.slots.clear();
        self.cv.notify_all();
    }

    pub fn error(&self) -> Option<Fail> {
        self.st.lock().unwrap().error.clone()
    }

    pub fn size(self: &Arc<Self>, near: u64) -> Result<u64, Fail> {
        if let Some(s) = self.st.lock().unwrap().size {
            return Ok(s);
        }
        self.chunk(near / CHUNK)?;
        self.st.lock().unwrap().size.ok_or(Fail::Other(4))
    }

    /// Hele strekningen fra `from`, `len` byte lang.
    pub fn read(self: &Arc<Self>, from: u64, len: u64, told: &dyn Fn(u64) -> bool) -> Result<Vec<u8>, Fail> {
        let mut out = Vec::with_capacity(len as usize);
        while (out.len() as u64) < len {
            let at = from + out.len() as u64;
            let d = self.chunk(at / CHUNK)?;
            let off = (at % CHUNK) as usize;
            let n = d.len().saturating_sub(off).min(len as usize - out.len());
            if n == 0 {
                return Err(Fail::Other(5));
            }
            out.extend_from_slice(&d[off..off + n]);
            if !told(n as u64) {
                return Err(Fail::Canceled);
            }
        }
        Ok(out)
    }

    /// Gir bit nummer `i`, og setter i gang henting av de neste.
    fn chunk(self: &Arc<Self>, i: u64) -> Result<Arc<Vec<u8>>, Fail> {
        let mut st = self.st.lock().unwrap();
        let ahead = PARALLEL as u64;
        loop {
            if self.closed.load(Acquire) {
                return Err(Fail::Canceled);
            }
            st.tick += 1;
            let tick = st.tick;
            let mut hit = None;
            if let Some(Slot::Ready(d, used)) = st.slots.get_mut(&i) {
                *used = tick;
                hit = Some(d.clone());
            } else if let Some(e) = &st.error {
                return Err(e.clone());
            }
            // Det som står i kø fra et annet sted i filen, er ikke lenger viktig.
            let stale: Vec<u64> = st.queue.iter().copied().filter(|q| *q < i || *q > i + ahead).collect();
            for q in stale {
                st.queue.retain(|x| *x != q);
                st.slots.remove(&q);
            }
            let last = st.size.map(|s| s.saturating_sub(1) / CHUNK);
            for n in i..=i + ahead {
                if n > i && last.is_none_or(|l| n > l) {
                    break; // forbi slutten, eller størrelsen er ikke kjent ennå
                }
                if !st.slots.contains_key(&n) {
                    st.slots.insert(n, Slot::Pending);
                    if n == i { st.queue.push_front(n) } else { st.queue.push_back(n) }
                }
            }
            while st.workers < PARALLEL.min(st.queue.len()) {
                st.workers += 1;
                let me = self.clone();
                std::thread::spawn(move || me.work());
            }
            if let Some(d) = hit {
                return Ok(d);
            }
            st = self.cv.wait(st).unwrap();
        }
    }

    fn work(&self) {
        loop {
            let (i, url) = {
                let mut st = self.st.lock().unwrap();
                let next = if self.closed.load(Acquire) || st.error.is_some() { None } else { st.queue.pop_front() };
                let Some(i) = next else {
                    st.workers -= 1;
                    return;
                };
                (i, st.landed.clone().unwrap_or_else(|| self.url.clone()))
            };
            let got = self.fetch(i, url);
            let mut st = self.st.lock().unwrap();
            if self.closed.load(Acquire) {
                st.workers -= 1;
                return;
            }
            match got {
                Ok(d) => {
                    st.tick += 1;
                    let t = st.tick;
                    st.slots.insert(i, Slot::Ready(Arc::new(d), t));
                    while st.slots.len() > KEEP {
                        let old = st.slots.iter().filter_map(|(k, s)| if let Slot::Ready(_, t) = s { Some((*t, *k)) } else { None }).min();
                        let Some((_, k)) = old else { break };
                        st.slots.remove(&k);
                    }
                }
                Err(e) => {
                    log!("henting stoppet ved bit {i}: {e:?}");
                    st.slots.remove(&i);
                    st.error = Some(e);
                }
            }
            self.cv.notify_all();
        }
    }

    /// Venter litt, men ikke hvis filen lukkes imens.
    fn rest(&self, d: Duration) {
        let end = Instant::now() + d;
        while !self.closed.load(Acquire) && Instant::now() < end {
            self.pulse.fetch_add(1, Relaxed);
            std::thread::sleep(Duration::from_millis(50).min(end.saturating_duration_since(Instant::now())));
        }
    }

    fn fetch(&self, i: u64, mut url: String) -> Result<Vec<u8>, Fail> {
        // Adressene virker først etter en liten stund, og svarer 403 fram til da.
        let early = self.ready.saturating_duration_since(Instant::now());
        if !early.is_zero() {
            log!("adressen gjelder om {:.1} s", early.as_secs_f32());
            self.rest(early);
        }
        let mut last = Fail::Canceled;
        let mut n = 0;
        while n < 4 {
            if self.closed.load(Acquire) {
                return Err(Fail::Canceled);
            }
            let t = Instant::now();
            match self.http.part(&url, &self.headers, i * CHUNK, CHUNK, &self.pulse) {
                Ok(p) => {
                    if t.elapsed().as_secs() >= 8 {
                        log!("tregt nett: bit {i} tok {:.0} s", t.elapsed().as_secs_f32());
                    }
                    self.fetched.fetch_add(p.body.len() as u64, Relaxed);
                    let mut st = self.st.lock().unwrap();
                    st.size = st.size.or(Some(p.size));
                    st.landed = Some(p.url);
                    return Ok(p.body);
                }
                Err(e) => {
                    log!("bit {i} kom ikke etter {:.1} s: {e:?}", t.elapsed().as_secs_f32());
                    let refused = matches!(e, Fail::Status(c, _) if (400..500).contains(&c) && c != 429);
                    last = e;
                    if refused && self.fetched.load(Relaxed) == 0 && Instant::now() < self.ready + GRACE {
                        self.rest(Duration::from_millis(700));
                        continue;
                    }
                    // En signert adresse kan ha gått ut: begynn på nytt fra den opprinnelige.
                    if url != self.url {
                        url = self.url.clone();
                        self.st.lock().unwrap().landed = None;
                    } else if refused && n >= 1 {
                        break;
                    }
                    n += 1;
                    self.rest(Duration::from_millis(200 * n * n));
                }
            }
        }
        Err(last)
    }
}

/// Svarer bare på 127.0.0.1, og bare på adresser med riktig nøkkel.
pub struct Proxy {
    port: u16,
    key: String,
    files: Mutex<HashMap<u32, Arc<Remote>>>,
    next: AtomicU32,
    quit: AtomicBool,
}

/// En fil ffmpeg kan nå. Den blir borte når verdien slippes.
pub struct Served {
    proxy: Arc<Proxy>,
    id: u32,
    pub url: String,
    pub remote: Arc<Remote>,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.proxy.files.lock().unwrap().remove(&self.id);
        self.remote.close();
    }
}

impl Proxy {
    pub fn start() -> std::io::Result<Arc<Proxy>> {
        use std::hash::{BuildHasher, RandomState};
        let l = TcpListener::bind("127.0.0.1:0")?;
        let me = Arc::new(Proxy {
            port: l.local_addr()?.port(),
            key: format!("{:016x}{:016x}", RandomState::new().hash_one(1), RandomState::new().hash_one(2)),
            files: Default::default(),
            next: AtomicU32::new(1),
            quit: AtomicBool::new(false),
        });
        let p = me.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                if p.quit.load(Acquire) {
                    return;
                }
                if let Ok(c) = c {
                    let p = p.clone();
                    std::thread::spawn(move || p.answer(c));
                }
            }
        });
        Ok(me)
    }

    /// Slutter å lytte.
    pub fn stop(&self) {
        self.quit.store(true, Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }

    pub fn serve(self: &Arc<Self>, remote: Arc<Remote>) -> Served {
        let id = self.next.fetch_add(1, Relaxed);
        self.files.lock().unwrap().insert(id, remote.clone());
        let url = format!("http://127.0.0.1:{}/{}/{id}", self.port, self.key);
        Served { proxy: self.clone(), id, url, remote }
    }

    fn answer(&self, mut c: TcpStream) -> Option<()> {
        let _ = c.set_nodelay(true);
        let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
        let (mut from, mut to, mut ranged, mut path) = (0u64, None, false, String::new());
        let mut rd = BufReader::new(c.try_clone().ok()?);
        for n in 0..64 {
            let mut l = String::new();
            rd.by_ref().take(8192).read_line(&mut l).ok()?;
            let l = l.trim_end();
            if l.is_empty() {
                break;
            }
            if n == 0 {
                path = l.split(' ').nth(1)?.to_string();
            } else if let Some((k, v)) = l.split_once(':') {
                if k.eq_ignore_ascii_case("range") {
                    let (a, b) = v.trim().strip_prefix("bytes=")?.split_once('-')?;
                    (from, to, ranged) = (a.parse().ok()?, b.parse::<u64>().ok(), true);
                }
            }
        }
        let id: u32 = path.strip_prefix('/')?.strip_prefix(&self.key)?.strip_prefix('/')?.parse().ok()?;
        let remote = self.files.lock().unwrap().get(&id)?.clone();
        let Ok(size) = remote.size(from) else {
            let _ = c.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return None;
        };
        if from >= size {
            let _ = write!(c, "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            return None;
        }
        let end = to.map_or(size, |t| (t + 1).min(size));
        let status = if ranged { "206 Partial Content" } else { "200 OK" };
        write!(c, "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{size}\r\nConnection: close\r\n\r\n", end - from, end - 1).ok()?;
        let mut pos = from;
        while pos < end {
            let d = remote.chunk(pos / CHUNK).ok()?;
            let off = (pos % CHUNK) as usize;
            let n = d.len().saturating_sub(off).min((end - pos) as usize);
            if n == 0 {
                return None;
            }
            c.write_all(&d[off..off + n]).ok()?;
            pos += n as u64;
        }
        Some(())
    }
}
