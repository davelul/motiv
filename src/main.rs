//! Motiv: video, GIF og levende motiver som skrivebordsbakgrunn, med så lite bruk av maskinen som mulig.
#![windows_subsystem = "windows"]

mod adopt;
mod catalog;
mod clip;
mod color;
mod config;
mod desktop;
mod engine;
mod flow;
mod geometry;
mod gifs;
mod gpu;
mod gsync;
mod http;
mod install;
mod lang;
mod net;
mod forecast;
mod pace;
mod scenes;
mod seam;
#[cfg(feature = "selftest")]
mod selftest;
mod sky;
mod sound;
mod still;
mod sys;
mod thumbs;
mod trail;
mod ui;
mod video;
mod weather;

use config::{Config, Language, Layout};
use desktop::{Host, Monitor};
use engine::{is_gif, is_still, is_video, Engine, OutSpec, Scene};
use geometry::Why;
use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use sys::wide;
use forecast::Forecast;
use sound::Speaker;
use ui::{Action, Edit, Explore, Key, StageWish, Thumb, Trial, Ui, View};
use windows::core::{w, Result, BOOL, PCSTR, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener, COPYDATASTRUCT};
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const MAIN: PCWSTR = w!("MotivHoved");
const SETTINGS: PCWSTR = w!("MotivInnstillinger");

const MSG_TRAY: u32 = WM_APP + 1;
const MSG_INFO: u32 = WM_APP + 2;
const MSG_READY: u32 = WM_APP + 3;
const MSG_THUMB: u32 = WM_APP + 4;
const MSG_NET: u32 = WM_APP + 5;
/// wparam: er skjermen på?
const MSG_SCREEN: u32 = WM_APP + 6;
const MSG_SKY: u32 = WM_APP + 7;
/// Noen rørte ved skjermspareren
const MSG_WAKE: u32 = WM_APP + 8;
const MSG_CLIP: u32 = WM_APP + 9;
/// Svar fra skjermdriveren
const MSG_GSYNC: u32 = WM_APP + 10;
/// Hvilken versjon er du? Utgaver før 0.7.3 svarer 0.
const MSG_VERSION: u32 = WM_APP + 11;

const T_CHECK: usize = 1;
const T_TICK: usize = 2;
const T_SAVE: usize = 3;
const T_LAYOUT: usize = 4;
const T_SEARCH: usize = 5;
const T_AGAIN: usize = 6;
const T_PLACE: usize = 7;
const T_SAVER: usize = 8;
const T_SOON: usize = 9;

/// Så lenge vises hvert motiv i skjermspareren
const MOTIF_FOR: Duration = Duration::from_secs(if cfg!(feature = "selftest") { 5 } else { 180 });

const CMD_OPEN: usize = 10;
const CMD_PAUSE: usize = 11;
const CMD_NEXT: usize = 12;
const CMD_QUIT: usize = 13;

struct Wall {
    monitor: Monitor,
    hwnd: HWND,
}

/// Forhåndsvisningen inni vinduet
struct Stage {
    hwnd: HWND,
    path: String,
    rect: geometry::Rect,
    sky: bool,
}

/// Skjermspareren mens den går
struct Saver {
    walls: Vec<Wall>,
    began: Instant,
    /// Startet fra knappen, ikke av seg selv
    asked: bool,
    /// Når det første bildet var klart
    shown: Option<Instant>,
    cursor: POINT,
    input: u32,
    /// Vinduet som var i bruk da den startet
    front: HWND,
    first_motif: usize,
    motif: usize,
}

struct SettingsWindow {
    ui: Ui,
    speaker: Option<Speaker>,
    thumbs: thumbs::Thumbs,
    pictures: HashMap<String, Thumb>,
}

struct App {
    main: HWND,
    cfg: Config,
    engine: Engine,
    host: Host,
    walls: Vec<Wall>,
    why: Vec<Why>,
    scene: Scene,
    away: bool,
    screen_off: bool,
    battery: bool,
    settings: Option<SettingsWindow>,
    autostart: bool,
    /// Ligger Motiv i Start-menyen?
    installed: bool,
    rotate_at: Option<Instant>,
    /// Forsøk igjen på å finne skrivebordet rett etter innlogging
    host_tries: u32,
    explore: Option<Explore>,
    stage: Option<Stage>,
    net: Option<net::Net>,
    clipper: Option<clip::Clipper>,
    /// Utsnittet i forhåndsvisningen, og om den spiller
    trim: Option<(engine::Trim, bool)>,
    /// Følger vi med på utklippstavlen?
    watching: bool,
    /// Nedlastede filer som skal slettes når avspillingen har sluppet dem
    trash: Vec<String>,
    forecast: Forecast,
    trial: Option<Trial>,
    saver: Option<Saver>,
    taskbar_created: u32,
    /// Lyser ikonet ved klokka?
    lit: bool,
    /// Rett etter innlogging kan oppgavelinjen være for opptatt til å ta imot ikonet
    in_tray: bool,
}

thread_local! {
    /// Meldinger som kom mens vi var midt i noe annet
    static WAITING: RefCell<Vec<(u32, usize, isize)>> = const { RefCell::new(Vec::new()) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Kjører `f` på programmet. Gir None hvis vi allerede er inne i et kall
/// (Windows kan sende meldinger mens vi flytter vinduer).
fn app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

fn config_path() -> std::path::PathBuf {
    sys::data_dir().join("motiv.ini")
}

fn on_battery() -> bool {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).is_ok() && s.ACLineStatus == 0 }
}

impl App {
    fn monitors(&self) -> Vec<Monitor> {
        let mut list: Vec<Monitor> = self.walls.iter().map(|w| w.monitor.clone()).collect();
        desktop::tell_apart(&mut list);
        list
    }

    /// Sørger for ett bakgrunnsvindu per skjerm, på riktig sted.
    fn arrange(&mut self, rebuild: bool) {
        let mons = desktop::monitors();
        if mons.is_empty() {
            return; // Skjermen er midlertidig borte, for eksempel under bytte av oppløsning.
        }
        let gone = self.walls.iter().any(|w| unsafe { !IsWindow(Some(w.hwnd)).as_bool() });
        if rebuild || gone {
            self.engine.set(Scene::default());
            self.scene = Scene::default();
            for w in self.walls.drain(..) {
                unsafe {
                    let _ = DestroyWindow(w.hwnd);
                }
            }
            self.host = desktop::find_host();
        }
        let mut old = std::mem::take(&mut self.walls);
        for m in mons {
            if let Some(i) = old.iter().position(|w| w.monitor.id == m.id) {
                let mut w = old.swap_remove(i);
                desktop::arrange(&self.host, w.hwnd, &m.full);
                w.monitor = m;
                self.walls.push(w);
            } else {
                match desktop::create(&self.host, &m.full) {
                    Ok(hwnd) => {
                        log!("skjerm: {} {}x{} {} Hz ved {},{}", m.name, m.full.w(), m.full.h(), m.hz, m.full.l, m.full.t);
                        self.walls.push(Wall { monitor: m, hwnd });
                    }
                    Err(e) => log!("kunne ikke lage bakgrunnsvindu: {e}"),
                }
            }
        }
        for w in old {
            unsafe {
                let _ = DestroyWindow(w.hwnd);
            }
        }
        self.check();
    }

    /// Avgjør hva hver skjerm skal vise og om den skal stå i pause.
    fn check(&mut self) {
        let c = &self.cfg;
        let global = if self.saver.is_some() {
            Some(Why::Saver)
        } else if c.paused {
            Some(Why::Manual)
        } else if self.away || self.screen_off {
            Some(Why::Away)
        } else if c.pause_on_battery && self.battery {
            Some(Why::Battery)
        } else {
            None
        };
        let wins = if global.is_some() { Vec::new() } else { desktop::windows_above() };
        let why: Vec<Why> = self
            .walls
            .iter()
            .map(|w| global.unwrap_or_else(|| geometry::decide(c.pause_mode, c.cover_pct, &w.monitor.full, &w.monitor.work, &wins)))
            .collect();

        let trial = self.trial.filter(|t| t.until > Instant::now());
        let sky = |path: &str| (c.weather || trial.is_some()) && !scenes::has_weather(path) && c.item(path).is_none_or(|i| i.look.weather);
        let all = self.walls.iter().skip(1).fold(self.walls.first().map(|w| w.monitor.full).unwrap_or_default(), |a, w| a.union(&w.monitor.full));
        let mut outs = Vec::new();
        for (w, why) in self.walls.iter().zip(&why) {
            let path = c.file_for(&w.monitor.id);
            if path.is_empty() {
                unsafe {
                    let _ = ShowWindow(w.hwnd, SW_HIDE);
                }
                continue;
            }
            outs.push(OutSpec {
                hwnd: w.hwnd.0 as isize,
                rect: w.monitor.full,
                canvas: if c.layout == Layout::Span { all } else { w.monitor.full },
                path: path.to_string(),
                look: c.item(path).map(|i| i.look.clone()).unwrap_or_default(),
                active: *why == Why::Playing,
                hz: w.monitor.hz,
                sky: sky(path),
                trim: None,
            });
        }
        if let (Some(s), Some(w)) = (&self.stage, &self.settings) {
            // Følger ikke pausereglene: den spiller så lenge vinduet er framme.
            outs.push(OutSpec {
                hwnd: s.hwnd.0 as isize,
                rect: s.rect,
                canvas: s.rect,
                path: s.path.clone(),
                look: if s.sky { c.item(&s.path).map(|i| i.look.clone()).unwrap_or_default() } else { Default::default() },
                active: self.saver.is_none() && self.trim.is_none_or(|t| t.1) && unsafe { !IsIconic(w.ui.hwnd).as_bool() },
                trim: self.trim.map(|t| t.0),
                sky: s.sky,
                hz: self.walls.iter().map(|w| w.monitor.hz).max().unwrap_or(60),
            });
        }
        if let Some(s) = &self.saver {
            for w in &s.walls {
                let own = c.file_for(&w.monitor.id);
                let path = if c.saver_motifs || own.is_empty() { scenes::ALL[(s.first_motif + s.motif) % scenes::ALL.len()].path } else { own };
                outs.push(OutSpec {
                    hwnd: w.hwnd.0 as isize,
                    rect: w.monitor.full,
                    canvas: if c.layout == Layout::Span { all } else { w.monitor.full },
                    path: path.to_string(),
                    look: c.item(path).map(|i| i.look.clone()).unwrap_or_default(),
                    active: !self.screen_off,
                    hz: w.monitor.hz,
                    sky: sky(path),
                    trim: None,
                });
            }
        }
        let air = match &trial {
            Some(t) => t.air,
            None if c.weather => self.forecast.air(),
            None => Default::default(),
        };
        let scene = Scene {
            outs,
            fades: c.fades,
            air,
            fps_cap: c.fps_cap,
            scale: c.scale_pct as f32 / 100.0,
            gif_cache_mb: c.gif_cache_mb,
            release: c.release_when_idle,
            legacy: c.legacy_present,
            english: lang::english(),
        };
        if scene != self.scene {
            self.scene = scene.clone();
            self.engine.set(scene);
        }
        if why != self.why {
            log!("status: {why:?}");
            self.why = why;
            self.repaint();
        }
        // Lyset i ikonet slukkes når ingenting spiller.
        let lit = self.walls.iter().zip(&self.why).any(|(w, y)| *y == Why::Playing && !self.cfg.file_for(&w.monitor.id).is_empty());
        if lit != self.lit {
            self.lit = lit;
            if self.in_tray {
                self.tray(NIM_MODIFY);
            }
        }
    }

    fn repaint(&self) {
        if let Some(s) = &self.settings {
            unsafe {
                let _ = InvalidateRect(Some(s.ui.hwnd), None, false);
            }
        }
    }

    /// Etter en endring i innstillingene: bruk den nå, lagre den om litt.
    fn changed(&mut self) {
        let english = wants_english(&self.cfg);
        if english != lang::english() {
            lang::set_english(english);
            self.arrange(false);
        }
        sys::set_eco(self.cfg.eco);
        if self.cfg.rotate_min == 0 {
            self.rotate_at = None;
        }
        if self.cfg.legacy_present != self.scene.legacy {
            // Et vindu kan ikke bytte tegnemetode, så det må lages på nytt.
            self.arrange(true);
        }
        self.tend_weather();
        self.check();
        self.repaint();
        unsafe { SetTimer(Some(self.main), T_SAVE, 500, None) };
    }

    fn save(&self) {
        let path = config_path();
        let tmp = path.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, self.cfg.to_text()).and_then(|_| std::fs::rename(&tmp, &path)) {
            log!("kunne ikke lagre innstillinger: {e}");
        }
    }

    fn add(&mut self, files: Vec<String>) {
        let files: Vec<String> = files.into_iter().filter(|f| is_video(f) || is_gif(f) || is_still(f)).collect();
        let Some(first) = files.first().cloned() else { return };
        for f in &files {
            self.cfg.add(f);
        }
        let first = self.cfg.item(&first).map(|i| i.path.clone()).unwrap_or(first);
        // Tomme skjermer tar den nye bakgrunnen med en gang.
        let ids: Vec<String> = self.walls.iter().map(|w| w.monitor.id.clone()).collect();
        for id in ids {
            if self.cfg.file_for(&id).is_empty() || files.len() == 1 && self.cfg.layout != Layout::PerMonitor {
                self.cfg.assign(&id, &first);
            }
        }
        self.want_thumbs();
        self.changed();
    }

    fn want_thumbs(&mut self) {
        if let Some(s) = &mut self.settings {
            for i in &self.cfg.library {
                if !s.pictures.contains_key(&i.path) {
                    s.pictures.insert(i.path.clone(), Thumb::Waiting);
                    s.thumbs.want(&i.path);
                }
            }
        }
    }

    /// Lager, flytter eller fjerner forhåndsvisningen etter det vinduet ber om.
    fn set_stage(&mut self, want: Option<StageWish>) {
        let same = match (&self.stage, &want) {
            (Some(s), Some((p, r, k))) => s.path == *p && s.rect == *r && s.sky == *k,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let (Some(s), Some((p, r, k))) = (&mut self.stage, &want) {
            if s.path == *p && s.sky == *k {
                s.rect = *r;
                unsafe {
                    let _ = SetWindowPos(s.hwnd, None, r.l, r.t, r.w(), r.h(), SWP_NOZORDER | SWP_NOACTIVATE);
                }
                return self.check();
            }
        }
        let old = self.stage.take();
        if let (Some((path, rect, sky)), Some(w)) = (want, &self.settings) {
            match desktop::stage(w.ui.hwnd, &rect) {
                Ok(hwnd) => self.stage = Some(Stage { hwnd, path, rect, sky }),
                Err(e) => log!("kunne ikke lage forhåndsvisning: {e}"),
            }
        }
        // Motoren slipper det gamle vinduet før det rives.
        self.check();
        if let Some(s) = old {
            unsafe {
                let _ = DestroyWindow(s.hwnd);
            }
        }
    }

    /// Nytt fra nettet: treff, miniatyrer og ferdige nedlastinger.
    fn online(&mut self) {
        let (Some(net), Some(explore)) = (&mut self.net, &mut self.explore) else { return };
        let (saved, connected) = explore.handle(net.events(), net);
        self.adopt(saved);
        if connected {
            if let Some(s) = &self.settings {
                unsafe {
                    let _ = SetForegroundWindow(s.ui.hwnd);
                }
            }
        }
        self.sleep_net();
        self.repaint();
    }

    /// Tar nedlastede bakgrunner inn i biblioteket og i bruk.
    fn adopt(&mut self, saved: Vec<ui::Saved>) {
        let all: Vec<String> = self.walls.iter().map(|w| w.monitor.id.clone()).collect();
        for (item, monitor, only) in saved {
            let path = item.path.clone();
            self.trash.retain(|t| *t != path);
            if self.cfg.item(&path).is_none() {
                self.cfg.library.push(item);
            }
            if only {
                self.cfg.assign_only(&monitor, &path, &all);
            } else {
                self.cfg.assign(&monitor, &path);
            }
            self.want_thumbs();
            self.changed();
        }
    }

    /// Nytt fra klippingen.
    fn clipped(&mut self) {
        let saved = self.clipper.as_ref().map(|c| c.finished()).unwrap_or_default();
        if let (false, Some(e)) = (saved.is_empty(), &mut self.explore) {
            e.cutter.saved();
        }
        self.adopt(saved);
        self.sleep_net();
        self.repaint();
    }

    /// Lukker nettdelen når vinduet er lukket og ingenting lastes ned.
    fn sleep_net(&mut self) {
        if self.settings.is_none() && self.net.as_ref().is_some_and(|n| !n.busy()) {
            (self.net, self.explore) = (None, None);
        }
        if self.settings.is_none() && self.clipper.as_ref().is_some_and(|c| !c.busy()) {
            self.clipper = None;
        }
    }

    /// Ser etter en Pixabay-nøkkel på utklippstavlen mens veiviseren venter på den.
    fn look_for_key(&mut self) {
        if let (true, Some(net), Some(e)) = (self.watching, &self.net, &mut self.explore) {
            if let Some(k) = clipboard().and_then(|t| catalog::find_key(&t)) {
                e.try_key(k, net);
                self.repaint();
            }
        }
    }

    /// Holder værmeldingen fersk mens noen kan se den.
    fn tend_weather(&mut self) {
        let c = &self.cfg;
        let wanted = c.weather && !c.place.is_empty() && !self.away && !self.screen_off;
        self.forecast.tend(wanted.then_some((c.lat, c.lon)));
    }

    /// Har PC-en stått urørt lenge nok, uten at noen ser på noe?
    fn bored(&self) -> bool {
        let c = &self.cfg;
        if c.saver_min == 0 || self.saver.is_some() || self.away || self.screen_off || c.pause_on_battery && self.battery || self.walls.is_empty() {
            return false;
        }
        let (last, now) = last_input();
        now.wrapping_sub(last) >= c.saver_min * 60_000 && !someone_watches()
    }

    fn start_saver(&mut self, asked: bool) {
        if self.saver.is_some() {
            return;
        }
        let mut walls = Vec::new();
        for w in &self.walls {
            match desktop::cover(&w.monitor.full) {
                Ok(hwnd) => walls.push(Wall { monitor: w.monitor.clone(), hwnd }),
                Err(e) => log!("kunne ikke lage skjermsparervindu: {e}"),
            }
        }
        if walls.is_empty() {
            return;
        }
        log!("skjermspareren starter");
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
            let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as usize).unwrap_or(0);
            self.saver = Some(Saver { walls, began: Instant::now(), asked, shown: None, cursor, input: last_input().0, front: GetForegroundWindow(), first_motif: seed, motif: 0 });
            SetTimer(Some(self.main), T_SAVER, 15, None);
        }
        self.check();
    }

    fn stop_saver(&mut self) {
        let Some(s) = self.saver.take() else { return };
        log!("skjermspareren stopper etter {} s", s.began.elapsed().as_secs());
        unsafe {
            let _ = KillTimer(Some(self.main), T_SAVER);
            let ours = s.walls.iter().any(|w| w.hwnd == GetForegroundWindow());
            // Motoren slipper vinduene før de rives.
            self.check();
            for w in &s.walls {
                let _ = ShowWindow(w.hwnd, SW_HIDE);
            }
            if ours && !s.front.is_invalid() {
                let _ = SetForegroundWindow(s.front);
            }
            for w in s.walls {
                let _ = DestroyWindow(w.hwnd);
            }
        }
        self.engine.redraw();
    }

    /// Toner skjermspareren inn, bytter motiv, og følger med på om noen kommer tilbake.
    fn run_saver(&mut self) {
        let Some(s) = &mut self.saver else { return };
        const FADE_IN: f32 = 0.9;
        if let Some(t) = s.shown {
            let x = (t.elapsed().as_secs_f32() / FADE_IN).min(1.0);
            for w in &s.walls {
                desktop::opacity(w.hwnd, (x * x * (3.0 - 2.0 * x) * 255.0) as u8);
            }
            if x >= 1.0 && t.elapsed().as_secs_f32() < FADE_IN + 0.1 {
                // Framme. Heretter holder det å se etter ti ganger i sekundet.
                unsafe { SetTimer(Some(self.main), T_SAVER, 100, None) };
            }
        }
        if s.shown.is_none() && s.began.elapsed() > Duration::from_secs(8) {
            log!("skjermspareren fikk ikke noe bilde");
            return self.stop_saver();
        }
        // Museklikket som startet den, skal ikke stoppe den.
        let early = s.asked && s.began.elapsed() < Duration::from_millis(600);
        let (last, _) = last_input();
        if last != s.input {
            s.input = last;
            let mut p = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut p);
            }
            let (dx, dy) = ((p.x - s.cursor.x).abs(), (p.y - s.cursor.y).abs());
            if early {
                s.cursor = p;
            } else if dx.max(dy) > 8 {
                // Bittesmå rykk i musen teller ikke.
                return self.stop_saver();
            } else if (dx, dy) == (0, 0) && s.shown.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
                // En tast som gikk et annet sted, hvis Windows ikke lot oss ligge fremst.
                let front = unsafe { GetForegroundWindow() };
                if !s.walls.iter().any(|w| w.hwnd == front) {
                    return self.stop_saver();
                }
            }
        }
        let motif = (s.began.elapsed().as_secs() / MOTIF_FOR.as_secs()) as usize;
        if motif != s.motif {
            s.motif = motif;
            self.check();
        }
    }

    fn empty_trash(&mut self) {
        let cfg = &self.cfg;
        self.trash.retain(|p| cfg.item(p).is_none() && std::path::Path::new(p).exists() && std::fs::remove_file(p).is_err());
    }

    fn next(&mut self) {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64 / 100).unwrap_or(0);
        let ids: Vec<String> = match self.cfg.layout {
            Layout::PerMonitor => self.walls.iter().map(|w| w.monitor.id.clone()).collect(),
            _ => vec![String::new()],
        };
        for (i, id) in ids.iter().enumerate() {
            let now = self.cfg.file_for(id).to_string();
            if let Some(n) = self.cfg.next_after(&now, seed.wrapping_add(i as u64 * 7919)) {
                self.cfg.assign(id, &n);
            }
        }
        self.changed();
    }

    fn tick(&mut self) {
        if !self.in_tray {
            self.in_tray = self.tray(NIM_ADD);
        }
        if !self.trash.is_empty() {
            self.empty_trash();
        }
        // Utforsker kan ha startet på nytt og tatt vinduene våre med seg.
        if self.walls.iter().any(|w| unsafe { !IsWindow(Some(w.hwnd)).as_bool() }) {
            log!("bakgrunnsvinduene forsvant, lager dem på nytt");
            return self.arrange(true);
        }
        if matches!(self.host, Host::Bottom) && self.host_tries > 0 {
            self.host_tries -= 1;
            if !matches!(desktop::find_host(), Host::Bottom) {
                return self.arrange(true);
            }
        }
        self.tend_weather();
        if self.trial.is_some_and(|t| t.until <= Instant::now()) {
            self.trial = None;
            self.repaint();
        }
        if self.bored() {
            self.start_saver(false);
        }
        if self.cfg.rotate_min > 0 && self.saver.is_none() {
            let every = Duration::from_secs(self.cfg.rotate_min as u64 * 60);
            let at = *self.rotate_at.get_or_insert_with(|| Instant::now() + every);
            if Instant::now() >= at {
                self.rotate_at = Some(Instant::now() + every);
                self.next();
            } else if at > Instant::now() + every {
                self.rotate_at = None; // intervallet ble gjort kortere
            }
        }
        self.check();
    }

    fn tray(&self, how: NOTIFY_ICON_MESSAGE) -> bool {
        unsafe {
            let mut d = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.main,
                uID: 1,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                uCallbackMessage: MSG_TRAY,
                hIcon: icon(if self.lit { 1 } else { 2 }, GetSystemMetrics(SM_CXSMICON)),
                ..Default::default()
            };
            for (a, b) in d.szTip.iter_mut().zip(wide(if self.lit { "Motiv" } else { t!("Motiv (pause)", "Motiv (paused)") })) {
                *a = b;
            }
            Shell_NotifyIconW(how, &d).as_bool()
        }
    }
}

/// (siste gang mus eller tastatur ble brukt, nå), i millisekunder siden Windows startet
fn last_input() -> (u32, u32) {
    let mut i = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    unsafe {
        let now = windows::Win32::System::SystemInformation::GetTickCount();
        if GetLastInputInfo(&mut i).as_bool() { (i.dwTime, now) } else { (now, now) }
    }
}

/// Ber et program Windows om å holde skjermen på (film, møte), eller fyller noe hele skjermen?
fn someone_watches() -> bool {
    type Power = unsafe extern "system" fn(i32, *const u8, u32, *mut u32, u32) -> i32;
    const EXECUTION_STATE: i32 = 16;
    const DISPLAY_REQUIRED: u32 = 2;
    let mut state = 0u32;
    let asked = unsafe { sys::proc::<Power>("powrprof.dll", b"CallNtPowerInformation\0").is_ok_and(|f| f(EXECUTION_STATE, std::ptr::null(), 0, &mut state, 4) == 0) };
    if asked && state & DISPLAY_REQUIRED != 0 {
        return true;
    }
    let full = unsafe { SHQueryUserNotificationState() };
    if full.is_ok_and(|s| matches!(s, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)) {
        return true;
    }
    let mut other = BOOL(0);
    unsafe { SystemParametersInfoW(SPI_GETSCREENSAVERRUNNING, 0, Some(&mut other as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && other.as_bool() }
}

/// Har brukeren valgt engelsk, eller er Windows på noe annet enn norsk?
fn wants_english(c: &Config) -> bool {
    match c.language {
        Language::English => true,
        Language::Norwegian => false,
        Language::Auto => !lang::windows_is_norwegian(),
    }
}

/// 1 er merket, 2 er merket med lyset av.
fn icon(id: usize, size: i32) -> HICON {
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        LoadImageW(Some(inst.into()), PCWSTR(id as _), IMAGE_ICON, size, size, LR_SHARED).map(|h| HICON(h.0)).unwrap_or_default()
    }
}

/// Teksten på utklippstavlen, hvis det er tekst der.
fn clipboard() -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    const TEXT: u32 = 13;
    unsafe {
        OpenClipboard(None).ok()?;
        let read = || {
            let h = HGLOBAL(GetClipboardData(TEXT).ok()?.0);
            let p = GlobalLock(h) as *const u16;
            if p.is_null() {
                return None;
            }
            let s = sys::from_wide(std::slice::from_raw_parts(p, GlobalSize(h) / 2));
            let _ = GlobalUnlock(h);
            Some(s)
        };
        let s = read();
        let _ = CloseClipboard();
        s
    }
}

/// Mørk høyreklikkmeny. Udokumentert, men stabilt siden Windows 10 1903.
fn dark_menus() {
    unsafe {
        if let Ok(ux) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) {
            if let Some(f) = GetProcAddress(ux, PCSTR(135 as _)) {
                let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                set(2);
            }
        }
    }
}

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    // Flere hendelser kommer i klynger; vent til vinduet har landet.
    app(|a| SetTimer(Some(a.main), T_CHECK, 60, None));
}

fn open_settings() {
    if let Some(h) = app(|a| a.settings.as_ref().map(|s| s.ui.hwnd)).flatten() {
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    let make = || -> Result<()> {
        unsafe {
            let inst = GetModuleHandleW(None)?;
            // Åpne på skjermen brukeren ser på, i dens skalering.
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let (mut dx, mut dy) = (96, 96);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let wa = mi.rcWork;
            let k = dx as f32 / 96.0;
            let w = ((1060.0 * k) as i32).min(wa.right - wa.left);
            let h = ((700.0 * k) as i32).min(wa.bottom - wa.top);
            let (x, y) = (wa.left + (wa.right - wa.left - w) / 2, wa.top + (wa.bottom - wa.top - h) / 2);
            let hwnd = CreateWindowExW(
                WS_EX_ACCEPTFILES, SETTINGS, w!("Motiv"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x, y, w, h, None, None, Some(inst.into()), None,
            )?;
            let on = BOOL(1);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
            // Tittellinjen får samme farge som sidemenyen (Windows 11).
            let caption = COLORREF(0x000E0C14);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &caption as *const _ as _, 4);
            let ui = Ui::new(hwnd, GetDpiForWindow(hwnd) as f32)?;
            app(|a| {
                a.settings = Some(SettingsWindow { ui, speaker: None, thumbs: thumbs::Thumbs::start(a.main, MSG_THUMB), pictures: HashMap::new() });
                a.autostart = sys::autostart();
                a.installed = install::installed();
                a.want_thumbs();
            });
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            Ok(())
        }
    };
    if let Err(e) = make() {
        log!("kunne ikke åpne innstillingene: {e}");
    }
}

fn pick_files() {
    let owner = app(|a| a.settings.as_ref().map(|s| s.ui.hwnd)).flatten();
    let pick = || -> Result<Vec<String>> {
        unsafe {
            let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM)?;
            let (title, media, all) = (wide(t!("Velg bakgrunner", "Choose wallpapers")), wide(t!("Video, GIF og bilder", "Video, GIF and pictures")), wide(t!("Alle filer", "All files")));
            d.SetTitle(PCWSTR(title.as_ptr()))?;
            d.SetFileTypes(&[
                COMDLG_FILTERSPEC {
                    pszName: PCWSTR(media.as_ptr()),
                    pszSpec: w!("*.mp4;*.m4v;*.mov;*.mkv;*.webm;*.avi;*.wmv;*.mpg;*.mpeg;*.ts;*.3gp;*.gif;*.png;*.jpg;*.jpeg;*.jfif;*.bmp;*.webp;*.tif;*.tiff;*.heic;*.avif"),
                },
                COMDLG_FILTERSPEC { pszName: PCWSTR(all.as_ptr()), pszSpec: w!("*.*") },
            ])?;
            d.Show(owner)?;
            let items = d.GetResults()?;
            let mut out = Vec::new();
            for i in 0..items.GetCount()? {
                let p = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
                out.push(p.to_string().unwrap_or_default());
                CoTaskMemFree(Some(p.0 as _));
            }
            Ok(out)
        }
    };
    if let Ok(files) = pick() {
        app(|a| a.add(files));
    }
}

fn open_folder(dir: std::path::PathBuf) {
    // Mappen finnes ikke før det første er lastet ned.
    let _ = std::fs::create_dir_all(&dir);
    let p = wide(&dir.display().to_string());
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(p.as_ptr()), None, None, SW_SHOWNORMAL) };
}

fn perform(a: Action) {
    match a {
        Action::AddFiles => pick_files(),
        Action::OpenFolder => open_folder(sys::data_dir()),
        Action::DropTools => {
            app(|a| {
                if !a.clipper.as_ref().is_some_and(|c| c.busy()) {
                    a.clipper = None;
                    let _ = std::fs::remove_dir_all(sys::tools_dir());
                    a.repaint();
                }
            });
        }
        Action::OpenLibrary => open_folder(sys::library_dir()),
        Action::Quit => quit(),
        Action::Restart => restart(),
        Action::Menu(on) => {
            let r = if on { install::install() } else { Ok(install::uninstall()) };
            if let Err(e) = r {
                log!("kunne ikke legge Motiv i Start-menyen: {e}");
            }
            app(|a| {
                a.installed = install::installed();
                a.autostart = sys::autostart();
                a.repaint();
            });
        }
        Action::Settle { menu, auto } => {
            if menu != install::installed() {
                let r = if menu { install::install() } else { Ok(install::uninstall()) };
                if let Err(e) = r {
                    log!("kunne ikke legge Motiv i Start-menyen: {e}");
                    let why = t!("Fikk ikke kopiert Motiv til programmappen. Prøv igjen, eller slå av det øverste valget.", "Couldn't copy Motiv to the programs folder. Try again, or turn off the first choice.");
                    app(|a| {
                        if let Some(s) = &mut a.settings {
                            s.ui.tour.problem = Some(why.into());
                        }
                        a.repaint();
                    });
                    return;
                }
            }
            if auto != sys::autostart() {
                sys::set_autostart(auto);
            }
            app(|a| {
                a.cfg.tour = false;
                a.autostart = sys::autostart();
                a.installed = install::installed();
                if let Some(s) = &mut a.settings {
                    s.ui.finish();
                }
                a.changed();
            });
            if install::away() {
                restart();
            }
        }
        Action::Open(url) => {
            if catalog::trusted(&url) || url == weather::CREDIT {
                let u = wide(&url);
                unsafe { ShellExecuteW(None, w!("open"), PCWSTR(u.as_ptr()), None, None, SW_SHOWNORMAL) };
            }
        }
        Action::SearchSoon => {
            app(|a| unsafe { SetTimer(Some(a.main), T_SEARCH, 160, None) });
        }
        Action::PlaceSoon => {
            app(|a| unsafe { SetTimer(Some(a.main), T_PLACE, 300, None) });
        }
        Action::Saver => {
            app(|a| a.start_saver(true));
        }
        Action::Delete(path) => {
            app(|a| {
                if sys::is_ours(&path) || sys::is_cached(&path) {
                    a.trash.push(path);
                }
            });
        }
        Action::Thumbs => {
            app(|a| {
                if let Some(s) = &mut a.settings {
                    s.pictures.clear();
                }
                a.want_thumbs();
            });
        }
        Action::Autostart(on) => {
            sys::set_autostart(on);
            app(|a| {
                a.autostart = sys::autostart();
                a.repaint();
            });
        }
    }
}

/// Den nye venter til denne er helt borte.
fn restart() {
    let after = format!("--after={}", std::process::id());
    match std::process::Command::new(install::home()).arg(after).spawn() {
        Ok(_) => quit(),
        Err(e) => log!("kunne ikke starte på nytt: {e}"),
    }
}

fn quit() {
    if let Some(h) = app(|a| a.main) {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn tray_menu(owner: HWND) {
    let Some((paused, many)) = app(|a| (a.cfg.paused, a.cfg.library.len() > 1)) else { return };
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(m, MF_STRING, CMD_OPEN, PCWSTR(wide(t!("Åpne Motiv", "Open Motiv")).as_ptr()));
        let _ = AppendMenuW(m, MF_STRING, CMD_PAUSE, PCWSTR(wide(if paused { t!("Fortsett", "Resume") } else { t!("Sett på pause", "Pause") }).as_ptr()));
        let _ = AppendMenuW(m, if many { MF_STRING } else { MF_STRING | MF_GRAYED }, CMD_NEXT, PCWSTR(wide(t!("Neste bakgrunn", "Next wallpaper")).as_ptr()));
        let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(m, MF_STRING, CMD_QUIT, PCWSTR(wide(t!("Avslutt", "Quit")).as_ptr()));
        let _ = SetMenuDefaultItem(m, CMD_OPEN as u32, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(owner);
        let c = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, owner, None);
        let _ = DestroyMenu(m);
        match c.0 as usize {
            CMD_OPEN => open_settings(),
            CMD_PAUSE => {
                app(|a| {
                    a.cfg.paused = !a.cfg.paused;
                    a.changed();
                });
            }
            CMD_NEXT => {
                app(|a| a.next());
            }
            CMD_QUIT => quit(),
            _ => {}
        }
    }
}

unsafe extern "system" fn main_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Kommer noe viktig mens programmet er opptatt med å tegne, tas det om et øyeblikk.
    // Registrerte meldinger (som at oppgavelinjen er ny) ligger fra 0xC000 og opp.
    if matches!(m, MSG_INFO | MSG_READY | MSG_THUMB | MSG_NET | MSG_SKY | MSG_WAKE | MSG_SCREEN | MSG_CLIP | MSG_GSYNC | WM_WTSSESSION_CHANGE) || m >= 0xC000 {
        let busy = APP.with(|a| a.try_borrow_mut().is_err());
        if busy {
            WAITING.with(|w| w.borrow_mut().push((m, wp.0, lp.0)));
            SetTimer(Some(h), T_AGAIN, 10, None);
            return LRESULT(0);
        }
    }
    match m {
        MSG_SCREEN => {
            app(|a| {
                a.screen_off = wp.0 == 0;
                if !a.screen_off {
                    a.forecast.wake();
                    a.tend_weather();
                }
                a.check();
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            match wp.0 {
                T_CHECK => {
                    let _ = KillTimer(Some(h), T_CHECK);
                    app(|a| a.check());
                }
                T_TICK => {
                    app(|a| a.tick());
                }
                T_SAVE => {
                    let _ = KillTimer(Some(h), T_SAVE);
                    app(|a| a.save());
                }
                T_AGAIN => {
                    let _ = KillTimer(Some(h), T_AGAIN);
                    for (m, w, l) in WAITING.with(|w| std::mem::take(&mut *w.borrow_mut())) {
                        main_proc(h, m, WPARAM(w), LPARAM(l));
                    }
                }
                T_SEARCH => {
                    let _ = KillTimer(Some(h), T_SEARCH);
                    app(|a| {
                        if let (Some(e), Some(n)) = (&mut a.explore, &a.net) {
                            e.search(n);
                        }
                        a.repaint();
                    });
                }
                T_LAYOUT => {
                    let _ = KillTimer(Some(h), T_LAYOUT);
                    app(|a| {
                        // Skjermene kan ha flyttet seg.
                        a.stop_saver();
                        a.arrange(false);
                    });
                }
                T_SAVER => {
                    app(|a| a.run_saver());
                }
                T_PLACE => {
                    let _ = KillTimer(Some(h), T_PLACE);
                    app(|a| {
                        if let Some(s) = &a.settings {
                            let name = s.ui.placing.field.text.split_whitespace().collect::<Vec<_>>().join(" ");
                            if name.chars().count() >= 2 && (name != a.forecast.asked || a.forecast.places.is_none()) {
                                a.forecast.find(&name);
                            }
                        }
                        a.repaint();
                    });
                }
                _ => {}
            }
            return LRESULT(0);
        }
        MSG_READY => {
            app(|a| {
                let hwnd = HWND(wp.0 as _);
                if let Some(s) = a.saver.as_mut().filter(|s| s.walls.iter().any(|w| w.hwnd == hwnd)) {
                    let _ = ShowWindow(hwnd, SW_SHOWNA);
                    if s.shown.is_none() {
                        s.shown = Some(Instant::now());
                        // Tar imot tastene, så de ikke havner i det du holdt på med.
                        let _ = SetForegroundWindow(hwnd);
                    }
                    a.engine.redraw();
                }
                if a.stage.as_ref().is_some_and(|s| s.hwnd == hwnd) {
                    let _ = ShowWindow(hwnd, SW_SHOWNA);
                    a.engine.redraw();
                }
                if let Some(w) = a.walls.iter().find(|w| w.hwnd == hwnd) {
                    let _ = ShowWindow(hwnd, SW_SHOWNA);
                    desktop::arrange(&a.host, hwnd, &w.monitor.full);
                    a.engine.redraw();
                }
            });
            return LRESULT(0);
        }
        MSG_INFO => {
            app(|a| a.repaint());
            return LRESULT(0);
        }
        MSG_THUMB => {
            app(|a| {
                if let Some(s) = &mut a.settings {
                    for (path, made) in s.thumbs.done.lock().unwrap().drain(..) {
                        s.pictures.insert(path, made.map_or(Thumb::Failed, |p| Thumb::Ready(p, None)));
                    }
                }
                a.repaint();
            });
            return LRESULT(0);
        }
        MSG_GSYNC => {
            app(|a| a.repaint());
            return LRESULT(0);
        }
        MSG_CLIP => {
            app(|a| a.clipped());
            return LRESULT(0);
        }
        MSG_NET => {
            app(|a| a.online());
            return LRESULT(0);
        }
        MSG_SKY => {
            app(|a| {
                if a.forecast.collect() {
                    a.check();
                    a.repaint();
                }
            });
            return LRESULT(0);
        }
        MSG_WAKE => {
            app(|a| {
                if a.saver.as_ref().is_some_and(|s| !s.asked || s.began.elapsed() > Duration::from_millis(600)) {
                    a.stop_saver();
                }
            });
            return LRESULT(0);
        }
        MSG_TRAY => {
            match lp.0 as u32 {
                WM_LBUTTONUP => open_settings(),
                WM_RBUTTONUP => tray_menu(h),
                _ => {}
            }
            return LRESULT(0);
        }
        MSG_VERSION => return LRESULT(install::number(install::VERSION) as isize),
        WM_COPYDATA => {
            // En ny Motiv ble startet: åpne vinduet, og ta imot eventuelle filer.
            let d = &*(lp.0 as *const COPYDATASTRUCT);
            if d.dwData == 1 {
                let files = if d.lpData.is_null() || d.cbData < 2 {
                    String::new()
                } else {
                    String::from_utf16_lossy(std::slice::from_raw_parts(d.lpData as *const u16, d.cbData as usize / 2))
                };
                let files: Vec<String> = files.split('\n').filter(|s| !s.is_empty()).map(String::from).collect();
                app(|a| a.add(files));
                open_settings();
                return LRESULT(1);
            }
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            app(|a| SetTimer(Some(a.main), T_LAYOUT, 400, None));
        }
        WM_WTSSESSION_CHANGE => {
            let locked = match wp.0 as u32 {
                WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT => Some(true),
                WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT => Some(false),
                _ => None,
            };
            if let Some(l) = locked {
                app(|a| {
                    a.away = l;
                    if l {
                        a.stop_saver();
                    } else {
                        a.forecast.wake();
                        a.tend_weather();
                    }
                    a.check();
                });
            }
        }
        WM_POWERBROADCAST => {
            if wp.0 as u32 == PBT_POWERSETTINGCHANGE && lp.0 != 0 {
                let s = &*(lp.0 as *const POWERBROADCAST_SETTING);
                if s.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                    let _ = PostMessageW(Some(h), MSG_SCREEN, WPARAM(s.Data[0] as usize), LPARAM(0));
                }
            } else {
                app(|a| {
                    a.battery = on_battery();
                    a.forecast.wake();
                    a.check();
                });
            }
            return LRESULT(1);
        }
        WM_ENDSESSION if wp.0 != 0 => {
            app(|a| a.save());
        }
        WM_DESTROY => {
            APP.with(|a| {
                let taken = a.try_borrow_mut().ok().and_then(|mut a| a.take());
                if let Some(mut a) = taken {
                    a.save();
                    a.tray(NIM_DELETE);
                    a.engine.stop();
                    for w in a.saver.take().map(|s| s.walls).unwrap_or_default() {
                        let _ = DestroyWindow(w.hwnd);
                    }
                    if let Some(s) = a.settings.take() {
                        let _ = DestroyWindow(s.ui.hwnd);
                    }
                    for w in &a.walls {
                        let _ = DestroyWindow(w.hwnd);
                    }
                    desktop::restore(&a.host);
                }
            });
            log!("avsluttet");
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {
            if app(|a| m == a.taskbar_created).unwrap_or(false) {
                app(|a| {
                    log!("oppgavelinjen ble laget på nytt");
                    a.tray(NIM_ADD);
                    a.arrange(true);
                });
                return LRESULT(0);
            }
        }
    }
    DefWindowProcW(h, m, wp, lp)
}

unsafe extern "system" fn settings_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ui = |f: &mut dyn FnMut(&mut Ui)| {
        app(|a| {
            if let Some(s) = &mut a.settings {
                f(&mut s.ui);
            }
        });
        let _ = InvalidateRect(Some(h), None, false);
    };
    let at = |u: &mut Ui| {
        u.input.x = (lp.0 & 0xFFFF) as i16 as f32 * 96.0 / u.dpi;
        u.input.y = (lp.0 >> 16 & 0xFFFF) as i16 as f32 * 96.0 / u.dpi;
    };
    let travel = |forward: bool| {
        ui(&mut |u| u.input.travel = Some(forward));
        let _ = UpdateWindow(h);
    };
    match m {
        WM_PAINT => {
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let _ = ValidateRect(Some(h), None);
            let actions = app(|a| {
                let mons = a.monitors();
                let infos = a.engine.info();
                let s = a.settings.as_mut()?;
                let before = a.cfg.clone();
                let mut v = View {
                    cfg: &mut a.cfg,
                    monitors: &mons,
                    why: &a.why,
                    infos: &infos,
                    thumbs: &mut s.pictures,
                    autostart: a.autostart,
                    installed: a.installed,
                    explore: a.explore.get_or_insert_with(|| Explore::new(&mons)),
                    net: &mut a.net,
                    clipper: &mut a.clipper,
                    msg_clip: MSG_CLIP,
                    msg_gsync: MSG_GSYNC,
                    place: a.engine.place(),
                    main: a.main,
                    msg: MSG_NET,
                    forecast: &mut a.forecast,
                    trial: &mut a.trial,
                };
                let tried = v.trial.map(|t| t.until);
                let acts = s.ui.frame(rc.right as u32, rc.bottom as u32, &mut v);
                let (again, soon, hand) = (s.ui.again, s.ui.soon, s.ui.hand);
                if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                    SetCursor(Some(c));
                }
                if let Some(sound) = s.ui.sound.take().filter(|_| a.cfg.sounds > 0) {
                    s.speaker.get_or_insert_with(Speaker::start).play(sound, a.cfg.sounds);
                }
                let stage = s.ui.stage.take();
                let trim = s.ui.trim.take();
                let retried = a.trial.map(|t| t.until) != tried || trim != a.trim;
                a.trim = trim;
                a.set_stage(stage);
                let watch = a.explore.as_ref().is_some_and(|e| e.watching());
                if watch != a.watching {
                    a.watching = watch;
                    let _ = if watch { AddClipboardFormatListener(h) } else { RemoveClipboardFormatListener(h) };
                }
                if retried {
                    a.check();
                }
                if a.cfg != before {
                    a.changed();
                } else if again {
                    a.repaint();
                } else if soon {
                    SetTimer(Some(h), T_SOON, 30, None);
                }
                Some(acts)
            });
            for a in actions.flatten().unwrap_or_default() {
                perform(a);
            }
            return LRESULT(0);
        }
        WM_TIMER if wp.0 == T_SOON => {
            let _ = KillTimer(Some(h), T_SOON);
            let _ = InvalidateRect(Some(h), None, false);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
            ui(&mut |u| at(u));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            ui(&mut |u| (u.input.x, u.input.y) = (-1.0, -1.0));
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            SetCapture(h);
            ui(&mut |u| {
                at(u);
                (u.input.down, u.input.pressed) = (true, true);
            });
            let _ = UpdateWindow(h);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            ui(&mut |u| {
                at(u);
                u.input.released = u.input.down;
                u.input.down = false;
            });
            let _ = UpdateWindow(h);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            ui(&mut |u| u.input.wheel += (wp.0 >> 16) as i16 as f32 / 120.0);
            return LRESULT(0);
        }
        // Sideknappene på musa. Som i en nettleser skjer det når knappen slippes.
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => return LRESULT(1),
        WM_XBUTTONUP => {
            travel((wp.0 >> 16) as u16 == XBUTTON2);
            return LRESULT(1);
        }
        // Noen mus og tastaturer sender kommandoen i stedet for knappen.
        WM_APPCOMMAND if matches!(lp.0 >> 16 & 0xFFF, 1 | 2) => {
            travel(lp.0 >> 16 & 0xFFF == 2);
            return LRESULT(1);
        }
        WM_SYSKEYDOWN if matches!(VIRTUAL_KEY(wp.0 as u16), VK_LEFT | VK_RIGHT) => {
            // Går videre til Windows etterpå, ellers åpner Alt menyen når den slippes.
            travel(wp.0 as u16 == VK_RIGHT.0);
        }
        WM_KEYDOWN if matches!(VIRTUAL_KEY(wp.0 as u16), VK_BROWSER_BACK | VK_BROWSER_FORWARD) => {
            travel(wp.0 as u16 == VK_BROWSER_FORWARD.0);
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let typing = app(|a| a.settings.as_ref().is_some_and(|s| s.ui.in_field)).unwrap_or(false);
            if typing {
                let edit = match (VIRTUAL_KEY(wp.0 as u16), ctrl) {
                    (VK_LEFT, _) => Some(Edit::Left),
                    (VK_RIGHT, _) => Some(Edit::Right),
                    (VK_HOME, _) => Some(Edit::Home),
                    (VK_END, _) => Some(Edit::End),
                    (VK_BACK, c) => Some(Edit::Back(c)),
                    (VK_DELETE, _) => Some(Edit::Delete),
                    (VK_A, true) => Some(Edit::All),
                    (VK_V, true) => clipboard().map(Edit::Insert),
                    _ => None,
                };
                let enter = wp.0 as u16 == VK_RETURN.0;
                if let Some(e) = edit {
                    let mut e = Some(e);
                    ui(&mut |u| u.input.edits.extend(e.take()));
                } else if enter {
                    ui(&mut |u| u.input.enter = true);
                }
                if !matches!(VIRTUAL_KEY(wp.0 as u16), VK_TAB | VK_ESCAPE) {
                    return LRESULT(0);
                }
            }
            if ctrl && wp.0 as u16 == VK_V.0 {
                let mut text = clipboard();
                ui(&mut |u| u.input.paste = text.take());
                return LRESULT(0);
            }
            let key = match VIRTUAL_KEY(wp.0 as u16) {
                VK_TAB => Some(Key::Tab(GetKeyState(VK_SHIFT.0 as i32) < 0)),
                VK_SPACE | VK_RETURN => Some(Key::Activate),
                VK_LEFT => Some(Key::Left),
                VK_RIGHT => Some(Key::Right),
                VK_UP => Some(Key::Up),
                VK_DOWN => Some(Key::Down),
                VK_ESCAPE => {
                    let back = app(|a| {
                        a.settings.as_mut().is_some_and(|s| s.ui.cancel_placing())
                            || match (&mut a.explore, &mut a.net) {
                                (Some(e), Some(n)) => e.close_view(n),
                                _ => false,
                            }
                            || a.stage.is_some() && a.trim.is_some() && {
                                if let (Some(c), Some(e)) = (&mut a.clipper, &mut a.explore) {
                                    c.close();
                                    e.cutter.clear();
                                }
                                true
                            }
                    });
                    if back == Some(true) {
                        let _ = InvalidateRect(Some(h), None, false);
                        return LRESULT(0);
                    }
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    None
                }
                _ => None,
            };
            if key.is_some() {
                ui(&mut |u| u.input.key = key);
                let _ = UpdateWindow(h);
            }
            return LRESULT(0);
        }
        WM_CHAR => {
            // Tegn utenfor det grunnleggende planet kommer i to deler.
            thread_local!(static HIGH: std::cell::Cell<u16> = const { std::cell::Cell::new(0) });
            let c = wp.0 as u16;
            if (0xD800..0xDC00).contains(&c) {
                HIGH.set(c);
            } else if c >= 32 && c != 127 {
                let s = String::from_utf16_lossy(&if (0xDC00..0xE000).contains(&c) { vec![HIGH.take(), c] } else { vec![c] });
                ui(&mut |u| {
                    if u.in_field {
                        u.input.edits.push(Edit::Insert(s.clone()));
                    }
                });
            }
            return LRESULT(0);
        }
        WM_CLIPBOARDUPDATE => {
            app(|a| a.look_for_key());
            return LRESULT(0);
        }
        WM_ACTIVATE if wp.0 & 0xFFFF != 0 => {
            app(|a| a.look_for_key());
        }
        WM_SETCURSOR if lp.0 as u32 & 0xFFFF == HTCLIENT => return LRESULT(1),
        WM_SIZE => {
            let dpi = GetDpiForWindow(h) as f32;
            ui(&mut |u| u.resize((lp.0 & 0xFFFF) as u32, (lp.0 >> 16 & 0xFFFF) as u32, dpi));
            return LRESULT(0);
        }
        WM_GETMINMAXINFO => {
            let k = GetDpiForWindow(h).max(96) as f32 / 96.0;
            let i = &mut *(lp.0 as *mut MINMAXINFO);
            i.ptMinTrackSize = POINT { x: (900.0 * k) as i32, y: (640.0 * k) as i32 };
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            return LRESULT(0);
        }
        WM_DROPFILES => {
            let d = HDROP(wp.0 as _);
            let mut files = Vec::new();
            for i in 0..DragQueryFileW(d, u32::MAX, None) {
                let mut b = vec![0u16; DragQueryFileW(d, i, None) as usize + 1];
                DragQueryFileW(d, i, Some(&mut b));
                files.push(sys::from_wide(&b));
            }
            DragFinish(d);
            app(|a| a.add(files));
            return LRESULT(0);
        }
        WM_DESTROY => {
            app(|a| {
                (a.settings, a.watching) = (None, false);
                a.set_stage(None);
                if let (Some(e), Some(n)) = (&mut a.explore, &mut a.net) {
                    e.thumbs.clear();
                    e.close_view(n);
                }
                a.sleep_net();
            });
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, m, wp, lp)
}

unsafe extern "system" fn saver_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => {
            let _ = ValidateRect(Some(h), None);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SETCURSOR => {
            SetCursor(None);
            return LRESULT(1);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_MOUSEWHEEL | WM_CLOSE => {
            if let Ok(main) = FindWindowW(MAIN, None) {
                let _ = PostMessageW(Some(main), MSG_WAKE, WPARAM(0), LPARAM(0));
            }
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, m, wp, lp)
}

/// Er den Motiv som kjører nå, eldre enn denne?
fn is_older() -> bool {
    unsafe {
        let Ok(h) = FindWindowW(MAIN, None) else { return false };
        let mut n = 0usize;
        // Svarer den ikke, lar vi den være.
        SendMessageTimeoutW(h, MSG_VERSION, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 3000, Some(&mut n)).0 != 0 && (n as u32) < install::number(install::VERSION)
    }
}

fn run() -> Result<()> {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let hidden = args.iter().any(|a| a == "--tray");
    let files: Vec<String> = args
        .into_iter()
        .filter(|a| !a.starts_with("--"))
        .map(|a| std::path::absolute(&a).map(|p| p.display().to_string()).unwrap_or(a))
        .collect();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Kjører vi allerede? Si fra til den, og avslutt.
        let mut lock = CreateMutexW(None, true, w!(r"Local\Motiv"))?;
        let mut taken = GetLastError() == ERROR_ALREADY_EXISTS;
        // En eldre utgave viker plassen for en nyere, så det holder å starte den nye.
        if taken && is_older() {
            if let Ok(h) = FindWindowW(MAIN, None) {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            for _ in 0..100 {
                let _ = CloseHandle(lock);
                std::thread::sleep(Duration::from_millis(50));
                lock = CreateMutexW(None, true, w!(r"Local\Motiv"))?;
                taken = GetLastError() == ERROR_ALREADY_EXISTS;
                if !taken {
                    break;
                }
            }
        }
        if taken {
            if let Ok(h) = FindWindowW(MAIN, None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let text: Vec<u16> = files.join("\n").encode_utf16().collect();
                let d = COPYDATASTRUCT { dwData: 1, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as _ };
                SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&d as *const _ as isize), SMTO_NORMAL, 3000, None);
            }
            return Ok(());
        }

        adopt::take_over();
        sys::log_open();
        log!("Motiv {}", env!("CARGO_PKG_VERSION"));
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        install::refresh();
        dark_menus();
        let own = std::fs::read(config_path()).ok().map(|b| Config::from_text(&String::from_utf8_lossy(&b)));
        let adopted = if own.is_none() { adopt::settings() } else { None };
        let first = adopted.is_some() || own.is_none();
        let fresh = own.is_none() && adopted.is_none();
        let mut cfg = own.or(adopted).unwrap_or_default();
        cfg.tour |= fresh;
        if !cfg.motifs {
            scenes::ALL.iter().for_each(|m| cfg.add(m.path));
            cfg.motifs = true;
        }
        lang::set_english(wants_english(&cfg));
        if first && std::fs::write(config_path(), cfg.to_text()).is_ok() {
            adopt::tidy();
        }
        sys::set_eco(cfg.eco);

        let inst = GetModuleHandleW(None)?;
        for (name, f) in [(MAIN, main_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (SETTINGS, settings_proc), (desktop::SAVER, saver_proc)] {
            let c = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(f),
                hInstance: inst.into(),
                hIcon: icon(1, GetSystemMetrics(SM_CXICON)),
                hIconSm: icon(1, GetSystemMetrics(SM_CXSMICON)),
                lpszClassName: name,
                ..Default::default()
            };
            RegisterClassExW(&c);
        }
        desktop::register();
        // Et skjult, vanlig vindu (ikke «message-only»), ellers får vi ikke kringkastede meldinger.
        let main = CreateWindowExW(WS_EX_TOOLWINDOW, MAIN, w!("Motiv"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
        let engine = Engine::start(main, MSG_INFO, MSG_READY)?;
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                main, cfg, engine, host: Host::Bottom, walls: Vec::new(), why: Vec::new(), scene: Scene::default(), away: false,
                screen_off: false, battery: on_battery(), settings: None, autostart: false, installed: false, rotate_at: None, host_tries: 15, explore: None, stage: None, net: None, clipper: None, trim: None, watching: false, trash: Vec::new(), forecast: Forecast::new(main, MSG_SKY), trial: None, saver: None, taskbar_created, lit: false, in_tray: false,
            })
        });
        app(|a| a.arrange(true));
        app(|a| a.in_tray = a.tray(NIM_ADD));
        if !files.is_empty() {
            app(|a| a.add(files.clone()));
        }
        app(|a| a.tend_weather());

        for (a, b) in [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
        ] {
            SetWinEventHook(a, b, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        // Hendelsene over tar det meste; denne fanger resten. Windows får slå
        // den sammen med andre timere, så prosessoren slipper ekstra vekkinger.
        SetCoalescableTimer(Some(main), T_TICK, 1000, None, 250);
        let _ = WTSRegisterSessionNotification(main, NOTIFY_FOR_THIS_SESSION);
        let _ = RegisterPowerSettingNotification(HANDLE(main.0), &GUID_CONSOLE_DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);

        log!("klar på {} ms", started.elapsed().as_millis());
        if !hidden {
            open_settings();
            log!("vindu åpnet etter {} ms", started.elapsed().as_millis());
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

fn main() {
    #[cfg(feature = "selftest")]
    if std::env::args().nth(1).is_some_and(|a| a == "--flow" || a == "--scene") {
        return selftest::run();
    }
    if let Some(code) = gsync::errand() {
        std::process::exit(code);
    }
    if let Some(id) = std::env::args().find_map(|a| a.strip_prefix("--after=")?.parse().ok()) {
        unsafe {
            use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
            if let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, id) {
                WaitForSingleObject(p, 10_000);
                let _ = CloseHandle(p);
            }
        }
    }
    if let Err(e) = run() {
        log!("stoppet: {e}");
    }
}
