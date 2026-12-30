//! Klipp fra YouTube: finner videoen bak en lenke, lager en lett forhåndsvisning, og henter
//! akkurat den delen brukeren har valgt. Alt skjer i egne tråder; vinduet leser bare [`State`].

mod lookup;
mod remote;
mod run;
pub mod tools;
mod zip;

pub use lookup::{clock, parse_link, watch_url, Info, Link};

use crate::config::Item;
use crate::http::Http;
use crate::still::{decode, Pixels};
use crate::{log, sys, t};
use lookup::{explain, file_name, Codec, Stream};
use remote::{Proxy, Remote, Served};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex, OnceLock};
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};
use tools::Fetcher;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Bilder på hver linje i filmstripen
pub const STRIP_COLS: u32 = 20;
/// Størrelsen på hvert av dem
pub const TILE: (u32, u32) = (128, 72);

#[derive(Clone, PartialEq)]
pub enum Tools {
    Missing,
    /// (hentet, i alt)
    Fetching(u64, u64),
    Failed(String),
    Ready,
}

/// Videoen som ligger klar til å klippes
pub struct Loaded {
    pub info: Info,
    /// Den lette utgaven
    pub path: String,
    /// Så langt den rekker, i sekunder
    pub reach: f64,
    pub start: Option<f64>,
}

/// Små bilder fra hele videoen, og hvor mange de er
pub type Strip = Arc<(Pixels, u32)>;

pub enum Stage {
    Empty,
    /// Leter fram videoen. Tittelen kommer når den er kjent.
    Looking { title: String, part: f32 },
    Ready(Arc<Loaded>),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Step {
    /// Ingenting å måle ennå
    Starting,
    Fetching,
    Cutting,
}

pub struct Work {
    pub part: f32,
    pub step: Step,
}

/// Koderen på skjermkortet, når vi vet om den finnes
#[derive(Clone, Copy)]
enum Card {
    Unknown,
    Known(Option<&'static str>),
}

/// Så lenge kan ffmpeg stå helt stille før vi gir opp: med skjermkortet, og ellers
const PATIENCE: (u64, u64) = (10, 40);
/// Så lenge husker vi svaret fra YouTube. Adressene varer i seks timer.
const FRESH: Duration = Duration::from_secs(4 * 3600);

pub struct State {
    pub tools: Tools,
    /// Videoen lenken peker på
    pub id: String,
    pub stage: Stage,
    pub poster: Option<Pixels>,
    /// Kommer litt etter at videoen er klar
    pub strip: Option<Strip>,
    pub work: Option<Work>,
    pub problem: Option<String>,
    /// Ferdige klipp, med skjermen de var ment for
    done: Vec<(Item, String, bool)>,
}

/// Det brukeren har valgt
pub struct Choice {
    pub from: f64,
    pub to: f64,
    pub quality: u32,
    pub monitor: String,
    pub only: bool,
}

struct Shared {
    http: Arc<Http>,
    proxy: OnceLock<Option<Arc<Proxy>>>,
    card: Mutex<Card>,
    known: Mutex<HashMap<String, (Instant, Info)>>,
    /// Er vinduet lukket?
    gone: AtomicBool,
    state: Mutex<State>,
    /// Er vinduet varslet, men har ikke lest ennå?
    told: AtomicBool,
    notify: isize,
    msg: u32,
}

pub struct Clipper {
    shared: Arc<Shared>,
    looking: Arc<AtomicBool>,
    working: Arc<AtomicBool>,
    fetching: Arc<AtomicBool>,
}

/// Fjerner uferdige filer uansett hvordan vi slutter.
struct Scrap(PathBuf);

impl Drop for Scrap {
    fn drop(&mut self) {
        let _ = if self.0.is_dir() { std::fs::remove_dir_all(&self.0) } else { std::fs::remove_file(&self.0) };
    }
}

/// Har maskinen en IPv6-adresse som ikke fører noe sted? Nettlesere og Motiv selv merker det og
/// går videre, men yt-dlp venter til tiden er ute, for hver eneste forespørsel.
fn old_net_only() -> bool {
    static KNOWN: OnceLock<bool> = OnceLock::new();
    *KNOWN.get_or_init(|| {
        use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
        let all: Vec<SocketAddr> = ("www.youtube.com", 443).to_socket_addrs().into_iter().flatten().collect();
        let reach = |six: bool| all.iter().find(|a| a.is_ipv6() == six).map(|a| TcpStream::connect_timeout(a, Duration::from_millis(1500)).is_ok());
        let dead = reach(true) == Some(false) && reach(false) == Some(true);
        if dead {
            log!("IPv6 svarer ikke, bruker IPv4 mot YouTube");
        }
        dead
    })
}

/// Der ffmpeg henter bildene fra
struct Input {
    url: String,
    /// Holder adressen i live
    _served: Option<Served>,
}

impl Shared {
    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.lock().unwrap());
        if !self.told.swap(true, AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.notify as _)), self.msg, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn fetcher<'a>(&'a self, stop: &'a AtomicBool, told: &'a (dyn Fn(u64, u64) + Sync)) -> Fetcher<'a> {
        Fetcher { http: &self.http, stop, told }
    }

    fn install(&self, stop: &AtomicBool) {
        let last = Mutex::new(Instant::now());
        let told = |done: u64, total: u64| {
            let mut l = last.lock().unwrap();
            if done == 0 || l.elapsed().as_millis() > 100 {
                *l = Instant::now();
                self.change(|s| s.tools = Tools::Fetching(done, total));
            }
        };
        let r = self.fetcher(stop, &told).all();
        let tools = match r {
            Ok(()) => Tools::Ready,
            Err(e) if e.is_empty() => Tools::Missing,
            Err(e) => Tools::Failed(e),
        };
        let ready = tools == Tools::Ready;
        self.change(|s| s.tools = tools);
        if ready {
            self.warm();
        }
    }

    /// Argumentene alle kall til yt-dlp har felles
    fn ytdlp(&self) -> Result<std::process::Command, String> {
        let exe = tools::ytdlp().ok_or_else(|| t!("Verktøyene mangler. Hent dem på nytt under System.", "The tools are missing.").to_string())?;
        let mut c = run::command(exe, false);
        c.args(["--ignore-config", "--no-playlist", "--no-update", "--encoding", "utf-8", "--socket-timeout", "10"]);
        if old_net_only() {
            c.arg("--force-ipv4");
        }
        c.arg("--cache-dir");
        c.arg(tools::dir().join("cache"));
        c.arg("--js-runtimes").arg(format!("deno:{}", tools::deno().display()));
        Ok(c)
    }

    /// Spør YouTube om videoen. None når brukeren har gått videre til en annen.
    fn ask(&self, id: &str, stop: &AtomicBool) -> Result<Option<Info>, String> {
        let once = || -> Result<Option<Info>, lookup::Problem> {
            let t = Instant::now();
            let mut c = self.ytdlp().map_err(|e| lookup::Problem { text: e, outdated: false })?;
            // -v forteller hvilket steg den er på. Det havner i loggen når det går tregt.
            c.args(["-v", "-J", "--extractor-args", "youtube:skip=translated_subs", "--", &watch_url(id)]);
            let mut json = String::new();
            let r = run::run(c, stop, |l| {
                json += l.unwrap_or_default();
                t.elapsed().as_secs() < 120
            }).map_err(|e| lookup::Problem { text: t!("Fikk ikke startet yt-dlp: {e}", "Couldn't start yt-dlp: {e}",), outdated: false })?;
            let Some(r) = r else { return Ok(None) };
            log!("yt-dlp svarte etter {:.1} s", t.elapsed().as_secs_f32());
            if r.stuck {
                return Err(t!("YouTube svarte ikke. Prøv igjen om litt.", "YouTube didn't answer. Try again in a while.").into());
            }
            if matches!(json.trim(), "" | "null") { Err(explain(&r.errors)) } else { lookup::parse(&json).map(Some) }
        };
        if let Some((_, i)) = self.known.lock().unwrap().get(id).filter(|k| k.0.elapsed() < FRESH) {
            return Ok(Some(i.clone()));
        }
        let r = match once() {
            // Kanskje har YouTube endret noe som en nyere utgave kan.
            Err(e) if e.outdated && self.fetcher(stop, &|_, _| {}).refresh() => once().map_err(|e| e.text),
            r => r.map_err(|e| e.text),
        };
        if let Ok(Some(i)) = &r {
            self.known.lock().unwrap().insert(id.into(), (Instant::now(), i.clone()));
        }
        r
    }

    fn input(&self, s: &Stream) -> Option<Input> {
        let proxy = self.proxy.get_or_init(|| Proxy::start().map_err(|e| log!("får ikke lyttet lokalt: {e}")).ok()).as_ref()?;
        if s.pieces {
            return None;
        }
        // Høyst et halvt minutt, i tilfelle klokken på maskinen går feil.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        let left = s.opens - now;
        let ready = if left >= 0.0 {
            Instant::now() + Duration::from_secs_f64(left.min(30.0))
        } else {
            Instant::now().checked_sub(Duration::from_secs_f64(-left.max(-60.0))).unwrap_or_else(Instant::now)
        };
        let served = proxy.serve(Remote::from(&self.http, &s.url, &s.headers, ready));
        Some(Input { url: served.url.clone(), _served: Some(served) })
    }

    /// Når YouTube ikke slipper oss til direkte. yt-dlp har flere måter å få det til på.
    fn through_ytdlp(&self, id: &str, s: &Stream, dir: &Path, stop: &AtomicBool, told: &dyn Fn(f32)) -> Result<Option<Input>, String> {
        log!("prøver via yt-dlp");
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut c = self.ytdlp()?;
        c.arg("--ffmpeg-location").arg(tools::ffmpeg());
        c.args(["-N", "4", "--newline", "--no-part", "--no-mtime", "--progress-template", "download:MOTIV %(progress._percent_str)s"]);
        c.args(["-f", &format!("{}/bestvideo[height<={}]/best[height<={}]", s.format, s.h, s.h)]);
        c.arg("-o").arg(dir.join("v.%(ext)s")).args(["--", &watch_url(id)]);
        let r = run::run(c, stop, |l| {
            if let Some(p) = l.unwrap_or_default().strip_prefix("MOTIV").and_then(|x| x.trim().trim_end_matches('%').parse::<f32>().ok()) {
                told(p / 100.0);
            }
            true
        });
        let Some(r) = r.map_err(|e| e.to_string())? else { return Ok(None) };
        let file = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.file_stem().is_some_and(|s| s == "v"));
        match file {
            Some(f) if r.ok => Ok(Some(Input { url: f.display().to_string(), _served: None })),
            _ => Err(t!("YouTube avviste nedlastingen. Prøv igjen om litt, eller velg en lavere oppløsning.", "YouTube refused the download. Try again in a while, or choose a lower resolution.").into()),
        }
    }

    /// Prøver `f` på strømmen direkte, og så via yt-dlp. None når det ble avbrutt.
    fn either(&self, id: &str, s: &Stream, stop: &AtomicBool, told: &dyn Fn(f32), f: &dyn Fn(&Input) -> Result<bool, String>) -> Result<Option<()>, String> {
        if let Some(i) = self.input(s) {
            match f(&i) {
                Ok(true) => return Ok(Some(())),
                Ok(false) => return Ok(None),
                // Er det ikke nettet som er problemet, hjelper det ikke å prøve en annen vei.
                Err(e) if i._served.as_ref().is_some_and(|s| s.remote.error().is_none() && s.remote.fetched.load(Relaxed) > 0) => return Err(e),
                Err(e) => log!("direkte henting gikk ikke: {e}"),
            }
        }
        let dir = Scrap(sys::cache_dir().join(format!("yt-{id}-{}", std::process::id())));
        let Some(i) = self.through_ytdlp(id, s, &dir.0, stop, told)? else { return Ok(None) };
        f(&i).map(|done| done.then_some(()))
    }

    /// Kjører ffmpeg og følger med på hvor langt den er kommet. Gir false når den ble avbrutt.
    fn ffmpeg(&self, args: &[String], from: Option<&Input>, out: &Path, secs: f64, stop: &AtomicBool, told: &dyn Fn(f32)) -> Result<bool, String> {
        // Bare prosessoren må dele med det du ellers gjør.
        let has = |x: &str| args.iter().any(|a| a == x);
        let card = args.iter().any(|a| a.starts_with("h264_"));
        let mut c = run::command(tools::ffmpeg(), !card && !has("copy"));
        c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-nostats", "-progress", "pipe:1"]).args(args).arg(out);
        // Det som beveger seg: bildene ut, og bytene inn.
        let (mut at, mut seen, mut moved) = (0.0, 0, Instant::now());
        let patience = Duration::from_secs(if card { PATIENCE.0 } else { PATIENCE.1 });
        let r = run::run(c, stop, |l| {
            if let Some(us) = l.unwrap_or_default().strip_prefix("out_time_us=").and_then(|x| x.parse::<f64>().ok()).filter(|us| *us > at) {
                (at, moved) = (us, Instant::now());
                told((us / 1e6 / secs).clamp(0.0, 1.0) as f32);
            }
            let n = from.and_then(|i| i._served.as_ref()).map_or(0, |s| s.remote.pulse.load(Relaxed));
            if n != seen {
                (seen, moved) = (n, Instant::now());
            }
            moved.elapsed() < patience
        });
        let Some(r) = r.map_err(|e| t!("Fikk ikke startet ffmpeg: {e}", "Couldn't start ffmpeg: {e}",))? else { return Ok(false) };
        let cut_short = ["Server returned", "Input/output error", "Connection", "partial file", "Invalid data found"].iter().any(|x| r.errors.contains(x));
        if r.ok && !cut_short && std::fs::metadata(out).is_ok_and(|m| m.len() > 0) {
            return Ok(true);
        }
        if r.errors.contains("No space left") {
            return Err(t!("Disken er full.", "The disk is full.").into());
        }
        if r.stuck {
            log!("ffmpeg sto stille i {} s ved {:.1} s", patience.as_secs(), at / 1e6);
            return Err(t!("Klippingen sto stille. Prøv igjen, eller velg en lavere oppløsning.", "The clipping got stuck. Try again, or choose a lower resolution.").into());
        }
        let why: String = r.errors.lines().last().unwrap_or("").chars().take(140).collect();
        Err(t!("Klippingen stoppet. {why}", "The clipping stopped. {why}",).trim().to_string())
    }

    fn poster(&self, id: &str, stop: &AtomicBool) {
        #[allow(unused_mut)]
        let mut url = format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg");
        #[cfg(feature = "selftest")]
        if let Ok(m) = std::env::var("MOTIV_MIRROR") {
            url = format!("{m}/vi/{id}/hqdefault.jpg");
        }
        let picture = self.http.get(&url, 4 << 20).ok().and_then(|d| decode(&d, (1280, 720)).ok());
        if !stop.load(Relaxed) && picture.is_some() {
            self.change(|s| s.poster = picture);
        }
    }

    fn look(&self, link: &Link, stop: &AtomicBool) -> Result<Option<Loaded>, String> {
        let id = &link.id;
        let Some(info) = self.ask(id, stop)? else { return Ok(None) };
        let s = info.preview().ok_or_else(|| t!("Fant ingen video å vise.", "Found no video to show.").to_string())?.clone();
        log!("youtube {id}: {:.0} s, {:?}, viser {} ({}p)", info.secs, info.qualities(), s.format, s.quality());
        let show = |p: f32| {
            if !stop.load(Relaxed) {
                self.change(|st| st.stage = Stage::Looking { title: info.title.clone(), part: p });
            }
        };
        show(0.0);
        std::fs::create_dir_all(sys::cache_dir()).map_err(|e| e.to_string())?;
        let (reach, path) = (info.reach(), sys::cache_dir().join(format!("yt-{id}-{}.mp4", s.quality())));
        if !path.is_file() {
            let part = Scrap(path.with_extension("del"));
            let got = self.either(id, &s, stop, &|p| show(p * 0.9), &|i| {
                let mut a: Vec<String> = ["-i", &i.url, "-map", "0:v:0", "-an"].map(String::from).into();
                if reach < info.secs {
                    a.extend(["-t".into(), format!("{reach}")]);
                }
                if s.codec == Codec::H264 {
                    a.extend(["-c", "copy"].map(String::from));
                } else {
                    a.extend(["-vf", "scale=-2:'min(480,ih)'", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "24", "-pix_fmt", "yuv420p"].map(String::from));
                }
                a.extend(["-f", "mp4"].map(String::from));
                self.ffmpeg(&a, Some(i), &part.0, reach, stop, &|p| show(p * 0.95))
            })?;
            if got.is_none() {
                return Ok(None);
            }
            std::fs::rename(&part.0, &path).map_err(|e| e.to_string())?;
        }
        Ok(Some(Loaded { path: path.display().to_string(), reach, start: link.start, info }))
    }

    /// Små bilder fra hele videoen, side om side.
    fn strip(&self, video: &Path, secs: f64, stop: &AtomicBool) -> Option<(Pixels, u32)> {
        let rows = (secs * 2.0 / STRIP_COLS as f64).ceil().clamp(1.0, 12.0) as u32;
        let tiles = rows * STRIP_COLS;
        let out = Scrap(video.with_extension("jpg"));
        let mut a: Vec<String> = vec![];
        // I lange videoer holder det med nøkkelbildene, så går det på et øyeblikk.
        if secs > 240.0 {
            a.extend(["-skip_frame", "nokey"].map(String::from));
        }
        let (w, h) = TILE;
        a.extend(["-i".into(), video.display().to_string(), "-frames:v".into(), "1".into(), "-q:v".into(), "4".into()]);
        a.extend(["-vf".into(), format!("fps={tiles}/{secs:.3}:start_time=0,tpad=stop={tiles}:stop_mode=clone,scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},tile={STRIP_COLS}x{rows}")]);
        self.ffmpeg(&a, None, &out.0, secs, stop, &|_| {}).map_err(|e| log!("filmstripe: {e}")).ok()?.then_some(())?;
        decode(&std::fs::read(&out.0).ok()?, (STRIP_COLS * w, rows * h)).ok().map(|p| (p, tiles))
    }

    /// Kjører et verktøy bare for å se at det virker, i høyst 15 sekunder.
    fn attempt(&self, what: &str, exe: &Path, args: &[&str]) -> bool {
        let t = Instant::now();
        let mut c = run::command(exe, false);
        c.args(args);
        let ok = run::run(c, &self.gone, |_| t.elapsed().as_secs() < 15).is_ok_and(|r| r.is_some_and(|r| r.ok));
        log!("prøvde {what}: {} på {:.1} s", if ok { "virker" } else { "virker ikke" }, t.elapsed().as_secs_f32());
        ok
    }

    /// Starter hvert verktøy én gang før det haster. Den første starten er den tregeste, siden
    /// Windows vil se gjennom filene, og slik vet vi også om skjermkortet kan kode video.
    fn warm(&self) {
        let _hurry = sys::hurry();
        std::thread::scope(|sc| {
            sc.spawn(old_net_only);
            sc.spawn(|| tools::ytdlp().map(|e| self.attempt("yt-dlp", &e, &["--ignore-config", "--version"])));
            sc.spawn(|| self.attempt("deno", &tools::deno(), &["--version"]));
            sc.spawn(|| {
                if matches!(*self.card.lock().unwrap(), Card::Known(_)) {
                    return;
                }
                let hit = ["h264_nvenc", "h264_amf", "h264_qsv"].into_iter().find(|e| {
                    self.attempt(e, &tools::ffmpeg(), &["-hide_banner", "-loglevel", "error", "-nostdin", "-f", "lavfi", "-i", "color=s=640x360:r=30:d=0.3", "-pix_fmt", "nv12", "-c:v", e, "-f", "null", "-"])
                });
                *self.card.lock().unwrap() = Card::Known(hit);
            });
        });
    }

    /// Henter og klipper. None når det ble avbrutt.
    fn cut(&self, l: &Loaded, c: &Choice, stop: &AtomicBool) -> Result<Option<PathBuf>, String> {
        let s = l.info.pick(c.quality).ok_or_else(|| t!("Den oppløsningen finnes ikke lenger.", "That resolution is no longer available.").to_string())?;
        let whole = c.from <= 0.0 && c.to >= l.info.secs - 0.01;
        let secs = c.to - c.from;
        let dir = sys::library_dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let part = Scrap(dir.join(format!("yt-{}-{}.part", l.info.id, std::process::id())));
        let base = |i: &Input| {
            let mut a: Vec<String> = vec![];
            if !whole {
                // Et halvt bilde før treffer akkurat det bildet som begynner der.
                a.extend(["-ss".into(), format!("{:.6}", (c.from - 0.5 / s.fps).max(0.0))]);
            }
            a.extend(["-i", &i.url, "-map", "0:v:0", "-an"].map(String::from));
            a
        };
        let finish = |a: &mut Vec<String>| {
            if !whole {
                a.extend(["-t".into(), format!("{:.6}", secs - 0.25 / s.fps)]);
            }
            a.extend(["-map_metadata", "-1", "-movflags", "+faststart", "-f", "mp4"].map(String::from));
        };
        let told = |p: f32| self.change(|st| st.work = Some(Work { part: p, step: Step::Cutting }));
        let encode = |i: &Input, with: &str| {
            let mut a = base(i);
            a.extend(["-vf", "setpts=PTS-STARTPTS", "-fps_mode", "passthrough", "-g", "60", "-c:v", with].map(String::from));
            a.extend(
                match with {
                    "h264_nvenc" => &["-pix_fmt", "nv12", "-preset", "p5", "-rc", "vbr", "-cq", "20", "-b:v", "0"][..],
                    "h264_amf" => &["-pix_fmt", "nv12", "-quality", "balanced", "-rc", "cqp", "-qp_i", "19", "-qp_p", "21"][..],
                    "h264_qsv" => &["-pix_fmt", "nv12", "-preset", "medium", "-global_quality", "20"][..],
                    _ => &["-pix_fmt", "yuv420p", "-preset", "veryfast", "-crf", "18"][..],
                }
                .iter()
                .map(|s| s.to_string()),
            );
            finish(&mut a);
            self.ffmpeg(&a, Some(i), &part.0, secs, stop, &told)
        };
        let waiting = |p: f32| self.change(|st| st.work = Some(Work { part: p, step: Step::Fetching }));
        let got = self.either(&l.info.id, s, stop, &waiting, &|i| {
            if whole && s.codec == Codec::H264 {
                let mut a = base(i);
                a.extend(["-c", "copy"].map(String::from));
                finish(&mut a);
                return self.ffmpeg(&a, Some(i), &part.0, secs, stop, &told);
            }
            // Korte klipp går fort nok uten skjermkortet, som gir litt grovere bilde.
            if secs > 45.0 || s.quality() > 1080 {
                // Er den ikke prøvd ferdig, venter vi ikke på den.
                let card = *self.card.lock().unwrap();
                if let Card::Known(Some(hw)) = card {
                    match encode(i, hw) {
                        Ok(done) => return Ok(done),
                        Err(e) => {
                            log!("{hw} gikk ikke, bruker prosessoren: {e}");
                            *self.card.lock().unwrap() = Card::Known(None);
                        }
                    }
                }
            }
            encode(i, "libx264")
        })?;
        if got.is_none() || stop.load(Relaxed) {
            return Ok(None);
        }
        log!("  {}p, {:?}, {:.1} s av videoen", s.quality(), s.codec, secs);
        let name = file_name(&l.info, c.from, c.to);
        let out = (1..).map(|n| dir.join(if n == 1 { format!("{name}.mp4") } else { format!("{name} {n}.mp4") })).find(|p| !p.exists()).unwrap();
        std::fs::rename(&part.0, &out).map_err(|e| t!("Kan ikke lagre filen ({e}).", "Can't save the file ({e}).",))?;
        Ok(Some(out))
    }
}

impl Clipper {
    pub fn start(notify: HWND, msg: u32) -> windows::core::Result<Clipper> {
        let shared = Arc::new(Shared {
            http: Arc::new(Http::new()?),
            proxy: OnceLock::new(),
            card: Mutex::new(Card::Unknown),
            known: Default::default(),
            gone: AtomicBool::new(false),
            state: Mutex::new(State {
                tools: if tools::ready() { Tools::Ready } else { Tools::Missing },
                id: String::new(), stage: Stage::Empty, poster: None, strip: None, work: None, problem: None, done: vec![],
            }),
            told: AtomicBool::new(false),
            notify: notify.0 as isize,
            msg,
        });
        if tools::ready() {
            let s = shared.clone();
            std::thread::spawn(move || {
                s.warm();
                let old = tools::ytdlp();
                s.fetcher(&AtomicBool::new(false), &|_, _| {}).daily();
                if let Some(new) = tools::ytdlp().filter(|n| old.as_ref() != Some(n)) {
                    s.attempt("ny yt-dlp", &new, &["--ignore-config", "--version"]);
                }
            });
        }
        Ok(Clipper { shared, looking: Default::default(), working: Default::default(), fetching: Default::default() })
    }

    /// Slik det står til nå. Kalles når vinduet tegnes.
    pub fn read<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.shared.told.store(false, Release);
        f(&mut self.shared.state.lock().unwrap())
    }

    pub fn install(&mut self) {
        self.fetching = Default::default();
        let (s, stop) = (self.shared.clone(), self.fetching.clone());
        self.read(|s| s.tools = Tools::Fetching(0, 0));
        std::thread::spawn(move || s.install(&stop));
    }

    pub fn open(&mut self, link: Link) {
        self.looking.store(true, Relaxed);
        self.looking = Default::default();
        self.read(|s| {
            (s.id, s.poster, s.strip, s.problem) = (link.id.clone(), None, None, None);
            s.stage = Stage::Looking { title: String::new(), part: 0.0 };
        });
        let (s, stop) = (self.shared.clone(), self.looking.clone());
        std::thread::spawn(move || {
            let _hurry = sys::hurry();
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            std::thread::scope(|sc| {
                sc.spawn(|| {
                    unsafe {
                        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                    }
                    s.poster(&link.id, &stop)
                });
                let r = s.look(&link, &stop);
                if stop.load(Relaxed) {
                    return;
                }
                let mut film = None;
                let stage = match r {
                    Ok(Some(l)) => {
                        film = Some((l.path.clone(), l.reach));
                        Stage::Ready(Arc::new(l))
                    }
                    Ok(None) => return,
                    Err(e) => {
                        log!("youtube {}: {e}", link.id);
                        Stage::Failed(e)
                    }
                };
                s.change(|st| st.stage = stage);
                if let Some(f) = film.and_then(|(p, d)| s.strip(Path::new(&p), d, &stop)).filter(|_| !stop.load(Relaxed)) {
                    s.change(|st| st.strip = Some(Arc::new(f)));
                }
            });
        });
    }

    /// Glemmer videoen.
    pub fn close(&mut self) {
        self.looking.store(true, Relaxed);
        self.read(|s| (s.id, s.stage, s.poster, s.strip, s.problem) = (String::new(), Stage::Empty, None, None, None));
    }

    pub fn cut(&mut self, l: Arc<Loaded>, c: Choice) {
        self.working = Default::default();
        self.read(|s| (s.work, s.problem) = (Some(Work { part: 0.0, step: Step::Starting }), None));
        let (s, stop) = (self.shared.clone(), self.working.clone());
        std::thread::spawn(move || {
            let _hurry = sys::hurry();
            let t = Instant::now();
            log!("klipper {:.1}-{:.1} s i {}p", c.from, c.to, c.quality);
            let r = s.cut(&l, &c, &stop);
            s.change(|st| {
                st.work = None;
                match r {
                    Ok(Some(p)) => {
                        log!("klippet på {:.1} s: {}", t.elapsed().as_secs_f32(), p.display());
                        let credit = t!("{} på YouTube", "{} on YouTube", l.info.channel);
                        st.done.push((Item { path: p.display().to_string(), credit, link: watch_url(&l.info.id), ..Item::default() }, c.monitor, c.only));
                    }
                    Ok(None) => log!("avbrutt etter {:.1} s", t.elapsed().as_secs_f32()),
                    Err(e) => {
                        log!("klippingen feilet: {e}");
                        st.problem = Some(e);
                    }
                }
            });
        });
    }

    pub fn cancel(&self) {
        self.working.store(true, Relaxed);
        self.fetching.store(true, Relaxed);
    }

    pub fn finished(&self) -> Vec<(Item, String, bool)> {
        self.read(|s| std::mem::take(&mut s.done))
    }

    /// Må den få bli ferdig selv om vinduet lukkes?
    pub fn busy(&self) -> bool {
        self.read(|s| s.work.is_some() || matches!(s.tools, Tools::Fetching(..)) || !s.done.is_empty())
    }
}

impl Drop for Clipper {
    fn drop(&mut self) {
        self.looking.store(true, Relaxed);
        self.shared.gone.store(true, Relaxed);
        self.cancel();
        if let Some(Some(p)) = self.shared.proxy.get() {
            p.stop();
        }
    }
}
