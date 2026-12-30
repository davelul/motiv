//! Søk, miniatyrer og nedlastinger i bakgrunnen, med hurtiglager på disk.
//! Trådene startes når Utforsk åpnes, og sover når det ikke er noe å gjøre.

use crate::t;
use crate::catalog::{check_url, parse, trusted, FileOpt, Hit, Page, Query, Source};
use crate::http::{Fail, Http};
use crate::log;
use crate::still::{decode, Pixels};
use crate::sys::cache_dir;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Pixabay krever at svar gjenbrukes i 24 timer. Det gjør også gamle søk umiddelbare.
const FRESH: Duration = Duration::from_secs(24 * 3600);
/// Kjennetegn på at nøkkelen er avvist. Vinduet viser en egen tekst for det.
pub const KEY_REJECTED: &str = "key rejected";
const CACHE_LIMIT: u64 = 400 * 1024 * 1024;

pub enum Event {
    Found { query: Query, result: Result<Page, String> },
    Thumb { url: String, picture: Option<Pixels> },
    Progress { id: String, done: u64, total: u64 },
    /// Forhåndsvisning: på vei, og klar
    PeekProgress { id: String, done: u64, total: u64 },
    Peek { id: String, result: Result<PathBuf, String> },
    Saved { hit: Box<Hit>, result: Result<PathBuf, String> },
    Key { key: String, result: Result<(), String> },
}

enum Job {
    Search { query: Query, key: String, round: u32 },
    Thumb(String),
    Check(String),
}

#[derive(Default)]
struct Queue {
    urgent: VecDeque<Job>,
    /// Sist spurt om først: det er det brukeren ser på nå
    thumbs: Vec<String>,
    wanted: HashSet<String>,
    quit: bool,
}

struct Shared {
    http: Http,
    queue: Mutex<Queue>,
    wake: Condvar,
    events: Mutex<Vec<Event>>,
    pages: Mutex<HashMap<String, (SystemTime, Page)>>,
    recent: Mutex<HashMap<Source, VecDeque<Instant>>>,
    /// Hvilket søk som er det nyeste; eldre hoppes over
    round: Mutex<u32>,
    notify: isize,
    msg: u32,
}

pub struct Net {
    shared: Arc<Shared>,
    downloads: HashMap<String, Arc<AtomicBool>>,
    peek: Option<Arc<AtomicBool>>,
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

fn cached(url: &str, ext: &str) -> PathBuf {
    cache_dir().join(format!("{:016x}.{ext}", fnv(url)))
}

fn write(path: &PathBuf, data: &[u8]) {
    let tmp = path.with_extension(format!("tmp{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    if std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, path)).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

impl Shared {
    fn send(&self, e: Event) {
        let mut q = self.events.lock().unwrap();
        q.push(e);
        if q.len() == 1 {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.notify as _)), self.msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Lagret svar, fra minnet eller disken.
    fn stored(&self, q: &Query) -> Option<Page> {
        let url = q.url();
        if let Some((at, p)) = self.pages.lock().unwrap().get(&url) {
            if at.elapsed().is_ok_and(|e| e < FRESH) {
                return Some(p.clone());
            }
        }
        let path = cached(&url, "json");
        let at = std::fs::metadata(&path).ok()?.modified().ok()?;
        if at.elapsed().ok()? > FRESH {
            return None;
        }
        let page = parse(q, &std::fs::read_to_string(path).ok()?)?;
        self.pages.lock().unwrap().insert(url, (at, page.clone()));
        Some(page)
    }

    /// Holder oss under kildens grense. Gir false hvis søket ble utdatert mens vi ventet.
    fn pace(&self, source: Source, round: u32) -> bool {
        let limit = if source == Source::Pixabay { 90 } else { 40 };
        loop {
            {
                let mut all = self.recent.lock().unwrap();
                let r = all.entry(source).or_default();
                while r.front().is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
                    r.pop_front();
                }
                if r.len() < limit {
                    r.push_back(Instant::now());
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
            if *self.round.lock().unwrap() != round || self.queue.lock().unwrap().quit {
                return false;
            }
        }
    }

    fn ask(&self, q: &Query, key: &str, round: u32) -> Result<Page, Fail> {
        if let Some(p) = self.stored(q) {
            return Ok(p);
        }
        if !self.pace(q.source, round) {
            return Err(Fail::Canceled);
        }
        let t = Instant::now();
        let body = self.http.get(&q.url_with_key(key), 8 << 20)?;
        let text = String::from_utf8_lossy(&body);
        let page = parse(q, &text).ok_or(Fail::Other(2))?;
        // Adressen logges aldri; den inneholder nøkkelen.
        log!("søk hos {:?}: {} treff på {} ms", q.source, page.total, t.elapsed().as_millis());
        write(&cached(&q.url(), "json"), &body);
        self.pages.lock().unwrap().insert(q.url(), (SystemTime::now(), page.clone()));
        Ok(page)
    }

    fn search(&self, mut q: Query, key: &str, round: u32) {
        let mut r = self.ask(&q, key, round);
        // Få treff på engelsk? Da var det kanskje norsk.
        if q.source == Source::Pixabay && q.page == 1 && !q.norwegian && !q.text.is_empty() {
            if let Ok(p) = &r {
                if p.total < 8 {
                    let no = Query { norwegian: true, ..q.clone() };
                    if let Ok(n) = self.ask(&no, key, round) {
                        if n.total > p.total {
                            (q, r) = (no, Ok(n));
                        }
                    }
                }
            }
        }
        let result = match r {
            Err(Fail::Canceled) => return,
            Err(e) => {
                log!("søk hos {:?} feilet: {}", q.source, e.text());
                match e {
                    Fail::Status(400 | 401 | 403, t) if q.source == Source::Pixabay && t.to_lowercase().contains("key") => Err(KEY_REJECTED.into()),
                    e => Err(e.text()),
                }
            }
            Ok(p) => Ok(p),
        };
        self.send(Event::Found { query: q, result });
    }

    fn thumb(&self, url: String) {
        let path = cached(&url, "img");
        let from_disk = std::fs::read(&path).ok().and_then(|d| decode(&d, (480, 270)).ok());
        let picture = from_disk.or_else(|| {
            let d = trusted(&url).then(|| self.http.get(&url, 8 << 20).ok()).flatten()?;
            let p = decode(&d, (480, 270)).ok()?;
            write(&path, &d);
            Some(p)
        });
        self.queue.lock().unwrap().wanted.remove(&url);
        self.send(Event::Thumb { url, picture });
    }

    fn check(&self, key: String) {
        let result = match self.http.get(&check_url(&key), 1 << 20) {
            Ok(_) => Ok(()),
            Err(Fail::Status(400 | 401 | 403, _)) => Err(t!("Pixabay godtok ikke nøkkelen. Kopier hele, også tallene foran bindestreken.", "Pixabay didn't accept the key. Copy all of it, including the digits before the hyphen.").to_string()),
            Err(e) => Err(e.text()),
        };
        self.send(Event::Key { key, result });
    }

    fn work(&self) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        loop {
            let job = {
                let mut q = self.queue.lock().unwrap();
                loop {
                    if q.quit {
                        return;
                    }
                    if let Some(j) = q.urgent.pop_front() {
                        break j;
                    }
                    if let Some(t) = q.thumbs.pop() {
                        break Job::Thumb(t);
                    }
                    q = self.wake.wait(q).unwrap();
                }
            };
            match job {
                Job::Search { query, key, round } => {
                    if query.page > 1 || *self.round.lock().unwrap() == round {
                        self.search(query, &key, round);
                    }
                }
                Job::Thumb(u) => self.thumb(u),
                Job::Check(k) => self.check(k),
            }
        }
    }

    /// Henter `f` til `path`. Ligger den i hurtiglageret fra en forhåndsvisning, kopieres den derfra.
    fn fetch(&self, f: &FileOpt, path: &PathBuf, stop: &AtomicBool, told: &dyn Fn(u64, u64)) -> Result<(), String> {
        if path.exists() {
            return Ok(());
        }
        if !trusted(&f.url) {
            return Err(t!("Ukjent adresse", "Unknown address").into());
        }
        let disk = |e: std::io::Error| match e.kind() {
            std::io::ErrorKind::StorageFull => t!("Disken er full.", "The disk is full.").to_string(),
            _ => t!("Kan ikke lagre filen ({e}).", "Can't save the file ({e}).",),
        };
        std::fs::create_dir_all(path.parent().unwrap()).map_err(disk)?;
        let part = path.with_extension("part");
        let run = || -> Result<(), String> {
            let seen = peek_path(f);
            if seen != *path && seen.exists() {
                std::fs::copy(&seen, &part).map_err(disk)?;
            } else {
                let mut out = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&part).map_err(disk)?);
                let (mut done, mut last, mut problem) = (0u64, Instant::now(), None);
                let r = self.http.stream(&f.url, &mut |len, b| {
                    if let Err(e) = out.write_all(b) {
                        problem = Some(e);
                        return false;
                    }
                    done += b.len() as u64;
                    if last.elapsed() > Duration::from_millis(200) {
                        last = Instant::now();
                        told(done, len.unwrap_or(f.bytes).max(done));
                    }
                    !stop.load(Ordering::Relaxed) && done < 4 << 30
                });
                if let Some(e) = problem {
                    return Err(disk(e));
                }
                r.map_err(|e| e.text())?;
                out.into_inner().map_err(|e| disk(e.into_error()))?;
            }
            std::fs::rename(&part, path).map_err(disk)
        };
        let r = run();
        if r.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        r
    }

    fn download(&self, hit: Hit, f: FileOpt, dir: PathBuf, stop: Arc<AtomicBool>) {
        let path = dir.join(hit.file_name(&f));
        let result = self.fetch(&f, &path, &stop, &|done, total| self.send(Event::Progress { id: hit.id.clone(), done, total })).map(|_| path);
        if let Ok(p) = &result {
            log!("lastet ned {}", p.display());
        }
        self.send(Event::Saved { hit: Box::new(hit), result });
    }

    fn look(&self, id: String, f: FileOpt, stop: Arc<AtomicBool>) {
        let path = peek_path(&f);
        let result = self.fetch(&f, &path, &stop, &|done, total| self.send(Event::PeekProgress { id: id.clone(), done, total })).map(|_| path);
        if !stop.load(Ordering::Relaxed) {
            self.send(Event::Peek { id, result });
        }
    }
}

/// Avspilleren kjenner filtypen på endelsen, så den må være med.
fn peek_path(f: &FileOpt) -> PathBuf {
    let ext = if f.url.contains(".mp4") { "mp4" } else if f.url.contains(".png") { "png" } else { "jpg" };
    cached(&f.url, ext)
}

/// Kaster det eldste når hurtiglageret blir for stort.
fn prune() {
    let Ok(dir) = std::fs::read_dir(cache_dir()) else { return };
    let mut files: Vec<_> = dir.flatten().filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).and_then(|m| Some((m.modified().ok()?, m.len(), e.path())))).collect();
    let mut sum: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if sum <= CACHE_LIMIT {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            sum -= len;
        }
    }
}

impl Net {
    pub fn start(notify: HWND, msg: u32) -> windows::core::Result<Net> {
        let shared = Arc::new(Shared {
            http: Http::new()?,
            queue: Default::default(),
            wake: Condvar::new(),
            events: Default::default(),
            pages: Default::default(),
            recent: Default::default(),
            round: Mutex::new(0),
            notify: notify.0 as isize,
            msg,
        });
        let _ = std::fs::create_dir_all(cache_dir());
        for _ in 0..8 {
            let s = shared.clone();
            std::thread::spawn(move || s.work());
        }
        std::thread::spawn(prune);
        Ok(Net { shared, downloads: HashMap::new(), peek: None })
    }

    pub fn events(&self) -> Vec<Event> {
        std::mem::take(&mut *self.shared.events.lock().unwrap())
    }

    /// Svaret hvis det allerede er lagret. Raskt nok til å kalles for hvert tastetrykk.
    pub fn stored(&self, q: &Query) -> Option<Page> {
        self.shared.stored(q)
    }

    pub fn search(&self, query: Query, key: &str) {
        let round = {
            let mut r = self.shared.round.lock().unwrap();
            if query.page == 1 {
                *r += 1;
            }
            *r
        };
        let mut q = self.shared.queue.lock().unwrap();
        if query.page == 1 {
            // Nytt søk: glem miniatyrene fra det forrige.
            for u in std::mem::take(&mut q.thumbs) {
                q.wanted.remove(&u);
            }
            q.urgent.retain(|j| !matches!(j, Job::Search { .. }));
        }
        q.urgent.push_back(Job::Search { query, key: key.into(), round });
        self.shared.wake.notify_one();
    }

    pub fn thumb(&self, url: &str) {
        let mut q = self.shared.queue.lock().unwrap();
        if q.wanted.insert(url.to_string()) {
            q.thumbs.push(url.to_string());
            self.shared.wake.notify_one();
        }
    }

    pub fn check(&self, key: &str) {
        self.shared.queue.lock().unwrap().urgent.push_front(Job::Check(key.into()));
        self.shared.wake.notify_one();
    }

    pub fn download(&mut self, hit: &Hit, f: &FileOpt, dir: PathBuf) {
        let stop = Arc::new(AtomicBool::new(false));
        self.downloads.insert(hit.id.clone(), stop.clone());
        let (s, h, f) = (self.shared.clone(), hit.clone(), f.clone());
        std::thread::spawn(move || s.download(h, f, dir, stop));
    }

    /// Henter en forhåndsvisning. Den forrige avbrytes hvis den fortsatt er på vei.
    pub fn look(&mut self, hit: &Hit) {
        self.stop_looking();
        let stop = Arc::new(AtomicBool::new(false));
        self.peek = Some(stop.clone());
        let (s, id, f) = (self.shared.clone(), hit.id.clone(), hit.peek().clone());
        std::thread::spawn(move || s.look(id, f, stop));
    }

    pub fn stop_looking(&mut self) {
        if let Some(s) = self.peek.take() {
            s.store(true, Ordering::Relaxed);
        }
    }

    pub fn cancel(&self, id: &str) {
        if let Some(s) = self.downloads.get(id) {
            s.store(true, Ordering::Relaxed);
        }
    }

    pub fn finished(&mut self, id: &str) {
        self.downloads.remove(id);
    }

    pub fn busy(&self) -> bool {
        !self.downloads.is_empty()
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().quit = true;
        self.shared.wake.notify_all();
        self.stop_looking();
        for s in self.downloads.values() {
            s.store(true, Ordering::Relaxed);
        }
    }
}
