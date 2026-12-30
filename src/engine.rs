//! Avspillingsmotoren: én tråd og én GPU-enhet for alle skjermer. Vises samme
//! fil på flere skjermer, dekodes den bare én gang. Mellom bildene sover tråden.

use crate::color::{combine, IDENTITY};
use crate::config::Look;
use crate::geometry::{place, render_scale, Rect};
use crate::flow::Flow;
use crate::gifs::Gif;
use crate::gpu::{device_lost, Constants, Gpu, Views};
use crate::log;
use crate::pace::{every, Beat};
use crate::scenes;
use crate::seam::Seam;
use crate::sky::Sky;
use crate::t;
use crate::video::{explain, Step, Video};
use crate::weather::Air;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11RenderTargetView;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Hvor lenge en bakgrunn må ha stått stille før minnet frigjøres.
const RELEASE_AFTER: Duration = Duration::from_secs(12);
/// Overgangen når en bakgrunn byttes
const FADE: Duration = Duration::from_millis(900);

/// Utsnittet som velges når en video klippes, i filens egen tid (100 ns).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Trim {
    pub from: i64,
    pub to: i64,
    /// Bildet som skal vises når `turn` endrer seg
    pub at: i64,
    pub turn: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct OutSpec {
    pub hwnd: isize,
    /// Skjermens plass på skrivebordet
    pub rect: Rect,
    /// Flaten bildet fordeles over (lik `rect` når det ikke strekkes over flere)
    pub canvas: Rect,
    pub path: String,
    pub look: Look,
    pub active: bool,
    /// Skjermens oppdateringer per sekund
    pub hz: u32,
    /// Skal været vises her?
    pub sky: bool,
    pub trim: Option<Trim>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Scene {
    pub outs: Vec<OutSpec>,
    pub fps_cap: u32,
    pub scale: f32,
    pub gif_cache_mb: u32,
    pub release: bool,
    /// Ton over når bakgrunnen byttes
    pub fades: bool,
    pub air: Air,
    pub legacy: bool,
    /// Statusteksten skrives på dette språket
    pub english: bool,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Info {
    pub path: String,
    pub text: String,
    pub error: bool,
}

#[derive(Default)]
struct Shared {
    scene: Option<Scene>,
    redraw: bool,
    quit: bool,
}

pub struct Engine {
    shared: Arc<Mutex<Shared>>,
    info: Arc<Mutex<Vec<Info>>>,
    /// Hvor i videoen klippingen er
    place: Arc<AtomicI64>,
    wake: isize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    /// `notify` får `msg_info` når status endres og `msg_ready` (wparam = vindu)
    /// når et vindu har fått sitt første bilde.
    pub fn start(notify: HWND, msg_info: u32, msg_ready: u32) -> windows::core::Result<Engine> {
        let wake = unsafe { CreateEventW(None, false, false, None)? }.0 as isize;
        let shared = Arc::new(Mutex::new(Shared::default()));
        let info = Arc::new(Mutex::new(Vec::new()));
        let place = Arc::new(AtomicI64::new(0));
        let (s, i, n, pl) = (shared.clone(), info.clone(), notify.0 as isize, place.clone());
        let thread = std::thread::Builder::new().name("avspilling".into()).spawn(move || {
            Worker { place: pl, sky: Sky::default(), dropped: false, shared: s, info: i, notify: n, msg_info, msg_ready, gpu: None, gpu_retry: None, scene: Scene::default(), outs: Vec::new(), players: Vec::new(), beat: Beat::new() }
                .run(wake)
        });
        Ok(Engine { shared, info, place, wake, thread: thread.ok() })
    }

    fn signal(&self, f: impl FnOnce(&mut Shared)) {
        f(&mut self.shared.lock().unwrap());
        unsafe {
            let _ = SetEvent(HANDLE(self.wake as _));
        }
    }

    pub fn set(&self, scene: Scene) {
        self.signal(|s| s.scene = Some(scene));
    }

    pub fn redraw(&self) {
        self.signal(|s| s.redraw = true);
    }

    pub fn info(&self) -> Vec<Info> {
        self.info.lock().unwrap().clone()
    }

    pub fn place(&self) -> i64 {
        self.place.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.signal(|s| s.quit = true);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

enum Source {
    Video(Video),
    Gif(Gif),
    Motif(scenes::Scene),
    Still { views: Views, w: u32, h: u32, given: bool },
}

struct Player {
    path: String,
    src: Option<Source>,
    /// Prøv uten GPU-dekoding neste gang
    software: bool,
    error: Option<String>,
    /// Ferdig dekodet bilde som venter på tur
    pending: Option<i64>,
    is_static: bool,
    /// Et bilde ligger klart i teksturen
    has_image: bool,
    anchor: Option<(Instant, i64)>,
    speed: f32,
    last: i64,
    /// Neste tidspunkt det er lov å vise et bilde med begrenset bildefrekvens
    grid: i64,
    resume: i64,
    news: bool,
    active: bool,
    idle_since: Option<Instant>,
    tween: Option<Tween>,
    seam: Seam,
    /// Skjermkortet klarte det ikke; ikke prøv igjen
    no_tween: bool,
    trim: Option<Trim>,
}

/// Avspilling med utregnede mellombilder. Vi ligger da ett ekte bilde foran:
/// `from` er vist, og `Player::pending` er det vi beveger oss mot.
struct Tween {
    flow: Flow,
    from: i64,
    /// Hvor langt på vei, 0..1
    phase: f32,
    /// Tidspunktet i filen som sist ble vist
    media: i64,
    at: Instant,
    hz: f64,
    n: u32,
}

struct Output {
    spec: OutSpec,
    swap: Option<IDXGISwapChain1>,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    dirty: bool,
    announced: bool,
    /// Bakgrunnen som er på vei ut
    fade: Option<Fade>,
    /// Når denne skjermen sist fikk et bilde, etter planen
    shown: Instant,
    /// Når flaten sist fikk et bilde, på ordentlig
    given: Instant,
    /// Feil på rad; et vindu som er borte skal ikke velte de andre
    failures: u32,
}

/// Forrige bakgrunn som et stillbilde. Tones bort når den nye har sitt første bilde.
struct Fade {
    from: Views,
    began: Option<Instant>,
}

impl Fade {
    /// Hvor mye som synes fortsatt, 1 til 0
    fn left(&self) -> f32 {
        let x = self.began.map_or(0.0, |t| t.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        1.0 - x * x * (3.0 - 2.0 * x)
    }
}

struct Worker {
    place: Arc<AtomicI64>,
    sky: Sky,
    /// En avspiller er fjernet, så det som sto om den må bort
    dropped: bool,
    shared: Arc<Mutex<Shared>>,
    info: Arc<Mutex<Vec<Info>>>,
    notify: isize,
    msg_info: u32,
    msg_ready: u32,
    gpu: Option<Gpu>,
    gpu_retry: Option<Instant>,
    scene: Scene,
    outs: Vec<Output>,
    players: Vec<Player>,
    beat: Beat,
}

fn extension(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_lowercase()
}

pub fn is_gif(path: &str) -> bool {
    extension(path) == "gif"
}

pub fn is_still(path: &str) -> bool {
    matches!(extension(path).as_str(), "png" | "jpg" | "jpeg" | "jfif" | "bmp" | "webp" | "tif" | "tiff" | "heic" | "avif")
}

pub fn is_video(path: &str) -> bool {
    matches!(extension(path).as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm" | "avi" | "wmv" | "mpg" | "mpeg" | "ts" | "3gp")
}

/// Flaten et motiv skal fylle: den største av skjermene som viser det.
fn motif_size(path: &str, scene: &Scene, gpu: &Gpu) -> (u32, u32) {
    let c = scene.outs.iter().filter(|o| o.path == path).map(|o| (o.canvas.w().max(1) as u32, o.canvas.h().max(1) as u32)).max_by_key(|c| c.0 as u64 * c.1 as u64);
    scenes::size_for(c.unwrap_or((1920, 1080)), scene.scale, gpu.weak)
}

/// Hvor mange ganger i sekundet et motiv tegnes.
fn motif_rate(path: &str, scene: &Scene) -> u32 {
    let uses = || scene.outs.iter().filter(|o| o.path == path);
    let hz = match uses().next().map_or(0, |o| o.look.boost) {
        0 => 30,
        1 => uses().filter(|o| o.active).map(|o| o.hz).max().unwrap_or(60),
        n => n,
    };
    if scene.fps_cap > 0 { hz.min(scene.fps_cap) } else { hz }.max(1)
}

impl Source {
    fn open(path: &str, gpu: &Gpu, software: bool, scene: &Scene, resume: i64) -> Result<Source, String> {
        if scenes::is_scene(path) {
            let m = scenes::find(path).ok_or_else(|| t!("Ukjent motiv", "Unknown motif").to_string())?;
            return scenes::Scene::open(gpu, m, motif_size(path, scene, gpu)).map(Source::Motif).map_err(|e| {
                log!("{path}: {e}");
                t!("Skjermkortet kan ikke tegne dette motivet", "The graphics card can't draw this motif").to_string()
            });
        }
        if is_gif(path) {
            return Gif::open(path, scene.gif_cache_mb).map(Source::Gif);
        }
        if is_still(path) {
            let cover = scene.outs.iter().filter(|o| o.path == path).fold((1, 1), |a, o| {
                let z = o.look.zoom;
                (a.0.max((o.canvas.w() as f32 * z) as u32), a.1.max((o.canvas.h() as f32 * z) as u32))
            });
            let p = crate::still::load(path, cover).map_err(|e| match e.code().0 as u32 {
                0x80070002 | 0x80070003 => t!("Finner ikke filen", "Can't find the file").to_string(),
                _ => t!("Windows kan ikke åpne dette bildet", "Windows can't open this picture").to_string(),
            })?;
            let make = || {
                let t = gpu.texture(p.w, p.h, DXGI_FORMAT_B8G8R8A8_UNORM, Some((&p.px, p.w * 4)))?;
                gpu.view(&t, DXGI_FORMAT_B8G8R8A8_UNORM)
            };
            let v = make().map_err(|e| t!("Skjermkortfeil: {}", "Graphics card error: {}", e.message()))?;
            return Ok(Source::Still { views: Views::Rgb(v), w: p.w, h: p.h, given: false });
        }
        let hw = (gpu.video && !software).then_some(gpu);
        match Video::open(path, hw, resume) {
            Ok(v) => Ok(Source::Video(v)),
            Err(e) if hw.is_some() => {
                log!("GPU-dekoding avvist ({e}), prøver CPU: {path}");
                Video::open(path, None, resume).map(Source::Video).map_err(|e| {
                    log!("{path}: {e}");
                    explain(&e)
                })
            }
            Err(e) => {
                log!("{path}: {e}");
                Err(explain(&e))
            }
        }
    }

    fn views(&self) -> Option<Views> {
        match self {
            Source::Video(v) => v.views(),
            Source::Gif(g) => g.views(),
            Source::Motif(m) => Some(m.views()),
            Source::Still { views, .. } => Some(views.clone()),
        }
    }

    fn previous(&self) -> Option<Views> {
        match self {
            Source::Video(v) => v.previous(),
            Source::Gif(g) => g.previous(),
            Source::Motif(_) | Source::Still { .. } => None,
        }
    }

    fn keep_previous(&mut self, on: bool) {
        match self {
            Source::Video(v) => v.keep_previous(on),
            Source::Gif(g) => g.keep_previous(on),
            Source::Motif(_) | Source::Still { .. } => {}
        }
    }

    fn fps(&self) -> Option<f32> {
        match self {
            Source::Video(v) => Some(v.fps),
            Source::Gif(g) => g.fps(),
            Source::Motif(m) => Some(m.fps as f32),
            Source::Still { .. } => None,
        }
    }

    /// Størrelse slik den vises, altså etter rotasjon.
    fn size(&self) -> (u32, u32) {
        match self {
            Source::Video(v) if v.rotation % 180 == 90 => (v.h, v.w),
            Source::Video(v) => (v.w, v.h),
            Source::Gif(g) => (g.w, g.h),
            Source::Motif(m) => (m.w, m.h),
            Source::Still { w, h, .. } => (*w, *h),
        }
    }

    /// `boosted` er takten med mellombilder, når det er i bruk.
    fn describe(&self, boosted: Option<f64>) -> String {
        let (w, h) = self.size();
        let fps = match (self.fps(), boosted) {
            (Some(f), Some(b)) => format!(" · {} → {} fps", (f * 10.0).round() / 10.0, b.round()),
            (Some(f), None) => format!(" · {} fps", (f * 10.0).round() / 10.0),
            (None, Some(b)) => format!(" · {} fps", b.round()),
            (None, None) => String::new(),
        };
        let fps = crate::lang::decimal(fps);
        match self {
            Source::Video(v) => format!(
                "{w} × {h}{fps} · {}",
                match v.hw {
                    Some(true) => t!("dekodes på GPU", "decoded on the GPU"),
                    Some(false) => t!("dekodes på CPU", "decoded on the CPU"),
                    None => t!("åpner", "opening"),
                }
            ),
            Source::Gif(g) if g.cached() => t!("{w} × {h}{fps} · i videominnet", "{w} × {h}{fps} · in video memory",),
            Source::Gif(g) if g.streaming() => t!("{w} × {h}{fps} · leses fra disk", "{w} × {h}{fps} · read from disk",),
            Source::Gif(_) => format!("{w} × {h}{fps}"),
            Source::Motif(_) => t!("{w} × {h}{fps} · tegnes på GPU", "{w} × {h}{fps} · drawn on the GPU",),
            Source::Still { .. } => t!("{w} × {h} · stillbilde", "{w} × {h} · still picture",),
        }
    }
}

impl Player {
    fn new(path: &str) -> Player {
        Player {
            path: path.into(), src: None, software: false, error: None, pending: None, is_static: false, has_image: false,
            anchor: None, speed: 1.0, last: i64::MIN / 4, grid: i64::MIN / 4, resume: 0,
            news: true, active: false, idle_since: Some(Instant::now()), tween: None, seam: Seam::default(), no_tween: false, trim: None,
        }
    }

    /// Viser bildet ved `at` med en gang, også når avspillingen står stille.
    fn jump(&mut self, at: i64) {
        self.seam.stop();
        (self.tween, self.pending, self.anchor) = (None, None, None);
        (self.has_image, self.is_static) = (false, false);
        (self.resume, self.last, self.grid) = (at, at, at);
        if let Some(Source::Video(v)) = &mut self.src {
            if v.go_to(at).is_err() {
                self.src = None;
            }
        }
    }

    /// Neste bilde når videoen klippes: rundt og rundt i utsnittet.
    fn within(&mut self, gpu: &Gpu, t: Trim, min: i64) -> windows::core::Result<Step> {
        let Some(Source::Video(v)) = &mut self.src else { return Ok(Step::Static) };
        v.stop_at_end = true;
        let r = v.next(gpu, min)?;
        if matches!(r, Step::Frame(pts) if pts + v.frame() / 4 < t.to || self.last < 0 || !self.has_image) {
            return Ok(r);
        }
        v.go_to(t.from)?;
        let r = v.next(gpu, t.from)?;
        if let (Step::Frame(pts), Some((at, pts0))) = (&r, self.anchor) {
            // Første bilde i neste runde kommer når det siste har fått tiden sin.
            let shown = (self.last - pts0 + v.frame()).max(0) as f64 / 1e7 / self.speed as f64;
            self.anchor = Some((at + Duration::from_secs_f64(shown), *pts));
        }
        self.grid = t.from;
        Ok(r)
    }

    fn release(&mut self) {
        if let Some(Source::Video(v)) = &self.src {
            self.resume = v.file_pos(self.tween.as_ref().map(|t| t.from).or(self.pending).unwrap_or(self.last));
        }
        if let Some(Source::Motif(_)) = &self.src {
            self.resume = self.last.max(0);
        }
        self.src = None;
        self.seam.stop();
        self.tween = None;
        self.pending = None;
        self.has_image = false;
        self.anchor = None;
        // Søk lander på nærmeste nøkkelbilde før; hopp fram til der vi slapp.
        self.last = if self.resume > 0 { self.resume } else { i64::MIN / 4 };
        self.grid = self.last;
        self.news = true;
    }

    /// Takten vi vil ha mellombilder i: (skjermens Hz, oppdateringer per bilde).
    fn boost(&self, scene: &Scene) -> Option<(f64, u32)> {
        if self.no_tween || self.is_static || self.error.is_some() {
            return None;
        }
        let uses = || scene.outs.iter().filter(|o| o.path == self.path);
        let wanted = uses().next()?.look.boost;
        if wanted == 0 || matches!(self.src.as_ref()?, Source::Still { .. } | Source::Motif(_)) {
            return None;
        }
        // Den raskeste skjermen som viser den bestemmer.
        let hz = uses().filter(|o| o.active).map(|o| o.hz).max().or_else(|| uses().map(|o| o.hz).max())? as f64;
        let mut target = if wanted == 1 { hz } else { wanted as f64 };
        if scene.fps_cap > 0 {
            target = target.min(scene.fps_cap as f64);
        }
        let n = every(hz, target);
        // Har kilden allerede nok bilder, er det ingenting å regne ut.
        let has = self.src.as_ref()?.fps().unwrap_or(0.0) as f64 * self.speed as f64;
        (has < hz / n as f64 * 0.9).then_some((hz, n))
    }

    /// Slår mellombilder av og på etter innstillingene, uten å miste plassen i filen.
    fn sync_tween(&mut self, gpu: &Gpu, scene: &Scene) -> windows::core::Result<()> {
        match (self.boost(scene), &mut self.tween) {
            (Some((hz, n)), Some(t)) => {
                self.news |= (t.hz, t.n) != (hz, n);
                (t.hz, t.n) = (hz, n);
            }
            (Some((hz, n)), None) => {
                let (Some(from), Some(src)) = (self.pending, self.src.as_mut()) else { return Ok(()) };
                let Some(first) = src.views() else { return Ok(()) };
                // Bevegelsen måles i bildet slik det er lagret, før rotasjon.
                let (w, h) = match &*src {
                    Source::Video(v) => (v.w, v.h),
                    s => s.size(),
                };
                let mut flow = match Flow::new(gpu, w, h) {
                    Ok(f) => f,
                    Err(e) => {
                        log!("mellombilder er ikke mulig her: {e}");
                        self.no_tween = true;
                        self.news = true;
                        return Ok(());
                    }
                };
                log!("mellombilder: {:.1} fps på {hz} Hz", hz / n as f64);
                flow.push(gpu, &first);
                src.keep_previous(true);
                let now = Instant::now();
                self.tween = Some(Tween { flow, from, phase: 0.0, media: from, at: now, hz, n });
                self.anchor = Some((now, from));
                self.pending = None;
                self.last = from;
                self.advance(gpu, scene)?;
                self.news = true;
            }
            (None, Some(_)) => {
                self.tween = None;
                if let Some(s) = &mut self.src {
                    s.keep_previous(false);
                }
                self.anchor = self.pending.map(|p| (Instant::now(), p));
                self.grid = i64::MIN / 4;
                self.news = true;
            }
            (None, None) => {}
        }
        Ok(())
    }

    /// Henter neste ekte bilde og finner bevegelsen dit.
    fn advance(&mut self, gpu: &Gpu, scene: &Scene) -> windows::core::Result<()> {
        self.prepare(gpu, scene)?;
        if let (Some(t), Some(_), Some(v)) = (&mut self.tween, self.pending, self.src.as_ref().and_then(|s| s.views())) {
            t.flow.push(gpu, &v);
        }
        Ok(())
    }

    /// Flytter avspillingen til tidspunktet `at`, forbi ekte bilder om nødvendig.
    fn move_to(&mut self, gpu: &Gpu, scene: &Scene, at: Instant) -> windows::core::Result<()> {
        let Some((start, pts0)) = self.anchor else { return Ok(()) };
        let media = pts0 + (at.saturating_duration_since(start).as_secs_f64() * self.speed as f64 * 1e7) as i64;
        while let (Some(t), Some(to)) = (&mut self.tween, self.pending) {
            if media < to {
                t.phase = ((media - t.from) as f32 / (to - t.from).max(1) as f32).clamp(0.0, 1.0);
                t.media = media;
                break;
            }
            (t.from, t.phase, t.media) = (to, 0.0, to);
            (self.last, self.pending) = (to, None);
            self.advance(gpu, scene)?;
        }
        Ok(())
    }

    /// Tidspunktet i videoen som vises nå.
    fn media(&self) -> i64 {
        self.tween.as_ref().map(|t| t.media).or(self.pending).unwrap_or(self.last)
    }

    fn due(&self) -> Option<Instant> {
        if let Some(t) = &self.tween {
            return self.pending.map(|_| t.at);
        }
        let (at, pts0) = self.anchor?;
        let wait = (self.pending? - pts0) as f64 / 1e7 / self.speed as f64;
        Some(at + Duration::from_secs_f64(wait.max(0.0)))
    }

    /// Gjør neste bilde klart i teksturen.
    fn prepare(&mut self, gpu: &Gpu, scene: &Scene) -> windows::core::Result<()> {
        if self.error.is_some() || self.pending.is_some() || (self.is_static && self.has_image) {
            return Ok(());
        }
        if self.src.is_none() {
            let t = Instant::now();
            match Source::open(&self.path, gpu, self.software, scene, self.resume) {
                Ok(mut s) => {
                    if let (Source::Video(v), true) = (&mut s, self.trim.is_some()) {
                        v.find_base()?;
                        v.go_to(self.resume)?;
                    }
                    log!("åpnet på {} ms: {}", t.elapsed().as_millis(), self.path);
                    self.src = Some(s);
                    self.news = true;
                }
                Err(e) => {
                    log!("{}: {e}", self.path);
                    self.error = Some(e);
                    self.news = true;
                    return Ok(());
                }
            }
        }
        // Med lavere bildefrekvens hoppes overflødige bilder over før de tegnes.
        // Med mellombilder trengs alle; der er det visningen som begrenses.
        let interval = match scene.fps_cap {
            0 => 0,
            _ if self.tween.is_some() || matches!(self.src, Some(Source::Motif(_))) => 0,
            cap => (1e7 * self.speed as f64 / cap as f64) as i64,
        };
        let min = if interval == 0 { self.last } else { self.grid };
        let seamless = scene.outs.iter().find(|o| o.path == self.path).is_some_and(|o| o.look.seam);
        let trimmed = self.trim.map(|t| self.within(gpu, t, min));
        let step = match self.src.as_mut().unwrap() {
            Source::Video(v) => match trimmed.unwrap_or_else(|| self.seam.advance(&self.path, gpu, v, min, self.last, self.speed, seamless, self.tween.is_some())) {
                Err(e) if device_lost(&e) => return Err(e),
                Err(e) if !self.software => {
                    log!("GPU-dekoding stoppet ({e}), bytter til CPU: {}", self.path);
                    self.software = true;
                    self.release();
                    return self.prepare(gpu, scene);
                }
                r => r.map_err(|e| {
                    log!("{}: {e}", self.path);
                    explain(&e)
                }),
            },
            Source::Gif(g) => {
                let before = (g.cached(), g.streaming());
                let s = g.next(gpu, min);
                self.news |= (g.cached(), g.streaming()) != before;
                s
            }
            Source::Motif(m) => {
                // Motivet har ingen egen takt; det tegnes akkurat så ofte som ønsket.
                let hz = motif_rate(&self.path, scene);
                self.news |= m.fps != hz;
                m.fps = hz;
                m.fit(gpu, motif_size(&self.path, scene, gpu))?;
                let pts = if self.last < 0 { 0 } else { self.last + (1e7 * self.speed as f64 / hz as f64) as i64 };
                m.draw(gpu, pts as f64 / 1e7);
                Ok(Step::Frame(pts))
            }
            Source::Still { given, .. } => {
                let first = !std::mem::replace(given, true);
                Ok(if first { Step::Frame(0) } else { Step::Static })
            }
        };
        match step {
            Ok(Step::Frame(pts)) => {
                self.pending = Some(pts);
                self.grid = if pts - self.grid > interval { pts } else { self.grid } + interval;
                self.news |= !self.has_image;
                self.has_image = true;
                if self.anchor.is_none() {
                    self.anchor = Some((Instant::now(), pts));
                }
                if matches!(self.src, Some(Source::Still { .. })) {
                    self.is_static = true;
                }
            }
            Ok(Step::Static | Step::End) => self.is_static = true,
            Err(e) => {
                self.release();
                self.error = Some(e);
            }
        }
        Ok(())
    }
}

impl Output {
    /// Som `draw`, men bare tap av selve skjermkortet stopper resten.
    fn show(&mut self, gpu: &Gpu, p: &Player, scene: &Scene, sky: &mut Sky) -> windows::core::Result<bool> {
        if self.failures > 3 {
            return Ok(false);
        }
        match self.draw(gpu, p, scene, sky) {
            Ok(()) => {
                self.failures = 0;
                Ok(true)
            }
            Err(e) if device_lost(&e) => Err(e),
            Err(e) => {
                log!("kunne ikke tegne på en skjerm: {e}");
                self.failures += 1;
                (self.rtv, self.swap, self.dirty, self.fade) = (None, None, false, None);
                Ok(false)
            }
        }
    }

    /// Må denne skjermen tegnes oftere enn bakgrunnen selv bytter bilde?
    /// Gir tiden mellom bildene.
    fn own_pace(&self, scene: &Scene, sky: &Sky) -> Option<Duration> {
        let hz = match (&self.fade, self.spec.sky && sky.on()) {
            (Some(_), _) => 60,
            (None, true) => 30,
            _ => return None,
        };
        Some(Duration::from_secs(1) / if scene.fps_cap > 0 { hz.min(scene.fps_cap) } else { hz })
    }

    fn draw(&mut self, gpu: &Gpu, p: &Player, scene: &Scene, sky: &mut Sky) -> windows::core::Result<()> {
        let (Some(src), true) = (&p.src, p.has_image) else { return Ok(()) };
        let s = &self.spec;
        let Some(pl) = place(&s.look, src.size(), &s.canvas, &s.rect) else { return Ok(()) };
        let k = render_scale(&s.look, pl.magnify, scene.scale);
        // Et lite bilde kan tegnes grovt og forstørres. Med været eller en overgang oppå trengs flere piksler.
        let k = if self.fade.is_some() || s.sky && sky.on() { k.max(scene.scale.min(1.0) * 0.5) } else { k };
        let size = (((s.rect.w() as f32 * k).round() as u32).max(1), ((s.rect.h() as f32 * k).round() as u32).max(1));
        unsafe {
            if self.swap.is_none() {
                self.swap = Some(gpu.swapchain(HWND(s.hwnd as _), size.0, size.1, scene.legacy)?);
                self.rtv = None;
                self.size = size;
            }
            let swap = self.swap.as_ref().unwrap();
            if self.size != size {
                self.rtv = None;
                gpu.ctx.ClearState();
                swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                self.size = size;
            }
            if self.rtv.is_none() {
                self.rtv = Some(gpu.target(swap)?);
            }
            if let Some(f) = &mut self.fade {
                f.began.get_or_insert_with(Instant::now);
                if f.left() <= 0.0 {
                    self.fade = None;
                }
            }
            let rtv = self.rtv.clone().unwrap();
            self.compose(gpu, p, &rtv);
            if self.spec.sky && sky.on() {
                if self.spec.active {
                    sky.step();
                }
                let shape = (self.spec.rect.w() as u32, self.spec.rect.h() as u32);
                if let Some(l) = sky.layer(gpu, shape, scene.scale) {
                    gpu.overlay(&rtv, size, &l);
                }
            }
            // G-Sync følger ikke et program som ber om å vise bildet i to oppdateringer.
            // Er det uansett lenge siden forrige bilde, koster det ingenting.
            let calm = !scene.legacy && self.given.elapsed().as_secs_f64() * self.spec.hz as f64 >= 2.8;
            self.given = Instant::now();
            self.swap.as_ref().unwrap().Present(if calm { 2 } else { 0 }, DXGI_PRESENT(0)).ok()?;
            stats(self.spec.hwnd, self.spec.hz, &p.path);
        }
        self.dirty = false;
        Ok(())
    }

    /// Bakgrunnen slik den er nå, med slutten av forrige runde og forrige bakgrunn på vei ut.
    fn compose(&self, gpu: &Gpu, p: &Player, rtv: &ID3D11RenderTargetView) {
        let Some(src) = &p.src else { return };
        let Some(mut views) = src.views() else { return };
        let mut phase = 0.0;
        let next = views.clone();
        let mut between = None;
        if let (Some(t), Some(before)) = (&p.tween, src.previous()) {
            between = t.flow.between(&next).filter(|_| p.pending.is_some());
            if between.is_some() {
                (views, phase) = (before, t.phase);
            }
        }
        let s = &self.spec;
        let (w, h) = (s.rect.w() as f32, s.rect.h() as f32);
        let size = (self.size.0 as f32, self.size.1 as f32);
        let Some(pl) = place(&s.look, src.size(), &s.canvas, &s.rect) else { return };
        let (kx, ky) = (size.0 / w, size.1 / h);
        // 49,99999 er 50. Ellers kan nederste linje bli stående tom.
        let whole = |v: f32| if (v - v.round()).abs() < 0.02 { v.round() } else { v };
        let vp = [pl.view[0] * kx, pl.view[1] * ky, pl.view[2] * kx, pl.view[3] * ky].map(whole);
        let letterbox = pl.view[2] < w - 0.01 || pl.view[3] < h - 0.01;

        let [u0, v0, u1, v1] = pl.uv;
        let (du, dv) = (u1 - u0, v1 - v0);
        // (x, y) i 0..1 over den synlige flaten til tekstur-koordinat, med rotasjon
        let constants = |rot: u32, base: &crate::color::Mat, phase: f32, away: f32| {
            let (uvm, uvo) = match rot {
                90 => ([0.0, dv, -du, 0.0], [v0, 1.0 - u0]),
                180 => ([-du, 0.0, 0.0, -dv], [1.0 - u0, 1.0 - v0]),
                270 => ([0.0, -dv, du, 0.0], [1.0 - v0, u0]),
                _ => ([du, 0.0, 0.0, dv], [u0, v0]),
            };
            Constants { uvm, uvo: [uvo[0], uvo[1], phase, away], m: combine(base, &s.look) }
        };
        let (rot, base) = match src {
            Source::Video(v) => (v.rotation, v.matrix),
            _ => (0, IDENTITY),
        };
        gpu.draw(rtv, letterbox, vp, &views, between.as_ref(), &constants(rot, &base, phase, 0.0), s.look.crisp);
        if let Some(t) = &p.seam.tail {
            let left = t.left(p.media());
            if let Some(v) = t.video.views().filter(|_| left > 0.004) {
                gpu.draw(rtv, false, vp, &v, None, &constants(t.video.rotation, &t.video.matrix, 0.0, (1.0 - left).max(1e-4)), s.look.crisp);
            }
        }
        if let Some(f) = &self.fade {
            let c = Constants { uvm: [1.0, 0.0, 0.0, 1.0], uvo: [0.0, 0.0, 0.0, (1.0 - f.left()).max(1e-4)], m: IDENTITY };
            gpu.draw(rtv, false, [0.0, 0.0, size.0, size.1], &f.from, None, &c, false);
        }
    }

    /// Tar vare på det som vises nå, uten været, så det kan tones bort.
    fn remember(&mut self, gpu: &Gpu, p: &Player) {
        if self.swap.is_none() || !p.has_image {
            return;
        }
        match scenes::surface(gpu, self.size.0, self.size.1) {
            Ok((rtv, from)) => {
                self.compose(gpu, p, &rtv);
                self.fade = Some(Fade { from, began: None });
            }
            Err(e) => log!("ingen overgang: {e}"),
        }
    }
}

/// Logger hvor jevnt bildene kommer det første halve minuttet hver bakgrunn vises, så det går an
/// å se hva som er galt på en maskin der det hakker.
fn stats(hwnd: isize, hz: u32, path: &str) {
    use std::cell::RefCell;
    const ROUNDS: u32 = if cfg!(feature = "selftest") { u32::MAX } else { 6 };
    #[derive(Default)]
    struct Seen {
        path: String,
        rounds: u32,
        at: Vec<Instant>,
    }
    thread_local!(static ALL: RefCell<std::collections::HashMap<isize, Seen>> = RefCell::default());
    ALL.with(|all| {
        let mut all = all.borrow_mut();
        let s = all.entry(hwnd).or_default();
        if s.path != path {
            *s = Seen { path: path.into(), ..Seen::default() };
        }
        if s.rounds >= ROUNDS {
            return;
        }
        let now = Instant::now();
        // En pause er ikke hakking.
        if s.at.last().is_some_and(|t| now - *t > Duration::from_secs(1)) {
            s.at.clear();
        }
        s.at.push(now);
        let span = (now - s.at[0]).as_secs_f64();
        if span < 5.0 {
            return;
        }
        let mut gaps: Vec<f64> = s.at.windows(2).map(|w| (w[1] - w[0]).as_secs_f64() * 1e3).collect();
        gaps.sort_by(f64::total_cmp);
        let mid = gaps[gaps.len() / 2];
        let late = gaps.iter().filter(|g| **g > mid * 1.6).count();
        log!("takt: {:.1} bilder/s på {hz} Hz, {mid:.1} ms mellom hvert, {late} for sene, verste {:.0} ms", gaps.len() as f64 / span, gaps[gaps.len() - 1]);
        s.rounds += 1;
        s.at.clear();
    });
}

impl Worker {
    fn run(mut self, wake: isize) {
        let wake = HANDLE(wake as _);
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        // Høyoppløst timer: presis uten å skru opp klokken for hele Windows.
        let timer = unsafe {
            CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0)
                .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))
        };
        loop {
            let (scene, redraw, quit) = {
                let mut s = self.shared.lock().unwrap();
                (s.scene.take(), std::mem::take(&mut s.redraw), s.quit)
            };
            if quit {
                return;
            }
            if let Some(s) = scene {
                self.apply(s);
            }
            if redraw {
                self.outs.iter_mut().for_each(|o| o.dirty = true);
            }
            let until = match self.tick() {
                Ok(u) => u,
                Err(e) => {
                    log!("skjermkortet ble nullstilt eller feilet: {e}");
                    self.reset();
                    Some(Instant::now() + Duration::from_secs(1))
                }
            };
            self.publish();
            unsafe {
                match (until, &timer) {
                    (None, _) => {
                        WaitForSingleObject(wake, INFINITE);
                    }
                    (Some(u), Ok(t)) => {
                        let left = u.saturating_duration_since(Instant::now());
                        if !left.is_zero() {
                            let due = -((left.as_nanos() / 100) as i64).max(1);
                            let _ = SetWaitableTimer(*t, &due, 0, None, None, false);
                            WaitForMultipleObjects(&[wake, *t], false, INFINITE);
                        }
                    }
                    (Some(u), Err(_)) => {
                        let left = u.saturating_duration_since(Instant::now());
                        WaitForSingleObject(wake, left.as_millis() as u32);
                    }
                }
            }
        }
    }

    fn reset(&mut self) {
        for p in &mut self.players {
            p.release();
            p.is_static = false;
        }
        for o in &mut self.outs {
            (o.rtv, o.swap, o.fade) = (None, None, None);
            o.dirty = true;
        }
        self.sky.release();
        self.gpu = None;
        self.gpu_retry = Some(Instant::now() + Duration::from_secs(1));
    }

    fn apply(&mut self, scene: Scene) {
        if scene.english != self.scene.english {
            for p in &mut self.players {
                p.error = None;
                p.news = true;
            }
        }
        if scene.legacy != self.scene.legacy {
            self.outs.clear();
        }
        self.sky.aim(scene.air);
        if scene.fades {
            self.keep_what_leaves(&scene);
        }
        let old = std::mem::take(&mut self.outs);
        let mut old: Vec<Option<Output>> = old.into_iter().map(Some).collect();
        for spec in &scene.outs {
            let prev = old.iter_mut().find(|o| o.as_ref().is_some_and(|o| o.spec.hwnd == spec.hwnd)).and_then(|o| o.take());
            self.outs.push(match prev {
                Some(mut o) => {
                    let mut same = o.spec.clone();
                    same.active = spec.active;
                    o.dirty |= same != *spec || scene.scale != self.scene.scale;
                    // En skjerm som settes på pause midt i en overgang, skal ikke bli stående halvveis.
                    if o.fade.is_some() && (!scene.fades || !spec.active) {
                        (o.fade, o.dirty) = (None, true);
                    }
                    o.spec = spec.clone();
                    o.failures = 0;
                    o
                }
                None => Output { spec: spec.clone(), swap: None, rtv: None, size: (0, 0), dirty: true, announced: false, fade: None, shown: Instant::now(), given: Instant::now(), failures: 0 },
            });
        }
        drop(old);
        let before = self.players.len();
        self.players.retain(|p| scene.outs.iter().any(|o| o.path == p.path));
        self.dropped |= self.players.len() != before;
        for o in &scene.outs {
            if !o.path.is_empty() && !self.players.iter().any(|p| p.path == o.path) {
                self.players.push(Player::new(&o.path));
            }
        }
        for p in &mut self.players {
            let uses = || scene.outs.iter().filter(|o| o.path == p.path);
            let active = uses().any(|o| o.active);
            let speed = uses().next().map(|o| o.look.speed).unwrap_or(1.0);
            // Fortsett der vi slapp: bildet som venter er neste ut.
            if speed != p.speed || (active && !p.active) {
                let now = Instant::now();
                p.anchor = match &mut p.tween {
                    Some(t) => {
                        t.at = now;
                        Some((now, t.media))
                    }
                    None => p.pending.map(|pts| (now, pts)),
                };
            }
            p.speed = speed;
            let trim = uses().find_map(|o| o.trim);
            if let Some(t) = trim.filter(|t| p.trim.map(|o| o.turn) != Some(t.turn)) {
                p.jump(t.at);
                self.place.store(t.at, Ordering::Relaxed);
            }
            p.trim = trim;
            if active {
                if !p.active {
                    // Filen kan ha dukket opp igjen, for eksempel på en ekstern disk.
                    p.news |= p.error.take().is_some();
                }
                p.idle_since = None;
            } else if p.idle_since.is_none() {
                p.idle_since = Some(Instant::now());
            }
            p.active = active;
            if scene.gif_cache_mb != self.scene.gif_cache_mb && matches!(p.src, Some(Source::Gif(_))) {
                p.release();
                p.is_static = false;
            }
        }
        self.scene = scene;
    }

    /// Skjermer som får en ny bakgrunn, husker den gamle så den kan tones bort.
    fn keep_what_leaves(&mut self, scene: &Scene) {
        let Some(gpu) = &self.gpu else { return };
        for o in &mut self.outs {
            let Some(new) = scene.outs.iter().find(|n| n.hwnd == o.spec.hwnd) else { continue };
            if new.path == o.spec.path || new.path.is_empty() || !new.active || !o.announced {
                continue;
            }
            let Some(p) = self.players.iter_mut().find(|p| p.path == o.spec.path) else { continue };
            // Et stillbilde har gitt fra seg minnet, men er raskt å hente fram igjen.
            if !p.has_image && is_still(&p.path) && p.prepare(gpu, &self.scene).is_err() {
                continue;
            }
            o.remember(gpu, p);
        }
    }

    /// Gjør alt som er forfalt og returnerer når vi må våkne igjen.
    fn tick(&mut self) -> windows::core::Result<Option<Instant>> {
        if self.players.is_empty() {
            if self.outs.iter().all(|o| o.spec.path.is_empty()) && self.gpu.is_some() {
                self.outs.iter_mut().for_each(|o| (o.rtv, o.swap, o.fade) = (None, None, None));
                self.sky.release();
                self.gpu = None;
            }
            return Ok(None);
        }
        if self.gpu.is_none() {
            if let Some(t) = self.gpu_retry.filter(|t| *t > Instant::now()) {
                return Ok(Some(t));
            }
            self.gpu = Some(Gpu::new()?);
            self.gpu_retry = None;
        }
        let gpu = self.gpu.as_ref().unwrap();
        let mut until: Option<Instant> = None;
        let mut sooner = |t: Instant| until = Some(until.map_or(t, |u: Instant| u.min(t)));
        let mut trimmed = false;

        for p in &mut self.players {
            let path = p.path.clone();
            // Været og overgangene trenger bildet også når bakgrunnen selv står stille.
            let restless = p.active && p.error.is_none() && self.outs.iter().any(|o| o.spec.path == path && o.spec.active && o.own_pace(&self.scene, &self.sky).is_some());
            let wants_image = restless || self.outs.iter().any(|o| o.spec.path == path && o.dirty);
            if (p.active && !p.is_static) || (wants_image && !p.has_image) {
                p.prepare(gpu, &self.scene)?;
            }
            if p.active {
                p.sync_tween(gpu, &self.scene)?;
            }
            // Endrede innstillinger skal synes straks, også når alt er pauset.
            if wants_image && p.has_image {
                for o in self.outs.iter_mut().filter(|o| o.spec.path == path && o.dirty) {
                    o.shown = Instant::now();
                    if o.show(gpu, p, &self.scene, &mut self.sky)? && !o.announced {
                        o.announced = true;
                        unsafe {
                            let _ = PostMessageW(Some(HWND(self.notify as _)), self.msg_ready, WPARAM(o.spec.hwnd as usize), LPARAM(0));
                        }
                    }
                }
            }
            let mut rounds = 0;
            while let Some(due) = p.due().filter(|_| p.active) {
                let now = Instant::now();
                if due > now {
                    break;
                }
                let late = now - due > Duration::from_millis(250);
                if let Some(t) = &mut p.tween {
                    if late {
                        (t.at, p.anchor) = (now, Some((now, t.media)));
                    }
                    for o in self.outs.iter_mut().filter(|o| o.spec.path == path && o.spec.active) {
                        o.shown = due;
                        o.show(gpu, p, &self.scene, &mut self.sky)?;
                    }
                    // Gjør neste visning klar med en gang, mens det er god tid.
                    if let Some(t) = &mut p.tween {
                        t.at = self.beat.next(t.at, t.hz, t.n);
                        let at = t.at;
                        p.move_to(gpu, &self.scene, at)?;
                    }
                    break;
                }
                // Henger vi langt etter, sakker vi farten i stedet for å jage bilder.
                if late {
                    p.anchor = Some((now, p.pending.unwrap()));
                }
                for o in self.outs.iter_mut().filter(|o| o.spec.path == path && o.spec.active) {
                    o.shown = if late { now } else { due };
                    o.show(gpu, p, &self.scene, &mut self.sky)?;
                }
                p.last = p.pending.take().unwrap();
                if p.trim.is_some() {
                    self.place.store(p.last, Ordering::Relaxed);
                }
                p.prepare(gpu, &self.scene)?;
                rounds += 1;
                if rounds == 4 {
                    break;
                }
            }
            if let Some(due) = p.due().filter(|_| p.active) {
                sooner(due);
            }
            if restless && p.has_image {
                let due = p.due();
                for o in self.outs.iter_mut().filter(|o| o.spec.path == path && o.spec.active) {
                    let Some(every) = o.own_pace(&self.scene, &self.sky) else { continue };
                    // Kommer bakgrunnens eget neste bilde snart, følger vi det. Ellers ville de to taktene slåss.
                    if due.is_some_and(|d| d < o.shown + every.mul_f32(1.55)) {
                        continue;
                    }
                    let now = Instant::now();
                    let mut at = o.shown + every;
                    if at <= now {
                        o.shown = if now - at > every { now } else { at };
                        o.show(gpu, p, &self.scene, &mut self.sky)?;
                        at = o.shown + every;
                    }
                    sooner(at);
                }
                p.idle_since = None;
            }
            // Pauset lenge, eller et stillbilde som er ferdig tegnet: gi fra oss minnet.
            // Siste bilde blir stående på skjermen.
            if p.src.is_some() && self.scene.release {
                if p.is_static && !restless && p.idle_since.is_none() {
                    p.idle_since = Some(Instant::now());
                }
                if let Some(t) = p.idle_since.map(|t| t + RELEASE_AFTER) {
                    if t <= Instant::now() {
                        p.release();
                        trimmed = true;
                        log!("frigjorde minne: {}", p.path);
                    } else {
                        sooner(t);
                    }
                }
            }
        }
        if trimmed {
            if self.players.iter().all(|p| p.src.is_none()) {
                self.sky.release();
            }
            gpu.trim();
        }
        Ok(until)
    }

    fn publish(&mut self) {
        // `|` og ikke `||`: alle flaggene skal nullstilles
        let dropped = std::mem::take(&mut self.dropped);
        if !self.players.iter_mut().fold(dropped, |a, p| a | std::mem::take(&mut p.news)) {
            return;
        }
        let new: Vec<Info> = self
            .players
            .iter()
            .filter_map(|p| match (&p.error, &p.src) {
                (Some(e), _) => Some(Info { path: p.path.clone(), text: e.clone(), error: true }),
                (_, Some(s)) => {
                    let mut text = s.describe(p.tween.as_ref().map(|t| t.hz / t.n as f64));
                    if p.no_tween {
                        text += t!(" · kan ikke øke bildefrekvensen her", " · can't raise the frame rate here");
                    }
                    Some(Info { path: p.path.clone(), text, error: false })
                }
                _ => None,
            })
            .collect();
        let mut cur = self.info.lock().unwrap();
        // Behold siste kjente beskrivelse når en pauset kilde er frigjort.
        let mut merged = new;
        for i in cur.iter() {
            if !merged.iter().any(|m| m.path == i.path) && self.players.iter().any(|p| p.path == i.path) {
                merged.push(i.clone());
            }
        }
        if *cur != merged {
            *cur = merged;
            unsafe {
                let _ = PostMessageW(Some(HWND(self.notify as _)), self.msg_info, WPARAM(0), LPARAM(0));
            }
        }
    }
}
