//! Et lite grensesnitt tegnet med Direct2D. Hele vinduet tegnes på nytt når noe
//! skjer, og aldri ellers. Når det lukkes, frigjøres alt.

use crate::config::*;
use crate::desktop::Monitor;
use crate::engine::{is_still, is_video, Info};
use crate::geometry::Why;
use crate::lang::percent;
use crate::forecast::Forecast;
use crate::scenes;
use crate::sound::Sound;
use crate::still::Pixels;
use crate::sys::{out, proc, wide};
use crate::trail::{Place, Trail};
use crate::t;
use std::collections::HashMap;
use std::time::Instant;
use std::ffi::c_void;
use windows::core::{Result, GUID, HRESULT, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_numerics::{Matrix3x2, Vector2};

mod clip;
mod explore;
mod mood;
mod tour;
pub use explore::{Explore, Saved};
pub use mood::{Placing, Trial};

type Color = [f32; 4];

const fn rgb(hex: u32) -> Color {
    [(hex >> 16 & 255) as f32 / 255.0, (hex >> 8 & 255) as f32 / 255.0, (hex & 255) as f32 / 255.0, 1.0]
}
const fn white(a: f32) -> Color {
    [1.0, 1.0, 1.0, a]
}

pub const BG: u32 = 0x1D1315;
const BODY: Color = rgb(BG);
const RAIL: Color = rgb(0x140C0E);
const CARD: Color = rgb(0x2B1C1F);
const CONTROL: Color = rgb(0x352529);
const CONTROL_HOT: Color = rgb(0x443136);
const LINE: Color = rgb(0x38262A);
const TEXT: Color = rgb(0xF4E9DE);
const MUTED: Color = rgb(0xC4B1AB);
const ERROR: Color = rgb(0xFFA79A);
const AMBER: Color = rgb(0xFFC46B);
const ON_AMBER: Color = rgb(0x2B1408);
const RED: Color = rgb(0xC23645);
const RED_HOT: Color = rgb(0xD44A58);
/// Rammene i merket, utenfra og inn: spiller, og på pause
const LIT: [Color; 4] = [rgb(0x8F2231), rgb(0xC23645), rgb(0xF07A45), rgb(0xFFE3AE)];
const DIM: [Color; 4] = [rgb(0x46161E), rgb(0x5F1A24), rgb(0x7B2230), rgb(0x3A0F17)];
const OX: Color = rgb(0x3A0F17);

/// Mørkt slør over et bilde
const fn shade(a: f32) -> Color {
    [0.078, 0.043, 0.051, a]
}

/// Nøkkelen til sidebyttet
const TURN: u64 = 1;
const PILL: u64 = 2;

/// Avstanden mellom kolonnene på innstillingssidene
const COLUMN: f32 = 64.0;

const REGULAR: i32 = 400;
const SEMIBOLD: i32 = 600;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

const fn r(x: f32, y: f32, w: f32, h: f32) -> R {
    R { x, y, w, h }
}

impl R {
    fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
    fn inset(&self, d: f32) -> R {
        r(self.x + d, self.y + d, self.w - 2.0 * d, self.h - 2.0 * d)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Key {
    Tab(bool),
    Activate,
    Left,
    Right,
    Up,
    Down,
}

/// Redigering i et tekstfelt
pub enum Edit {
    Insert(String),
    Left,
    Right,
    Home,
    End,
    Back(bool),
    Delete,
    All,
}

/// Et tekstfelt på én linje.
#[derive(Default)]
pub struct Field {
    pub text: String,
    at: usize,
    all: bool,
}

impl Field {
    fn set(&mut self, s: &str) {
        *self = Field { text: s.into(), at: s.len(), all: false };
    }

    fn step(&self, forward: bool) -> usize {
        if forward {
            self.text[self.at..].chars().next().map_or(self.at, |c| self.at + c.len_utf8())
        } else {
            self.text[..self.at].chars().next_back().map_or(0, |c| self.at - c.len_utf8())
        }
    }

    /// Returnerer om teksten ble endret.
    fn edit(&mut self, e: Edit) -> bool {
        let all = std::mem::take(&mut self.all) && !self.text.is_empty();
        let before = self.text.clone();
        match e {
            Edit::All => self.all = true,
            Edit::Left => self.at = if all { 0 } else { self.step(false) },
            Edit::Right => self.at = if all { self.text.len() } else { self.step(true) },
            Edit::Home => self.at = 0,
            Edit::End => self.at = self.text.len(),
            Edit::Back(_) | Edit::Delete if all => self.set(""),
            Edit::Back(word) => {
                let mut to = self.step(false);
                if word {
                    let head = self.text[..self.at].trim_end();
                    to = head.rfind(' ').map_or(0, |i| i + 1);
                }
                self.text.replace_range(to..self.at, "");
                self.at = to;
            }
            Edit::Delete => {
                let to = self.step(true);
                self.text.replace_range(self.at..to, "");
            }
            Edit::Insert(s) => {
                if all {
                    self.set("");
                }
                let s: String = s.chars().filter(|c| !c.is_control()).take(200usize.saturating_sub(self.text.chars().count())).collect();
                self.text.insert_str(self.at, &s);
                self.at += s.len();
            }
        }
        self.text != before
    }
}

#[derive(Default)]
pub struct Input {
    pub edits: Vec<Edit>,
    pub enter: bool,
    pub x: f32,
    pub y: f32,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub wheel: f32,
    pub key: Option<Key>,
    /// Tilbake (false) eller fram (true), fra sideknappene på musa
    pub travel: Option<bool>,
    /// Limt inn utenfor et tekstfelt
    pub paste: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    AddFiles,
    OpenFolder,
    /// Mappen med det som er lastet ned
    OpenLibrary,
    /// Fjern verktøyene til YouTube-klipp
    DropTools,
    Quit,
    /// Avslutt, og start på nytt med vinduet åpent
    Restart,
    Autostart(bool),
    /// Legg Motiv i Start-menyen, eller ta det bort
    Menu(bool),
    /// Siste steg i guiden
    Settle { menu: bool, auto: bool },
    /// Åpne en side i nettleseren
    Open(String),
    /// Søk når brukeren har tatt en liten pause i skrivingen
    SearchSoon,
    /// Slett en fil vi selv lastet ned
    Delete(String),
    /// Hent miniatyrene på nytt
    Thumbs,
    /// Finn stedet når brukeren har tatt en liten pause i skrivingen
    PlaceSoon,
    /// Vis skjermspareren nå
    Saver,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Wallpapers,
    Explore,
    Weather,
    Playback,
    Saver,
    System,
}

pub enum Thumb {
    Waiting,
    Failed,
    Ready(Pixels, Option<ID2D1Bitmap>),
}

/// Det grensesnittet trenger å vite om resten av programmet.
pub struct View<'a> {
    pub cfg: &'a mut Config,
    pub monitors: &'a [Monitor],
    pub why: &'a [Why],
    pub infos: &'a [Info],
    pub thumbs: &'a mut HashMap<String, Thumb>,
    pub autostart: bool,
    pub installed: bool,
    pub explore: &'a mut Explore,
    pub net: &'a mut Option<crate::net::Net>,
    pub clipper: &'a mut Option<crate::clip::Clipper>,
    pub msg_clip: u32,
    pub msg_gsync: u32,
    /// Hvor i videoen klippingen er (100 ns)
    pub place: i64,
    pub main: HWND,
    pub msg: u32,
    pub forecast: &'a mut Forecast,
    pub trial: &'a mut Option<Trial>,
}

/// Noe som skal spille inni vinduet: fil, plass i skjermpiksler, og om været skal med.
pub type StageWish = (String, crate::geometry::Rect, bool);

pub struct Ui {
    pub hwnd: HWND,
    fac: ID2D1Factory,
    dw: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    formats: HashMap<(u32, i32, i32), IDWriteTextFormat>,
    /// Navnetrekket som kurver
    wordmark: Option<ID2D1PathGeometry>,
    font: Vec<u16>,
    pub dpi: f32,
    /// Skaleringen Windows ber om. `dpi` er den ganget med vår egen forstørrelse.
    base: f32,
    /// Er det plass til to kolonner på innstillingssidene?
    two: bool,
    /// Bredden på den høyre av dem
    right: f32,
    pub input: Input,
    accent: Color,
    on_accent: Color,
    id: u32,
    active: Option<u32>,
    focus: Option<u32>,
    show_focus: bool,
    page: Page,
    pub monitor: String,
    /// Skal valget bare gjelde `monitor`, selv om skjermene ellers viser det samme?
    single: bool,
    trail: Trail<Page>,
    /// Bakgrunnen brukeren er i ferd med å fjerne, og om spørsmålet står på flisen
    confirm: Option<(String, bool)>,
    /// Skriver brukeren i et tekstfelt?
    pub in_field: bool,
    /// Rulling: hovedflaten, og feltet til høyre
    scroll: [f32; 2],
    content: [f32; 2],
    pane: usize,
    clip: Option<R>,
    pub hand: bool,
    pub again: bool,
    /// Bare strekene i tidslinjen flytter seg, så det haster ikke med neste bilde
    pub soon: bool,
    actions: Vec<Action>,
    /// Lyden til det som skjedde i dette bildet
    pub sound: Option<Sound>,
    pub stage: Option<StageWish>,
    /// Utsnittet forhåndsvisningen skal holde seg i, og om den spiller
    pub trim: Option<(crate::engine::Trim, bool)>,
    pub placing: Placing,
    pub tour: tour::Tour,
    /// Verdier som er i bevegelse
    moving: HashMap<u64, f32>,
    motion: bool,
    /// Lar Windows programmer bevege på seg?
    allowed: bool,
    clock: Instant,
    born: Instant,
    /// Sekunder siden forrige bilde
    dt: f32,
    /// Hvilken vei siden glir inn
    way: f32,
    /// Hvor langt innholdet er forskjøvet akkurat nå
    shift: f32,
}

/// Nøkkel til noe som beveger seg
fn key(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Innstillingen «Vis animasjoner» i Windows
fn windows_moves() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut on = windows::core::BOOL(1);
    unsafe {
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
    on.as_bool()
}

/// Utgaven, og skjermkortet som tegner. Det siste er det første å se etter når noe hakker.
fn edition() -> String {
    let v = t!("Versjon {}", "Version {}", env!("CARGO_PKG_VERSION"));
    let card = crate::gpu::NAME.lock().unwrap().clone();
    if card.is_empty() { v } else { t!("{v}, tegner på {card}", "{v}, drawing on {card}",) }
}

fn file_name(path: &str) -> &str {
    if let Some(t) = scenes::title(path) {
        return t;
    }
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    name.rsplit_once('.').map(|(n, _)| n).filter(|n| !n.is_empty()).unwrap_or(name)
}

/// Lager kurver av en enkel SVG-bane (M, L, Q, C og Z med hele tall).
unsafe fn outline(fac: &ID2D1Factory, path: &str) -> Result<ID2D1PathGeometry> {
    let g = fac.CreatePathGeometry()?;
    let sink = g.Open()?;
    sink.SetFillMode(D2D1_FILL_MODE_WINDING);
    let mut words = path.split_ascii_whitespace();
    while let Some(c) = words.next() {
        let mut p = || Vector2 { X: words.next().and_then(|v| v.parse().ok()).unwrap_or(0.0), Y: words.next().and_then(|v| v.parse().ok()).unwrap_or(0.0) };
        match c {
            "M" => sink.BeginFigure(p(), D2D1_FIGURE_BEGIN_FILLED),
            "L" => sink.AddLine(p()),
            "Q" => sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(), point2: p() }),
            "C" => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(), point2: p(), point3: p() }),
            _ => sink.EndFigure(D2D1_FIGURE_END_CLOSED),
        }
    }
    sink.Close()?;
    Ok(g)
}

/// I et stort vindu vokser alt litt, så innholdet følger med plassen.
fn zoom(w: u32, h: u32, dpi: f32) -> f32 {
    let k = 96.0 / dpi;
    let room = (w as f32 * k / 1060.0).min(h as f32 * k / 660.0).max(1.0);
    let z = (1.0 + (room - 1.0) * 0.4).min(2.0);
    (z * 20.0).round() / 20.0
}

impl Ui {
    pub fn new(hwnd: HWND, dpi: f32) -> Result<Ui> {
        unsafe {
            type D2dCreate = unsafe extern "system" fn(i32, *const GUID, *const c_void, *mut *mut c_void) -> HRESULT;
            type DwCreate = unsafe extern "system" fn(i32, *const GUID, *mut *mut c_void) -> HRESULT;
            let d2d: D2dCreate = proc("d2d1.dll", b"D2D1CreateFactory\0")?;
            let dwc: DwCreate = proc("dwrite.dll", b"DWriteCreateFactory\0")?;
            let fac: ID2D1Factory = out(|i, p| d2d(0, i, std::ptr::null(), p))?;
            let dw: IDWriteFactory = out(|i, p| dwc(0, i, p))?;
            let mut font = wide("Segoe UI");
            let mut fonts = None;
            dw.GetSystemFontCollection(&mut fonts, false)?;
            if let Some(f) = fonts {
                for name in ["Segoe UI Variable Text", "Segoe UI", "Open Sans", "Tahoma"] {
                    let w = wide(name);
                    let (mut i, mut ok) = (0, false.into());
                    if f.FindFamilyName(PCWSTR(w.as_ptr()), &mut i, &mut ok).is_ok() && ok.as_bool() {
                        font = w;
                        break;
                    }
                }
            }
            let (accent, on_accent) = (AMBER, ON_AMBER);
            Ok(Ui {
                hwnd, fac, dw, rt: None, brush: None, formats: HashMap::new(), wordmark: None, font, dpi, base: dpi, two: false, right: 0.0, input: Input::default(), accent, on_accent,
                id: 0, active: None, focus: None, show_focus: false, page: Page::Wallpapers, monitor: String::new(), single: false, trail: Trail::new(), confirm: None, in_field: false, scroll: [0.0; 2],
                content: [0.0; 2], pane: 0, clip: None, hand: false, again: false, soon: false, actions: Vec::new(), sound: None, stage: None, trim: None, placing: Placing::default(), tour: Default::default(),
                moving: HashMap::new(), motion: true, allowed: windows_moves(), clock: Instant::now(), born: Instant::now(), dt: 0.0, way: 0.0, shift: 0.0,
            })
        }
    }

    pub fn resize(&mut self, w: u32, h: u32, dpi: f32) {
        self.base = dpi;
        self.dpi = dpi * zoom(w, h, dpi);
        if let Some(rt) = &self.rt {
            unsafe {
                rt.SetDpi(self.dpi, self.dpi);
                let _ = rt.Resize(&D2D_SIZE_U { width: w.max(1), height: h.max(1) });
            }
        }
    }

    // ---- Tegning ----

    fn target(&mut self, w: u32, h: u32) -> Result<ID2D1HwndRenderTarget> {
        if self.rt.is_none() {
            let p = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: self.dpi,
                dpiY: self.dpi,
                ..Default::default()
            };
            let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U { width: w.max(1), height: h.max(1) },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            unsafe {
                let rt = self.fac.CreateHwndRenderTarget(&p, &hp)?;
                self.brush = Some(rt.CreateSolidColorBrush(&D2D1_COLOR_F::default(), None)?);
                self.rt = Some(rt);
            }
        }
        Ok(self.rt.clone().unwrap())
    }

    fn paint(&self, c: Color) -> (&ID2D1HwndRenderTarget, &ID2D1SolidColorBrush) {
        let b = self.brush.as_ref().unwrap();
        unsafe { b.SetColor(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a: c[3] }) };
        (self.rt.as_ref().unwrap(), b)
    }

    fn fill(&self, a: R, radius: f32, c: Color) {
        let (rt, b) = self.paint(c);
        unsafe { rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a.d2d(), radiusX: radius, radiusY: radius }, b) }
    }

    fn stroke(&self, a: R, radius: f32, c: Color, width: f32) {
        let (rt, b) = self.paint(c);
        let a = a.inset(width / 2.0);
        unsafe { rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a.d2d(), radiusX: radius, radiusY: radius }, b, width, None) }
    }

    fn line(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color, width: f32) {
        let (rt, b) = self.paint(c);
        unsafe { rt.DrawLine(Vector2 { X: x0, Y: y0 }, Vector2 { X: x1, Y: y1 }, b, width, None) }
    }

    fn dot(&self, x: f32, y: f32, radius: f32, c: Color) {
        let (rt, b) = self.paint(c);
        unsafe { rt.FillEllipse(&D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius }, b) }
    }

    /// `align`: 0 venstre, 1 midt, 2 høyre. Én linje med ellipse når det ikke er plass.
    fn format(&mut self, size: f32, weight: i32, align: i32) -> Option<IDWriteTextFormat> {
        let key = ((size * 10.0) as u32, weight, align);
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        unsafe {
            let f = self
                .dw
                .CreateTextFormat(
                    PCWSTR(self.font.as_ptr()), None, DWRITE_FONT_WEIGHT(weight), DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL, size, windows::core::w!("nb-no"),
                )
                .ok()?;
            let _ = f.SetTextAlignment([DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_TRAILING][(align % 10) as usize]);
            if align < 10 {
                let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                    let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
                    let _ = f.SetTrimming(&t, &sign);
                }
            }
            self.formats.insert(key, f.clone());
            Some(f)
        }
    }

    fn text(&mut self, a: R, s: &str, size: f32, weight: i32, c: Color, align: i32) {
        let Some(f) = self.format(size, weight, align) else { return };
        let w: Vec<u16> = s.encode_utf16().collect();
        let (rt, b) = self.paint(c);
        unsafe { rt.DrawText(&w, &f, &a.d2d(), b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL) }
    }

    fn layout(&mut self, s: &str, size: f32, weight: i32, align: i32, width: f32) -> Option<IDWriteTextLayout> {
        let f = self.format(size, weight, align)?;
        let w: Vec<u16> = s.encode_utf16().collect();
        unsafe { self.dw.CreateTextLayout(&w, &f, width, 1000.0).ok() }
    }

    fn width(&mut self, s: &str, size: f32, weight: i32) -> f32 {
        let mut m = DWRITE_TEXT_METRICS::default();
        if let Some(l) = self.layout(s, size, weight, 0, 4000.0) {
            unsafe {
                let _ = l.GetMetrics(&mut m);
            }
        }
        m.widthIncludingTrailingWhitespace.ceil()
    }

    /// Tekst over flere linjer. Returnerer høyden.
    fn para(&mut self, x: f32, y: f32, w: f32, s: &str, size: f32, c: Color, align: i32) -> f32 {
        let Some(l) = self.layout(s, size, REGULAR, 10 + align, w) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        let (rt, b) = self.paint(c);
        unsafe {
            let _ = l.GetMetrics(&mut m);
            rt.DrawTextLayout(Vector2 { X: x, Y: y }, &l, b, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        m.height
    }

    /// Fyller `a` med miniatyren, beskåret som på skjermen.
    fn picture(&self, a: R, radius: f32, path: &str, thumbs: &mut HashMap<String, Thumb>) -> bool {
        let rt = self.rt.as_ref().unwrap();
        let Some(Thumb::Ready(p, bmp)) = thumbs.get_mut(path) else { return false };
        unsafe {
            if bmp.is_none() {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                *bmp = rt.CreateBitmap(D2D_SIZE_U { width: p.w, height: p.h }, Some(p.px.as_ptr() as _), p.w * 4, &props).ok();
            }
            let Some(b) = bmp else { return false };
            let k = (a.w / p.w as f32).max(a.h / p.h as f32);
            let m = Matrix3x2 {
                M11: k, M12: 0.0, M21: 0.0, M22: k,
                M31: a.x + (a.w - p.w as f32 * k) / 2.0,
                M32: a.y + (a.h - p.h as f32 * k) / 2.0,
            };
            let bp = D2D1_BITMAP_BRUSH_PROPERTIES {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            };
            let pr = D2D1_BRUSH_PROPERTIES { opacity: 1.0, transform: m };
            let Ok(brush) = rt.CreateBitmapBrush(&*b, Some(&bp), Some(&pr)) else { return false };
            rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: a.d2d(), radiusX: radius, radiusY: radius }, &brush);
        }
        // Bildet ligger på skjermkortet nå; kopien i minnet trengs ikke.
        p.px = Vec::new();
        true
    }

    // ---- Bevegelse ----

    /// Nærmer seg `to` jevnt og mykt. Kan snu når som helst. `least` er når det er framme.
    fn glide(&mut self, key: u64, to: f32, secs: f32, least: f32) -> f32 {
        let (dt, still) = (self.dt, !self.motion || !self.allowed);
        let v = self.moving.entry(key).or_insert(to);
        if *v != to {
            *v += (to - *v) * (1.0 - (-dt * 4.5 / secs).exp());
            if still || (to - *v).abs() < least {
                *v = to;
            } else {
                self.again = true;
            }
        }
        *v
    }

    /// Fra 0 til 1 og tilbake
    fn ease(&mut self, key: u64, on: bool, secs: f32) -> f32 {
        self.glide(key, on as u32 as f32, secs, 0.01)
    }

    /// Innholdet toner inn på nytt. `way` er hvilken vei det glir: 1 nedenfra, -1 ovenfra, 0 står stille.
    fn turn(&mut self, way: f32) {
        self.moving.insert(TURN, 1.0);
        self.way = way;
    }

    /// Er sidebyttet ferdig?
    fn settled(&self) -> bool {
        self.moving.get(&TURN).is_none_or(|v| *v == 0.0)
    }

    fn move_by(&self, y: f32) {
        unsafe { self.rt.as_ref().unwrap().SetTransform(&Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: y }) }
    }

    // ---- Kontroller ----

    fn hot(&self, a: R) -> bool {
        let (x, y) = (self.input.x, self.input.y);
        a.has(x, y) && self.clip.is_none_or(|c| c.has(x, y))
    }

    /// Felles oppførsel: (id, peker over, trykket). Virker med mus og tastatur.
    fn press(&mut self, a: R) -> (u32, bool, bool) {
        self.id += 1;
        let id = self.id;
        let hot = self.hot(a) && self.active.is_none_or(|i| i == id);
        if hot {
            self.hand = true;
        }
        if hot && self.input.pressed {
            self.active = Some(id);
            self.focus = Some(id);
            self.show_focus = false;
        }
        let mut hit = hot && self.input.released && self.active == Some(id);
        if self.focus == Some(id) && self.input.key == Some(Key::Activate) {
            self.input.key = None;
            hit = true;
        }
        if hit {
            self.again = true;
            self.sound = self.sound.or(Some(Sound::Pick));
        }
        (id, hot, hit)
    }

    fn ring(&self, id: u32, a: R, radius: f32) {
        if self.show_focus && self.focus == Some(id) {
            self.stroke(a.inset(-3.0), radius + 3.0, TEXT, 2.0);
        }
    }

    fn button(&mut self, a: R, label: &str, primary: bool) -> bool {
        let (id, hot, hit) = self.press(a);
        let (bg, fg) = match (primary, hot) {
            (true, false) => (self.accent, self.on_accent),
            (true, true) => ([self.accent[0], self.accent[1], self.accent[2], 0.88], self.on_accent),
            (false, false) => (CONTROL, TEXT),
            (false, true) => (CONTROL_HOT, TEXT),
        };
        self.fill(a, 6.0, bg);
        self.text(a.inset(6.0), label, 13.0, if primary { SEMIBOLD } else { REGULAR }, fg, 1);
        self.ring(id, a, 6.0);
        hit
    }

    /// Tekstfelt. Med `search` får det forstørrelsesglass og tømmeknapp. Returnerer om teksten ble endret.
    fn field(&mut self, a: R, f: &mut Field, hint: &str, search: bool) -> bool {
        let mut changed = false;
        let tx = a.x + if search { 40.0 } else { 12.0 };
        let clear = r(a.x + a.w - 38.0, a.y, 38.0, a.h);
        let tw = a.x + a.w - tx - if search { 40.0 } else { 12.0 };
        let cross = search && !f.text.is_empty();
        let on_clear = cross && self.hot(clear);
        if self.input.pressed {
            self.in_field = self.hot(a);
        }
        let (hand, sound) = (self.hand, self.sound);
        let (id, _, _) = self.press(a);
        (self.hand, self.sound) = (hand || on_clear, sound);
        if matches!(self.input.key, Some(Key::Tab(_))) && self.in_field {
            self.in_field = false;
        }
        if self.in_field {
            self.focus = Some(id);
            self.show_focus = false;
        }
        for e in std::mem::take(&mut self.input.edits) {
            if self.in_field {
                changed |= f.edit(e);
            }
        }
        let caret = self.width(&f.text[..f.at], 14.0, REGULAR);
        let shift = (caret - tw + 4.0).max(0.0);
        if self.input.pressed && self.hot(a) {
            if on_clear {
                f.set("");
                changed = true;
            } else {
                let want = self.input.x - tx + shift;
                let mut best = (f32::MAX, 0);
                for i in f.text.char_indices().map(|c| c.0).chain([f.text.len()]) {
                    let d = (self.width(&f.text[..i], 14.0, REGULAR) - want).abs();
                    if d < best.0 {
                        best = (d, i);
                    }
                }
                (f.at, f.all) = (best.1, false);
            }
            self.again = true;
        }
        self.fill(a, 7.0, CONTROL);
        if self.in_field {
            self.stroke(a, 6.5, self.accent, 1.5);
        }
        if search {
            let (cx, cy) = (a.x + 20.0, a.y + a.h / 2.0 - 1.5);
            let (rt, b) = self.paint(MUTED);
            unsafe { rt.DrawEllipse(&D2D1_ELLIPSE { point: Vector2 { X: cx - 1.0, Y: cy }, radiusX: 5.5, radiusY: 5.5 }, b, 1.6, None) };
            self.line(cx + 3.0, cy + 4.0, cx + 7.0, cy + 8.0, MUTED, 1.8);
        }
        if cross {
            let (cx, cy, c) = (clear.x + 18.0, a.y + a.h / 2.0, if on_clear { TEXT } else { MUTED });
            self.line(cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, c, 1.6);
            self.line(cx - 4.5, cy + 4.5, cx + 4.5, cy - 4.5, c, 1.6);
        }
        let rt = self.rt.clone().unwrap();
        unsafe { rt.PushAxisAlignedClip(&r(tx - 1.0, a.y, tw + 3.0, a.h).d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        if f.text.is_empty() {
            self.text(r(tx, a.y, tw, a.h), hint, 14.0, REGULAR, MUTED, 0);
        } else {
            let full = self.width(&f.text, 14.0, REGULAR);
            if f.all && self.in_field {
                self.fill(r(tx - shift, a.y + 9.0, full, a.h - 18.0), 2.0, [self.accent[0], self.accent[1], self.accent[2], 0.4]);
            }
            self.text(r(tx - shift, a.y, full + 20.0, a.h), &f.text, 14.0, REGULAR, TEXT, 0);
        }
        if self.in_field && !f.all {
            let x = tx - shift + self.width(&f.text[..f.at], 14.0, REGULAR);
            self.fill(r(x, a.y + 11.0, 1.5, a.h - 22.0), 0.0, TEXT);
        }
        unsafe { rt.PopAxisAlignedClip() };
        changed
    }

    /// Knapp som fjerner noe: rødlig, med søppelbøtte.
    fn danger(&mut self, a: R, label: &str, sure: bool) -> bool {
        let (id, hot, hit) = self.press(a);
        let ink = if sure { rgb(0x2A0E0A) } else { ERROR };
        if sure {
            self.fill(a, 6.0, if hot { rgb(0xFFB3A8) } else { ERROR });
        } else {
            self.fill(a, 6.0, [ERROR[0], ERROR[1], ERROR[2], if hot { 0.24 } else { 0.13 }]);
            self.stroke(a, 5.5, [ERROR[0], ERROR[1], ERROR[2], 0.55], 1.0);
        }
        let w = self.width(label, 13.0, SEMIBOLD);
        let x = a.x + (a.w - w - 21.0) / 2.0;
        self.bin(x + 7.0, a.y + a.h / 2.0, ink);
        self.text(r(x + 21.0, a.y, w + 4.0, a.h), label, 13.0, SEMIBOLD, ink, 0);
        self.ring(id, a, 6.0);
        hit
    }

    fn bin(&self, x: f32, y: f32, c: Color) {
        self.line(x - 6.0, y - 4.0, x + 6.0, y - 4.0, c, 1.5);
        self.line(x - 2.0, y - 6.2, x + 2.0, y - 6.2, c, 1.5);
        self.line(x - 4.5, y - 4.0, x - 3.8, y + 6.0, c, 1.5);
        self.line(x + 4.5, y - 4.0, x + 3.8, y + 6.0, c, 1.5);
        self.line(x - 3.8, y + 6.0, x + 3.8, y + 6.0, c, 1.5);
        self.line(x, y - 1.5, x, y + 3.5, c, 1.3);
    }

    fn arrow_down(&self, x: f32, y: f32, c: Color) {
        self.line(x, y - 6.0, x, y + 2.5, c, 1.8);
        self.line(x - 3.8, y - 1.2, x, y + 2.8, c, 1.8);
        self.line(x + 3.8, y - 1.2, x, y + 2.8, c, 1.8);
        self.line(x - 5.5, y + 6.0, x + 5.5, y + 6.0, c, 1.8);
    }

    fn chevron(&self, x: f32, y: f32, right: bool, c: Color) {
        let d = if right { 3.0 } else { -3.0 };
        self.line(x - d, y - 5.5, x + d, y, c, 2.0);
        self.line(x + d, y, x - d, y + 5.5, c, 2.0);
    }

    /// Rund knapp uten innhold. Returnerer (peker over, trykket).
    fn round(&mut self, x: f32, y: f32, radius: f32, c: Color, hot_c: Color) -> (bool, bool) {
        let a = r(x - radius, y - radius, radius * 2.0, radius * 2.0);
        let (id, hot, hit) = self.press(a);
        self.dot(x, y, radius, if hot { hot_c } else { c });
        self.ring(id, a, radius);
        (hot, hit)
    }

    /// `name` skiller bryterne fra hverandre når de beveger seg.
    fn toggle(&mut self, x: f32, y: f32, name: &str, on: &mut bool) -> bool {
        let a = r(x, y, 40.0, 22.0);
        let (id, hot, hit) = self.press(a);
        if hit {
            *on = !*on;
            self.sound = Some(if *on { Sound::On } else { Sound::Off });
        }
        let t = self.ease(key(name) ^ 0x70, *on, 0.16);
        self.fill(a, 11.0, mix(if hot { CONTROL_HOT } else { CONTROL }, self.accent, t));
        if t < 1.0 {
            self.stroke(a, 10.5, white(0.35 * (1.0 - t)), 1.0);
        }
        self.dot(x + 11.0 + 18.0 * t, y + 11.0, 6.0 + t, mix(MUTED, self.on_accent, t));
        self.ring(id, a, 11.0);
        hit
    }

    fn segments_width(&mut self, labels: &[&str]) -> f32 {
        labels.iter().map(|l| self.width(l, 13.0, REGULAR) + 26.0).sum::<f32>() + 6.0
    }

    /// Valg side om side. Med `full` fordeles bredden likt.
    fn segments(&mut self, x: f32, y: f32, labels: &[&str], at: &mut usize, full: Option<f32>) -> bool {
        let total = full.unwrap_or_else(|| self.segments_width(labels));
        self.fill(r(x, y, total, 34.0), 7.0, CONTROL);
        let mut changed = false;
        // Feltet som markerer valget, glir dit valget er.
        let mut spans = Vec::with_capacity(labels.len());
        let mut cx = x + 3.0;
        for l in labels {
            let w = match full {
                Some(f) => (f - 6.0) / labels.len() as f32,
                None => self.width(l, 13.0, REGULAR) + 26.0,
            };
            spans.push(r(cx, y + 3.0, w, 28.0));
            cx += w;
        }
        let mut states = Vec::with_capacity(labels.len());
        for (i, a) in spans.iter().enumerate() {
            let (id, hot, hit) = self.press(*a);
            if hit && *at != i {
                *at = i;
                changed = true;
            }
            states.push((id, hot));
        }
        if let Some(a) = spans.get(*at) {
            for (s, h) in spans.iter().zip(&states) {
                if h.1 && s != a {
                    self.fill(*s, 5.0, CONTROL_HOT);
                }
            }
            let k = labels.iter().fold(0x5E, |h, l| key(l) ^ h);
            // Plassen huskes i forhold til feltet selv, så den ikke glir når siden rulles.
            let from = self.glide(k, a.x - x, 0.18, 0.25);
            let wide = self.glide(k ^ 1, a.w, 0.18, 0.25);
            self.fill(r(x + from, a.y, wide, a.h), 5.0, self.accent);
        } else {
            for (s, h) in spans.iter().zip(&states) {
                if h.1 {
                    self.fill(*s, 5.0, CONTROL_HOT);
                }
            }
        }
        for ((i, l), (a, (id, _))) in labels.iter().enumerate().zip(spans.iter().zip(states)) {
            let on = *at == i;
            self.text(*a, l, 13.0, if on { SEMIBOLD } else { REGULAR }, if on { self.on_accent } else { TEXT }, 1);
            self.ring(id, *a, 5.0);
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn slider(&mut self, x: f32, y: f32, w: f32, label: &str, shown: &str, v: &mut f32, lo: f32, hi: f32, step: f32) -> bool {
        self.text(r(x, y, w * 0.65, 20.0), label, 13.0, REGULAR, TEXT, 0);
        self.text(r(x + w * 0.5, y, w * 0.5, 20.0), shown, 13.0, REGULAR, MUTED, 2);
        let a = r(x, y + 20.0, w, 22.0);
        let sound = self.sound;
        let (id, hot, _) = self.press(a);
        self.sound = sound;
        let old = *v;
        let (x0, len) = (x + 8.0, w - 16.0);
        if self.active == Some(id) && self.input.down {
            let t = ((self.input.x - x0) / len).clamp(0.0, 1.0);
            *v = lo + (hi - lo) * t;
        }
        if self.focus == Some(id) {
            let d = match self.input.key {
                Some(Key::Left | Key::Down) => -step,
                Some(Key::Right | Key::Up) => step,
                _ => 0.0,
            };
            if d != 0.0 {
                self.input.key = None;
                *v += d;
            }
        }
        *v = ((*v / step).round() * step).clamp(lo, hi);
        let t = (*v - lo) / (hi - lo);
        let cy = a.y + 11.0;
        self.fill(r(x0, cy - 2.0, len, 4.0), 2.0, white(0.16));
        self.fill(r(x0, cy - 2.0, len * t, 4.0), 2.0, self.accent);
        let big = hot || self.active == Some(id);
        self.dot(x0 + len * t, cy, if big { 8.0 } else { 7.0 }, TEXT);
        self.ring(id, a.inset(1.0), 6.0);
        (*v - old).abs() > 1e-4
    }

    // ---- Vinduet ----

    pub fn frame(&mut self, w_px: u32, h_px: u32, v: &mut View) -> Vec<Action> {
        self.dpi = self.base * zoom(w_px, h_px, self.base);
        let Ok(rt) = self.target(w_px, h_px) else { return Vec::new() };
        unsafe { rt.SetDpi(self.dpi, self.dpi) };
        let (w, h) = (w_px as f32 * 96.0 / self.dpi, h_px as f32 * 96.0 / self.dpi);
        // Etter en stille stund begynner bevegelsen forfra. Er den i gang, tar den like lang
        // tid på en treg maskin som på en rask.
        self.dt = if self.again || self.soon { self.clock.elapsed().as_secs_f32().min(0.12) } else { 1.0 / 120.0 };
        (self.id, self.hand, self.again, self.soon) = (0, false, false, false);
        self.clock = Instant::now();
        self.motion = v.cfg.motion;
        (self.sound, self.stage, self.trim) = (None, None, None);
        if let Some(Key::Tab(_)) = self.input.key {
            self.show_focus = true;
        }
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: BODY[0], g: BODY[1], b: BODY[2], a: 1.0 }));
        }
        if !v.monitors.iter().any(|m| m.id == self.monitor) {
            self.monitor = v.monitors.iter().find(|m| m.primary).or(v.monitors.first()).map(|m| m.id.clone()).unwrap_or_default();
            self.single = false;
        }
        if v.cfg.tour {
            self.welcome(r(0.0, 0.0, w, h), v);
        } else {
            self.pages(w, h, v);
        }
        if let Some(Key::Tab(back)) = self.input.key {
            let n = self.id.max(1);
            self.focus = Some(match (self.focus, back) {
                (Some(f), false) => f % n + 1,
                (Some(f), true) => (f + n - 2) % n + 1,
                (None, false) => 1,
                (None, true) => n,
            });
            self.again = true;
        }
        let view = if self.page == Page::Explore { v.explore.viewed() } else { None };
        self.trail.at(Place { page: self.page, view }, [self.scroll, self.content]);
        if self.input.released {
            self.active = None;
            self.again = true;
        }
        (self.input.pressed, self.input.released, self.input.wheel, self.input.key) = (false, false, 0.0, None);
        self.input.edits.clear();
        (self.input.enter, self.input.paste) = (false, None);
        if let Err(e) = unsafe { rt.EndDraw(None, None) } {
            if e.code() == D2DERR_RECREATE_TARGET {
                (self.rt, self.brush) = (None, None);
                v.thumbs.clear();
                v.explore.thumbs.clear();
                self.actions.push(Action::Thumbs);
                self.again = true;
            }
        }
        std::mem::take(&mut self.actions)
    }

    /// Menyen til venstre og siden du er på.
    fn pages(&mut self, w: f32, h: f32, v: &mut View) {
        if let Some(forward) = self.input.travel.take().filter(|_| !self.input.down) {
            self.travel(forward, v);
        }
        const RAIL_W: f32 = 216.0;
        self.rail(r(0.0, 0.0, RAIL_W, h), v);
        let body = r(RAIL_W, 0.0, w - RAIL_W, h);
        let away = self.glide(TURN, 0.0, 0.20, 0.01);
        self.shift = (self.way * away * 18.0 * self.dpi / 96.0).round() * 96.0 / self.dpi;
        self.move_by(self.shift);
        match self.page {
            Page::Wallpapers => self.wallpapers(body, v),
            Page::Explore => self.explore(body, v),
            Page::Weather => self.weather(body, v),
            Page::Playback => self.playback(body, v),
            Page::Saver => self.saver(body, v),
            Page::System => self.system(body, v),
        }
        self.shift = 0.0;
        self.move_by(0.0);
        if away > 0.0 {
            self.fill(body, 0.0, [BODY[0], BODY[1], BODY[2], away]);
        }
    }

    /// Et steg tilbake eller fram, slik nettleseren gjør det.
    fn travel(&mut self, forward: bool, v: &mut View) {
        let hits = &*v.explore;
        let Some((to, spot)) = self.trail.step(forward, |p| p.view.as_ref().is_none_or(|id| hits.has(id))) else { return };
        let turned = to.page != self.page;
        if turned {
            self.go(to.page);
        }
        if to.page == Page::Explore && to.view != v.explore.viewed() {
            if let Some(net) = v.net.as_mut() {
                match &to.view {
                    Some(id) => v.explore.reopen(id, &v.cfg.library, net),
                    None => drop(v.explore.close_view(net)),
                }
            }
            if !turned {
                self.turn(0.0);
                self.sound = Some(Sound::Pick);
            }
            self.in_field = false;
        }
        self.confirm = None;
        self.focus = None;
        [self.scroll, self.content] = spot;
        self.again = true;
    }

    /// Skjermen valget gjelder, slik den nevnes i en setning. `None` når det bare er én.
    fn chosen(&self, v: &View) -> Option<String> {
        if v.monitors.len() < 2 {
            None
        } else if self.single || v.cfg.layout == Layout::PerMonitor {
            v.monitors.iter().find(|m| m.id == self.monitor).map(|m| m.inline())
        } else if v.monitors.len() == 2 {
            Some(t!("begge skjermene", "both screens").into())
        } else {
            Some(t!("alle skjermene", "all screens").into())
        }
    }

    /// Tar `path` i bruk på den valgte skjermen.
    fn apply(&mut self, path: &str, cfg: &mut Config, monitors: &[Monitor]) {
        if self.single {
            let all: Vec<String> = monitors.iter().map(|m| m.id.clone()).collect();
            cfg.assign_only(&self.monitor, path, &all);
            self.single = false;
        } else {
            cfg.assign(&self.monitor, path);
        }
    }

    fn go(&mut self, p: Page) {
        if p != self.page {
            self.allowed = windows_moves();
            // Bare menyen selv husker hvor den var; resten begynner på plass.
            self.moving.retain(|k, _| *k == PILL);
            self.turn(if p as u8 > self.page as u8 { 1.0 } else { -1.0 });
            self.sound = Some(Sound::Turn(p as u8));
        }
        self.page = p;
        self.confirm = None;
        self.single = false;
        self.placing = Placing::default();
        self.in_field = p == Page::Explore;
        self.scroll = [0.0; 2];
        self.content = [0.0; 2];
    }

    /// Merket: rammer inni hverandre, med lyset innerst.
    fn emblem(&self, x: f32, y: f32, size: f32, lit: bool) {
        let k = size / 100.0;
        self.fill(r(x, y, size, size), 22.5 * k, OX);
        let rects = [(13.0, 16.0, 74.0, 68.0, 13.0), (24.0, 26.0, 58.0, 52.0, 10.0), (35.0, 36.0, 42.0, 36.0, 7.5), (46.0, 46.0, 26.0, 20.0, 5.0)];
        for ((l, t, w, h, q), c) in rects.into_iter().zip(if lit { LIT } else { DIM }) {
            self.fill(r(x + l * k, y + t * k, w * k, h * k), q * k, c);
        }
    }

    /// Navnetrekket med versalhøyde `h`. Returnerer bredden.
    fn name(&mut self, x: f32, y: f32, h: f32, c: Color) -> f32 {
        const PATH: &str = include_str!("../assets/wordmark.path");
        const WIDTH: f32 = 4067.0;
        if self.wordmark.is_none() {
            self.wordmark = unsafe { outline(&self.fac, PATH) }.ok();
        }
        if let Some(g) = &self.wordmark {
            let k = h / 1000.0;
            let (rt, b) = self.paint(c);
            unsafe {
                rt.SetTransform(&Matrix3x2 { M11: k, M12: 0.0, M21: 0.0, M22: k, M31: x, M32: y + self.shift });
                rt.FillGeometry(g, b, None);
            }
            self.move_by(self.shift);
        }
        WIDTH * h / 1000.0
    }

    /// Rammer rundt et bilde, utenfra og inn. `a` er bildet selv, `lit` er hvor mye de lyser.
    fn frames(&self, a: R, radius: f32, lit: f32, step: f32) {
        for i in 0..3 {
            let d = step * (3 - i) as f32;
            self.fill(a.inset(-d), radius + d, mix(DIM[i], LIT[i], lit));
        }
    }

    fn rail(&mut self, a: R, v: &mut View) {
        self.fill(a, 0.0, RAIL);
        let mut y = 16.0;
        let pages = [
            (Page::Wallpapers, t!("Bakgrunner", "Wallpapers")),
            (Page::Explore, t!("Utforsk", "Explore")),
            (Page::Weather, t!("Vær", "Weather")),
            (Page::Playback, t!("Avspilling", "Playback")),
            (Page::Saver, t!("Skjermsparer", "Screen saver")),
            (Page::System, "System"),
        ];
        let place = 16.0 + 46.0 * pages.iter().position(|p| p.0 == self.page).unwrap_or(0) as f32;
        let pill = self.glide(PILL, place, 0.22, 0.25);
        self.fill(r(14.0, pill, a.w - 28.0, 42.0), 6.0, rgb(0x34191E));
        for (page, label) in pages {
            let b = r(14.0, y, a.w - 28.0, 42.0);
            let (id, hot, hit) = self.press(b);
            if hit {
                self.go(page);
            }
            let on = self.page == page;
            if hot && !on {
                self.fill(b, 6.0, rgb(0x22151A));
            }
            self.text(r(b.x + 14.0, b.y, b.w - 20.0, b.h), label, 14.0, if on { SEMIBOLD } else { REGULAR }, if on || hot { TEXT } else { rgb(0xD8C8C1) }, 0);
            self.ring(id, b, 6.0);
            y += 46.0;
        }

        let b = r(14.0, a.h - 58.0, a.w - 28.0, 42.0);
        let any = v.monitors.iter().any(|m| !v.cfg.file_for(&m.id).is_empty());
        if any {
            let (id, hot, hit) = self.press(b);
            let (label, bg, ink) = if v.cfg.paused {
                (t!("Fortsett", "Resume"), self.accent, self.on_accent)
            } else {
                (t!("Sett på pause", "Pause"), if hot { RED_HOT } else { RED }, rgb(0xFFF6E6))
            };
            self.fill(b, 6.0, bg);
            self.text(b, label, 13.5, SEMIBOLD, ink, 1);
            self.ring(id, b, 6.0);
            if hit {
                v.cfg.paused = !v.cfg.paused;
            }
        }
        // Skjermene, med det som vises på hver. Rammene lyser når den spiller.
        const ROW: f32 = 76.0;
        let room = a.h - if any { 74.0 } else { 20.0 } - y;
        let slim = v.monitors.len() as f32 * ROW > room;
        let row = if slim { 44.0 } else { ROW };
        let mut y = a.h - if any { 74.0 } else { 20.0 } - v.monitors.len() as f32 * row;
        // Der du velger bakgrunn, velger du også skjermen her.
        let each = v.cfg.layout == Layout::PerMonitor;
        let choose = v.monitors.len() > 1
            && match self.page {
                Page::Explore => v.explore.ready(),
                Page::Wallpapers => each,
                _ => false,
            };
        if choose && v.monitors.len() as f32 * row + 24.0 <= room {
            self.text(r(22.0, y - 20.0, a.w - 36.0, 18.0), t!("Velg skjerm", "Choose screen"), 12.0, REGULAR, MUTED, 0);
        }
        for (i, m) in v.monitors.iter().enumerate() {
            if choose {
                let b = r(8.0, y, a.w - 16.0, row - 7.0);
                let (id, hot, hit) = self.press(b);
                if hit {
                    // Viser alle det samme, slår et nytt trykk av valget igjen.
                    self.single = !each && !(self.single && self.monitor == m.id);
                    self.monitor = m.id.clone();
                }
                let on = !each && !self.single || self.monitor == m.id;
                if on || hot {
                    self.fill(b, 7.0, if on { rgb(0x34191E) } else { rgb(0x22151A) });
                }
                if on {
                    self.stroke(b, 6.5, self.accent, 1.5);
                }
                self.ring(id, b, 7.0);
            }
            let file = v.cfg.file_for(&m.id).to_string();
            let error = v.infos.iter().find(|f| f.path == file && f.error);
            let why = v.why.get(i).copied().unwrap_or(Why::Playing);
            let text = match (file.is_empty(), error, why) {
                (true, ..) => t!("Ingen bakgrunn", "No wallpaper"),
                (_, Some(e), _) => e.text.as_str(),
                (.., Why::Playing) if is_still(&file) => t!("Vises", "Showing"),
                (.., Why::Playing) => t!("Spiller", "Playing"),
                (.., Why::Manual) => t!("Satt på pause", "Paused"),
                (.., Why::Focus) => t!("Pause: vindu i fokus", "Paused: window in focus"),
                (.., Why::Covered) => t!("Pause: skjermen er dekket", "Paused: screen covered"),
                (.., Why::Fullscreen) => t!("Pause: fullskjerm", "Paused: full screen"),
                (.., Why::Battery) => t!("Pause: på batteri", "Paused: on battery"),
                (.., Why::Away) => t!("Pause: låst eller av", "Paused: locked or off"),
                (.., Why::Saver) => t!("Pause: skjermsparer", "Paused: screen saver"),
            };
            let lit = !file.is_empty() && error.is_none() && why == Why::Playing;
            let ink = if error.is_some() { ERROR } else { MUTED };
            if slim {
                self.dot(27.0, y + 11.0, 4.0, if lit { self.accent } else { DIM[2] });
                self.text(r(40.0, y, a.w - 54.0, 22.0), &m.name, 13.0, SEMIBOLD, TEXT, 0);
                self.text(r(40.0, y + 19.0, a.w - 54.0, 18.0), text, 12.0, REGULAR, ink, 0);
            } else {
                let (bw, bh) = (66.0, 40.0);
                let k = (bw / m.full.w().max(1) as f32).min(bh / m.full.h().max(1) as f32);
                let (w, h) = (m.full.w() as f32 * k, m.full.h() as f32 * k);
                let p = r(22.0 + (bw - w) / 2.0, y + 14.0 + (bh - h) / 2.0, w, h);
                let glow = self.ease(key(&m.id) ^ 0x11, lit, 0.35);
                self.frames(p, 2.0, glow, 2.5);
                self.fill(p, 2.0, OX);
                if self.picture(p, 2.0, &file, v.thumbs) && !lit {
                    self.fill(p, 2.0, shade(0.55));
                }
                let tx = 22.0 + bw + 18.0;
                self.text(r(tx, y + 6.0, a.w - tx - 12.0, 20.0), &m.name, 13.0, SEMIBOLD, TEXT, 0);
                self.para(tx, y + 26.0, a.w - tx - 12.0, text, 12.0, ink, 0);
            }
            y += row;
        }
    }

    /// Starter et rullbart område og returnerer y-forskyvningen.
    fn begin_scroll(&mut self, a: R) -> f32 {
        let i = self.pane;
        let max = (self.content[i] - a.h).max(0.0);
        if a.has(self.input.x, self.input.y) {
            self.scroll[i] -= self.input.wheel * 90.0;
        }
        self.scroll[i] = self.scroll[i].clamp(0.0, max);
        self.clip = Some(a);
        unsafe { self.rt.as_ref().unwrap().PushAxisAlignedClip(&a.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        a.y - self.scroll[i]
    }

    fn end_scroll(&mut self, a: R, content: f32) {
        unsafe { self.rt.as_ref().unwrap().PopAxisAlignedClip() };
        self.clip = None;
        let i = self.pane;
        if (content - self.content[i]).abs() > 0.5 {
            self.content[i] = content;
            self.again = true;
        }
        if content > a.h + 1.0 {
            let len = (a.h * a.h / content).max(32.0);
            let t = self.scroll[i] / (content - a.h);
            self.fill(r(a.x + a.w - 7.0, a.y + 3.0 + (a.h - 6.0 - len) * t, 3.0, len), 1.5, white(0.28));
        }
    }

    fn wallpapers(&mut self, a: R, v: &mut View) {
        let many = v.monitors.len() > 1;
        if v.cfg.library.is_empty() {
            return self.empty(a);
        }
        let side = if a.w > 1280.0 { 340.0 } else { 288.0 };
        let main = r(a.x, a.y, a.w - side, a.h);
        let x = main.x + 24.0;
        let inner = main.w - 48.0;
        let mut top = 20.0;
        self.text(r(x, top, inner - 120.0, 34.0), t!("Bakgrunner", "Wallpapers"), 22.0, SEMIBOLD, TEXT, 0);
        if self.button(r(x + inner - 104.0, top, 104.0, 34.0), t!("Legg til", "Add"), true) {
            self.actions.push(Action::AddFiles);
        }
        top += 50.0;
        if many {
            let mut at = Layout::ALL.iter().position(|l| *l == v.cfg.layout).unwrap_or(0);
            if self.segments(x, top, &[t!("Samme på alle", "Same on all"), t!("Hver sin", "One each"), t!("Strekk over alle", "Stretch across all")], &mut at, None) {
                v.cfg.layout = Layout::ALL[at];
                // Start med det som allerede vises, så ingen skjerm blir tom.
                if v.cfg.layout == Layout::PerMonitor {
                    for m in v.monitors {
                        if v.cfg.file_for(&m.id).is_empty() {
                            let s = v.cfg.shared.clone();
                            v.cfg.assign(&m.id, &s);
                        }
                    }
                }
            }
            top += 46.0;
            if v.cfg.layout == Layout::PerMonitor {
                top += self.arrangement(x, top, inner, v) + 14.0;
            }
        }

        let view = r(main.x, top, main.w, a.h - top);
        let y0 = self.begin_scroll(view);
        const GAP: f32 = 20.0;
        let cols = ((inner + GAP) / ((inner / 5.0).clamp(160.0, 300.0) + GAP)).floor().max(1.0);
        let tw = (inner - GAP * (cols - 1.0)) / cols;
        let th = (tw * 9.0 / 16.0).round();
        let current = v.cfg.file_for(&self.monitor).to_string();
        let mut chosen = None;
        let mut gone = None;
        for (i, item) in v.cfg.library.iter().enumerate() {
            let (cx, cy) = ((i as f32) % cols, (i as f32 / cols).floor());
            let t = r(x + cx * (tw + GAP), y0 + 10.0 + cy * (th + 44.0), tw, th);
            let cell = r(t.x, t.y, t.w, th + 28.0);
            if cell.y > view.y + view.h || cell.y + cell.h < view.y {
                self.id += 2; // hold tastaturrekkefølgen stabil
                continue;
            }
            // Spør på selve flisen før noe fjernes.
            if self.confirm.as_ref().is_some_and(|c| c.1 && c.0 == item.path) {
                let ours = crate::sys::is_ours(&item.path);
                self.fill(t, 6.0, CARD);
                self.picture(t, 6.0, &item.path, v.thumbs);
                self.fill(t, 6.0, shade(0.86));
                self.text(r(t.x, t.y + th / 2.0 - 40.0, t.w, 24.0), if ours { t!("Slette filen?", "Delete the file?") } else { t!("Fjerne fra biblioteket?", "Remove from the library?") }, 13.0, SEMIBOLD, TEXT, 1);
                let bw = (t.w - 34.0) / 2.0;
                if self.danger(r(t.x + 12.0, t.y + th / 2.0 - 6.0, bw, 32.0), if ours { t!("Slett", "Delete") } else { t!("Fjern", "Remove") }, true) {
                    gone = Some(item.path.clone());
                }
                if self.button(r(t.x + 22.0 + bw, t.y + th / 2.0 - 6.0, bw, 32.0), t!("Behold", "Keep"), false) {
                    self.confirm = None;
                }
                self.text(r(t.x, t.y + th + 9.0, t.w, 20.0), file_name(&item.path), 13.0, REGULAR, MUTED, 0);
                continue;
            }
            // Søppelbøtten ligger oppå flisen, så den må få klikket først.
            let over = self.hot(t);
            let (bx, by) = (t.x + t.w - 20.0, t.y + 20.0);
            let bin = self.press(r(bx - 15.0, by - 15.0, 30.0, 30.0));
            if bin.2 {
                self.confirm = Some((item.path.clone(), true));
            }
            let (id, hot, hit) = self.press(cell);
            let hit = hit && !bin.1;
            if hit {
                chosen = Some(item.path.clone());
                if item.path != current {
                    self.sound = Some(Sound::Open);
                }
            }
            let on = item.path == current;
            // Rammene åpner seg rundt den du velger, og lukker seg rundt den forrige.
            let open = self.ease(key(&item.path), on, 0.26);
            if open > 0.0 {
                self.frames(t, 6.0, 1.0, 2.5 * open);
            }
            self.fill(t, 6.0, CARD);
            if !self.picture(t, 6.0, &item.path, v.thumbs) {
                let s = if matches!(v.thumbs.get(&item.path), Some(Thumb::Failed)) { t!("Ingen forhåndsvisning", "No preview") } else { "" };
                self.text(t, s, 12.0, REGULAR, MUTED, 1);
            }
            if hot && !on {
                self.stroke(t, 5.5, [TEXT[0], TEXT[1], TEXT[2], 0.6], 1.5);
            }
            if over || self.show_focus && self.focus == Some(bin.0) {
                self.dot(bx, by, 15.0, if bin.1 { ERROR } else { shade(0.84) });
                self.bin(bx, by, if bin.1 { rgb(0x2A0E0A) } else { TEXT });
            }
            self.text(r(t.x, t.y + th + 9.0, t.w, 20.0), file_name(&item.path), 13.0, if on { SEMIBOLD } else { REGULAR }, if on || hot { TEXT } else { MUTED }, 0);
            self.ring(id, t, 8.0);
        }
        let rows = (v.cfg.library.len() as f32 / cols).ceil();
        self.end_scroll(view, rows * (th + 44.0) + 18.0);
        if let Some(p) = chosen {
            self.apply(&p, v.cfg, v.monitors);
            self.confirm = None;
        }
        if let Some(p) = gone {
            self.discard(&p, v);
        }
        self.inspector(r(a.x + a.w - side, a.y, side, a.h), v);
    }

    fn empty(&mut self, a: R) {
        let c = r(a.x + 32.0, a.y + 32.0, a.w - 64.0, a.h - 64.0);
        self.fill(c, 12.0, CARD);
        let y = c.y + c.h / 2.0 - 34.0;
        self.emblem(c.x + c.w / 2.0 - 44.0, y - 112.0, 88.0, true);
        self.text(r(c.x, y, c.w, 32.0), t!("Slipp en video eller GIF her", "Drop a video or GIF here"), 20.0, SEMIBOLD, TEXT, 1);
        self.text(r(c.x, y + 34.0, c.w, 24.0), t!("MP4, MKV, WebM, MOV, GIF og vanlige bilder", "MP4, MKV, WebM, MOV, GIF and ordinary pictures"), 13.0, REGULAR, MUTED, 1);
        if self.button(r(c.x + c.w / 2.0 - 140.0, y + 78.0, 130.0, 38.0), t!("Velg filer", "Choose files"), true) {
            self.actions.push(Action::AddFiles);
        }
        if self.button(r(c.x + c.w / 2.0 + 10.0, y + 78.0, 130.0, 38.0), t!("Finn på nettet", "Find online"), false) {
            self.go(Page::Explore);
        }
    }

    /// Skjermene slik de står på pulten, med det som vises på hver.
    fn arrangement(&mut self, x: f32, y: f32, w: f32, v: &mut View) -> f32 {
        let all = v.monitors.iter().skip(1).fold(v.monitors[0].full, |u, m| u.union(&m.full));
        let h = 96.0;
        let k = (w / all.w() as f32).min(h / all.h() as f32);
        for m in v.monitors {
            let t = r(
                x + (m.full.l - all.l) as f32 * k,
                y + (m.full.t - all.t) as f32 * k,
                m.full.w() as f32 * k,
                m.full.h() as f32 * k,
            )
            .inset(3.0);
            let (id, hot, hit) = self.press(t);
            if hit {
                self.monitor = m.id.clone();
            }
            self.fill(t, 5.0, CONTROL);
            let shown = self.picture(t, 5.0, v.cfg.file_for(&m.id), v.thumbs);
            let label = r(t.x, t.y + t.h - 22.0, t.w, 22.0);
            if shown {
                self.fill(r(t.x + 4.0, label.y + 1.0, t.w - 8.0, 17.0), 4.0, [0.0, 0.0, 0.0, 0.6]);
            }
            self.text(r(label.x + 8.0, label.y, label.w - 16.0, 19.0), &m.name, 11.5, REGULAR, TEXT, 1);
            if self.monitor == m.id {
                self.stroke(t.inset(-2.0), 7.0, self.accent, 2.5);
            } else if hot {
                self.stroke(t, 5.0, white(0.5), 1.5);
            }
            self.ring(id, t, 5.0);
        }
        all.h() as f32 * k
    }

    fn inspector(&mut self, a: R, v: &mut View) {
        self.fill(r(a.x, a.y, 1.0, a.h), 0.0, LINE);
        let (x, w) = (a.x + 22.0, a.w - 44.0);
        let path = v.cfg.file_for(&self.monitor).to_string();
        let info = v.infos.iter().find(|i| i.path == path).cloned();
        let weather = v.cfg.weather;
        let Some(item) = v.cfg.item_mut(&path) else {
            let nw = self.name(x, 32.0, 26.0, TEXT);
            self.emblem(x + nw + 14.0, 26.0, 34.0, true);
            self.para(x, 78.0, w, t!("Velg en bakgrunn, eller slipp din egen video, GIF eller et bilde i vinduet.", "Pick a wallpaper, or drop your own video, GIF or picture into the window."), 13.5, MUTED, 0);
            return;
        };
        let (credit, source) = (item.credit.replace(t!(" on Pixabay", " på Pixabay"), t!(" på Pixabay", " on Pixabay")), item.link.clone());
        let scene = scenes::is_scene(&path);
        let l = &mut item.look;
        self.pane = 1;
        let view = r(a.x + 1.0, a.y, a.w - 1.0, a.h);
        let y0 = self.begin_scroll(view);
        let mut y = y0 + 20.0;
        self.text(r(x, y, w, 24.0), file_name(&path), 15.0, SEMIBOLD, TEXT, 0);
        y += 25.0;
        let (text, color) = match &info {
            Some(i) => (i.text.as_str(), if i.error { ERROR } else { MUTED }),
            None => ("", MUTED),
        };
        y += self.para(x, y, w, text, 12.0, color, 0).max(16.0);
        if !credit.is_empty() {
            y += 2.0;
            if source.is_empty() {
                self.text(r(x, y, w, 20.0), &credit, 12.0, REGULAR, MUTED, 0);
            } else if self.link(x, y, &credit, 12.0).1 {
                self.actions.push(Action::Open(source));
            }
            y += 20.0;
        }
        y += 12.0;

        // Øverst, så de er lette å finne
        let ours = crate::sys::is_ours(&path);
        let half = (w - 10.0) / 2.0;
        let (mut remove, mut off) = (false, false);
        if self.confirm.as_ref().is_some_and(|c| !c.1 && c.0 == path) {
            if self.danger(r(x, y, half, 36.0), if ours { t!("Ja, slett", "Yes, delete") } else { t!("Ja, fjern", "Yes, remove") }, true) {
                remove = true;
            }
            if self.button(r(x + half + 10.0, y, half, 36.0), t!("Behold", "Keep"), false) {
                self.confirm = None;
            }
        } else {
            let b = r(x, y, half, 36.0);
            if self.button(b, t!("Slå av", "Turn off"), false) {
                off = true;
            }
            self.stroke(b, 5.5, rgb(0x5A4145), 1.0);
            if self.danger(r(x + half + 10.0, y, half, 36.0), if ours { t!("Slett", "Delete") } else { t!("Fjern", "Remove") }, false) {
                self.confirm = Some((path.clone(), false));
            }
        }
        y += 52.0;

        let mut at = Fit::ALL.iter().position(|f| *f == l.fit).unwrap_or(0);
        if self.segments(x, y, &[t!("Fyll", "Fill"), t!("Tilpass", "Fit"), t!("Strekk", "Stretch"), "1:1"], &mut at, Some(w)) {
            l.fit = Fit::ALL[at];
        }
        y += 48.0;
        if !is_still(&path) {
            const BOOST: [u32; 4] = [0, 60, 120, 1];
            let mut at = Self::pick(&BOOST, l.boost);
            self.text(r(x, y, w, 20.0), if scene { t!("Bildefrekvens", "Frame rate") } else { t!("Øk bildefrekvens", "Boost frame rate") }, 13.0, REGULAR, TEXT, 0);
            if self.segments(x, y + 24.0, &[if scene { "30" } else { t!("Av", "Off") }, "60", "120", t!("Skjerm", "Screen")], &mut at, Some(w)) {
                l.boost = BOOST[at];
            }
            y += 72.0;
        }
        let pct = |f: f32| percent(f * 100.0);
        const ROW: f32 = 48.0;
        self.slider(x, y, w, "Zoom", &pct(l.zoom), &mut l.zoom, 1.0, 3.0, 0.05);
        y += ROW;
        if !is_still(&path) {
            let s = crate::lang::decimal(format!("{:.2}×", l.speed));
            self.slider(x, y, w, t!("Hastighet", "Speed"), &s, &mut l.speed, 0.25, 2.0, 0.05);
            y += ROW;
        }
        self.slider(x, y, w, t!("Lysstyrke", "Brightness"), &pct(l.brightness), &mut l.brightness, 0.1, 1.5, 0.05);
        y += ROW;
        self.slider(x, y, w, t!("Kontrast", "Contrast"), &pct(l.contrast), &mut l.contrast, 0.5, 1.5, 0.05);
        y += ROW;
        self.slider(x, y, w, t!("Metning", "Saturation"), &pct(l.saturation), &mut l.saturation, 0.0, 2.0, 0.05);
        y += ROW + 4.0;
        let mut switch = |ui: &mut Ui, label: &str, on: &mut bool| {
            ui.text(r(x, y, w - 50.0, 22.0), label, 13.0, REGULAR, TEXT, 0);
            ui.toggle(x + w - 40.0, y, label, on);
            y += 34.0;
        };
        if is_video(&path) {
            switch(self, t!("Myk overgang i løkken", "Smooth loop"), &mut l.seam);
        }
        if weather && !scenes::has_weather(&path) {
            switch(self, t!("Vis været her", "Show the weather here"), &mut l.weather);
        }
        if !scene {
            switch(self, t!("Skarpe piksler", "Sharp pixels"), &mut l.crisp);
        }
        y += 8.0;

        let changed = *l != Look::default();
        if changed {
            if self.button(r(x, y, w, 34.0), t!("Tilbakestill justeringer", "Reset adjustments"), false) {
                *l = Look::default();
            }
            y += 34.0;
        }
        self.end_scroll(view, y - y0 + 16.0);
        self.pane = 0;
        if off {
            v.cfg.assign(&self.monitor, "");
        }
        if remove {
            self.discard(&path, v);
        }
    }

    /// Tar en bakgrunn ut av biblioteket. Filer vi selv lastet ned, slettes også.
    fn discard(&mut self, path: &str, v: &mut View) {
        v.cfg.remove(path);
        self.confirm = None;
        self.sound = Some(Sound::Gone);
        if crate::sys::is_ours(path) {
            self.actions.push(Action::Delete(path.to_string()));
        }
    }

    /// Én innstilling: navn og forklaring til venstre. Returnerer plassen til kontrollen.
    fn row(&mut self, x: f32, y: &mut f32, w: f32, control: f32, name: &str, about: &str) -> (f32, f32) {
        let below = control > w * 0.55;
        let tw = if below { w } else { w - control - 24.0 };
        let top = *y + 14.0;
        self.text(r(x, top, tw, 20.0), name, 14.0, REGULAR, TEXT, 0);
        let h = if about.is_empty() { 0.0 } else { self.para(x, top + 21.0, tw, about, 12.5, MUTED, 0) + 1.0 };
        let text_h = 20.0 + h;
        let at = if below { (x, top + text_h + 10.0) } else { (x + w - control, top + (text_h - 34.0).max(0.0) / 2.0) };
        *y = top + if below { text_h + 44.0 } else { text_h.max(34.0) } + 14.0;
        self.fill(r(x, *y, w, 1.0), 0.0, LINE);
        at
    }

    fn row_toggle(&mut self, x: f32, y: &mut f32, w: f32, name: &str, about: &str, on: &mut bool) -> bool {
        let (cx, cy) = self.row(x, y, w, 40.0, name, about);
        self.toggle(cx, cy + 6.0, name, on)
    }

    fn row_choice(&mut self, x: f32, y: &mut f32, w: f32, name: &str, about: &str, labels: &[&str], at: &mut usize) -> bool {
        let cw = self.segments_width(labels);
        let (cx, cy) = self.row(x, y, w, cw, name, about);
        self.segments(cx, cy, labels, at, None)
    }

    fn sheet(&mut self, a: R, title: &str) -> (R, f32, f32, f32) {
        let x = a.x + 32.0;
        self.text(r(x, 20.0, a.w - 64.0, 34.0), title, 22.0, SEMIBOLD, TEXT, 0);
        let view = r(a.x, 62.0, a.w, a.h - 62.0);
        let y = self.begin_scroll(view);
        let room = a.w - 64.0;
        self.two = room >= 1040.0;
        // Bildet til venstre får det meste. Innstillingene trenger ikke mer enn dette.
        let right = (room * 0.42).clamp(470.0, 620.0);
        self.right = right;
        let w = if self.two { (room - COLUMN - right).min((view.h - 150.0) * 16.0 / 9.0) } else { room.min(820.0) };
        (view, x, y, w)
    }

    /// Fortsetter øverst i neste kolonne når det er plass til to. Gir bunnen av den første.
    fn next_column(&self, x: &mut f32, y: &mut f32, top: f32, w: &mut f32) -> f32 {
        let bottom = *y;
        if self.two {
            (*x, *y, *w) = (*x + *w + COLUMN, top, self.right);
        }
        bottom
    }

    fn pick(list: &[u32], now: u32) -> usize {
        list.iter().position(|v| *v == now).unwrap_or(usize::MAX)
    }

    fn playback(&mut self, a: R, v: &mut View) {
        let (view, mut x, mut y, mut w) = self.sheet(a, t!("Avspilling", "Playback"));
        let y0 = y;
        let mut left = y;
        if self.two {
            // Bakgrunnen slik den spilles nå, så du ser hva innstillingene gjør.
            let file = self.shown(v);
            y = self.living(x, y, w, view, &file, v) + 22.0;
            self.text(r(x + 8.0, y, w - 16.0, 28.0), file_name(&file), 20.0, SEMIBOLD, TEXT, 0);
            let info = v.infos.iter().find(|i| i.path == file).map(|i| i.text.clone()).unwrap_or_default();
            y += 34.0 + self.para(x + 8.0, y + 32.0, w - 16.0, &info, 13.0, MUTED, 0);
            left = self.next_column(&mut x, &mut y, y0, &mut w);
        }
        let c = &mut *v.cfg;
        let mut at = PauseMode::ALL.iter().position(|m| *m == c.pause_mode).unwrap_or(0);
        let about = match c.pause_mode {
            PauseMode::Focus => t!("Når et vindu er i fokus på skjermen, eller skrivebordet ikke synes. Hver skjerm vurderes for seg.", "When a window on the screen has focus, or the desktop isn't visible. Each screen is judged on its own."),
            PauseMode::Covered => t!("Først når skrivebordet på skjermen er dekket. Hver skjerm vurderes for seg.", "Only once the desktop on the screen is covered. Each screen is judged on its own."),
            PauseMode::Fullscreen => t!("Bare når et program fyller hele skjermen, som i spill og film.", "Only when a program fills the whole screen, such as games and films."),
            PauseMode::Never => t!("Spiller alltid, også bak andre vinduer.", "Always plays, also behind other windows."),
        };
        if self.row_choice(x, &mut y, w, t!("Pause når", "Pause when"), about, &[t!("Vindu i fokus", "Window in focus"), t!("Skrivebord dekket", "Desktop covered"), t!("Fullskjerm", "Full screen"), t!("Aldri", "Never")], &mut at) {
            c.pause_mode = PauseMode::ALL[at];
        }
        if matches!(c.pause_mode, PauseMode::Focus | PauseMode::Covered) {
            let mut p = c.cover_pct as f32;
            let shown = percent(c.cover_pct as f32);
            let (cx, cy) = self.row(x, &mut y, w, 240.0, t!("Skrivebordet regnes som dekket ved", "Count the desktop as covered at"), "");
            if self.slider(cx, cy - 6.0, 240.0, "", &shown, &mut p, 50.0, 100.0, 5.0) {
                c.cover_pct = p as u32;
            }
        }
        self.row_toggle(x, &mut y, w, t!("Pause på batteri", "Pause on battery"), "", &mut c.pause_on_battery);
        self.row_toggle(x, &mut y, w, t!("Myke overganger", "Smooth transitions"), t!("Bakgrunnene toner over i hverandre når de byttes.", "Wallpapers fade into each other when they change."), &mut c.fades);
        const FPS: [u32; 5] = [0, 60, 30, 24, 15];
        let mut at = Self::pick(&FPS, c.fps_cap);
        if self.row_choice(x, &mut y, w, t!("Maks bildefrekvens", "Maximum frame rate"), t!("Lavere gir mindre arbeid for skjermkortet. Gjelder også økt bildefrekvens.", "Lower means less work for the graphics card. Also limits boosted frame rates."), &[t!("Som kilden", "As source"), "60", "30", "24", "15"], &mut at) {
            c.fps_cap = FPS[at];
        }
        const SCALE: [u32; 3] = [100, 75, 50];
        let mut at = Self::pick(&SCALE, c.scale_pct);
        if self.row_choice(x, &mut y, w, t!("Oppløsning", "Resolution"), t!("Tegner aldri flere piksler enn kilden har.", "Never draws more pixels than the source has."), &["Full", t!("75 %", "75%"), t!("50 %", "50%")], &mut at) {
            c.scale_pct = SCALE[at];
        }
        const MB: [u32; 4] = [64, 128, 256, 512];
        let mut at = Self::pick(&MB, c.gif_cache_mb);
        if self.row_choice(x, &mut y, w, t!("Videominne til GIF", "Video memory for GIFs"), t!("GIF-er som får plass, spilles nesten uten CPU. Større GIF-er leses fra disk.", "GIFs that fit play with almost no CPU. Larger GIFs are read from disk."), &["64 MB", "128 MB", "256 MB", "512 MB"], &mut at) {
            c.gif_cache_mb = MB[at];
        }
        self.row_toggle(x, &mut y, w, t!("Frigjør minne ved pause", "Free memory when paused"), t!("Gir videominnet tilbake til spill etter 12 sekunder. Siste bilde blir stående.", "Gives video memory back to games after 12 seconds. The last picture stays up."), &mut c.release_when_idle);
        self.row_toggle(x, &mut y, w, t!("Sparemodus for prosessoren", "Processor saving mode"), t!("Kjører på strømgjerrige kjerner. Slå av hvis videoen hakker.", "Runs on power-saving cores. Turn it off if video stutters."), &mut c.eco);
        self.gsync(x, &mut y, w, v.main, v.msg_gsync);
        self.end_scroll(view, y.max(left) - y0 + 24.0);
    }

    /// Vises bare med NVIDIA-driver.
    fn gsync(&mut self, x: f32, y: &mut f32, w: f32, main: HWND, msg: u32) {
        use crate::gsync::{self, State};
        let name = t!("Hold G-Sync unna bakgrunnen", "Keep G-Sync away from the wallpaper");
        let (mut off, asking) = match gsync::state(main, msg) {
            State::Unknown => return,
            State::Known(off) => (off, false),
            State::Asking(off) => (off, true),
        };
        let was = off;
        let about = match gsync::trouble() {
            _ if asking => t!("Windows spør om lov til å endre innstillingen i skjermdriveren.", "Windows is asking for permission to change the setting in the graphics driver.").to_string(),
            Some(None) => t!("Ikke endret, fordi Windows ikke fikk tillatelsen.", "Not changed, because Windows didn't get permission.").to_string(),
            Some(Some(e)) => t!("Ikke endret. Skjermdriveren svarte med feil {}.", "Not changed. The graphics driver answered with error {}.").replace("{}", &e.to_string()),
            None => t!("Slå på hvis skrivebordet føles tregt med G-Sync. Gjelder bare Motiv, ikke spill. Windows ber om tillatelse.", "Turn on if the desktop feels slow with G-Sync. Only affects Motiv, not games. Windows asks for permission.").to_string(),
        };
        if self.row_toggle(x, y, w, name, &about, &mut off) && !asking && off != was {
            gsync::set(main, msg, off);
        }
        if gsync::needs_restart() && !asking {
            let (cx, cy) = self.row(x, y, w, 120.0, t!("Start Motiv på nytt", "Restart Motiv"), t!("G-Sync-innstillingen gjelder fra neste start.", "The G-Sync setting applies from the next start."));
            if self.button(r(cx, cy, 120.0, 34.0), t!("Start på nytt", "Restart"), true) {
                self.actions.push(Action::Restart);
            }
        }
    }

    fn system(&mut self, a: R, v: &mut View) {
        let (view, mut x, mut y, mut w) = self.sheet(a, "System");
        let y0 = y;
        let mut left = y;
        if self.two {
            let s = r(x + 8.0, y + 16.0, w - 16.0, ((w - 16.0) * 9.0 / 16.0).round());
            self.fill(s, 8.0, RAIL);
            let size = s.h * 0.44;
            self.emblem(s.x + (s.w - size) / 2.0, s.y + s.h * 0.14, size, true);
            let (h, wide) = (s.h * 0.11, s.h * 0.11 * 4.067);
            self.name(s.x + (s.w - wide) / 2.0, s.y + s.h * 0.68, h, TEXT);
            self.text(r(s.x, s.y + s.h * 0.84, s.w, 22.0), &edition(), 13.5, REGULAR, MUTED, 1);
            y = s.y + s.h;
            left = self.next_column(&mut x, &mut y, y0, &mut w);
        }
        let mut at = crate::lang::english() as usize;
        if self.row_choice(x, &mut y, w, t!("Språk", "Language"), "", &["Norsk", "English"], &mut at) {
            v.cfg.language = [Language::Norwegian, Language::English][at];
        }
        let mut at = v.cfg.sounds as usize;
        if self.row_choice(x, &mut y, w, t!("Menylyder", "Menu sounds"), t!("Korte, dempede toner når du velger noe.", "Short, soft tones when you choose something."), &[t!("Av", "Off"), t!("Lave", "Quiet"), t!("Vanlige", "Normal")], &mut at) {
            v.cfg.sounds = at as u32;
        }
        let about = if self.allowed { "" } else { t!("Animasjoner er slått av i Windows, så menyene står stille.", "Animations are turned off in Windows, so the menus stay still.") };
        self.row_toggle(x, &mut y, w, t!("Bevegelse i menyene", "Movement in the menus"), about, &mut v.cfg.motion);
        let mut auto = v.autostart;
        if self.row_toggle(x, &mut y, w, t!("Start med Windows", "Start with Windows"), t!("Starter skjult, bare med ikon i systemstatusfeltet.", "Starts hidden, with only an icon in the notification area."), &mut auto) {
            self.actions.push(Action::Autostart(auto));
        }
        let mut menu = v.installed;
        if self.row_toggle(x, &mut y, w, t!("I Start-menyen", "In the Start menu"), t!("Motiv ligger da fast i programmappen din.", "Motiv then stays in your programs folder."), &mut menu) {
            self.actions.push(Action::Menu(menu));
        }
        const MIN: [u32; 5] = [0, 5, 15, 30, 60];
        let mut at = Self::pick(&MIN, v.cfg.rotate_min);
        if self.row_choice(x, &mut y, w, t!("Bytt bakgrunn automatisk", "Change wallpaper automatically"), t!("Går gjennom biblioteket.", "Goes through the library."), &[t!("Av", "Off"), "5 min", "15 min", "30 min", t!("1 time", "1 hour")], &mut at) {
            v.cfg.rotate_min = MIN[at];
        }
        if v.cfg.rotate_min > 0 {
            self.row_toggle(x, &mut y, w, t!("Tilfeldig rekkefølge", "Random order"), "", &mut v.cfg.shuffle);
        }
        self.row_toggle(x, &mut y, w, t!("Kompatibel tegning", "Compatible drawing"), t!("Slå på hvis skrivebordet blir svart. Bruker litt mer strøm.", "Turn on if the desktop goes black. Uses a little more power."), &mut v.cfg.legacy_present);
        if scenes::ALL.iter().any(|m| v.cfg.item(m.path).is_none()) {
            let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Innebygde motiver", "Built-in motifs"), t!("Du har fjernet ett eller flere av dem.", "You have removed one or more of them."));
            if self.button(r(cx, cy, 120.0, 34.0), t!("Legg tilbake", "Put back"), false) {
                scenes::ALL.iter().for_each(|m| v.cfg.add(m.path));
                self.actions.push(Action::Thumbs);
            }
        }
        if v.explore.connected() {
            let (cx, cy) = self.row(x, &mut y, w, 120.0, "Pixabay", t!("Tilkoblet med din egen nøkkel.", "Connected with your own key."));
            if self.button(r(cx, cy, 120.0, 34.0), t!("Koble fra", "Disconnect"), false) {
                v.explore.disconnect();
            }
        }
        let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Nedlastede bakgrunner", "Downloaded wallpapers"), t!("Det du henter i Utforsk. Dine egne filer blir der du har dem.", "What you get in Explore. Your own files stay where you keep them."));
        if self.button(r(cx, cy, 120.0, 34.0), t!("Åpne mappe", "Open folder"), false) {
            self.actions.push(Action::OpenLibrary);
        }
        if crate::clip::tools::ready() {
            let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Verktøy til YouTube-klipp", "Tools for YouTube clips"), t!("yt-dlp, ffmpeg og Deno. Tar 350 MB på disken.", "yt-dlp, ffmpeg and Deno. They take 350 MB on the disk."));
            if self.button(r(cx, cy, 120.0, 34.0), t!("Fjern", "Remove"), false) {
                self.actions.push(Action::DropTools);
            }
        }
        let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Guiden", "The guide"), t!("Den korte innføringen fra første gang.", "The short introduction from the first time."));
        if self.button(r(cx, cy, 120.0, 34.0), t!("Vis igjen", "Show again"), false) {
            self.tour = Default::default();
            self.tour.again = true;
            self.focus = None;
            self.turn(1.0);
            v.cfg.tour = true;
        }
        let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Innstillinger og logg", "Settings and log"), t!("Loggen forteller hva som skjedde hvis noe ikke spiller.", "The log tells what happened if something won't play."));
        if self.button(r(cx, cy, 120.0, 34.0), t!("Åpne mappe", "Open folder"), false) {
            self.actions.push(Action::OpenFolder);
        }
        let (cx, cy) = self.row(x, &mut y, w, 120.0, t!("Avslutt Motiv", "Quit Motiv"), t!("Lukker du bare vinduet, fortsetter bakgrunnen å spille.", "If you only close the window, the wallpaper keeps playing."));
        if self.button(r(cx, cy, 120.0, 34.0), t!("Avslutt", "Quit"), false) {
            self.actions.push(Action::Quit);
        }
        if !self.two {
            self.emblem(x, y + 26.0, 52.0, true);
            self.name(x + 68.0, y + 32.0, 20.0, TEXT);
            self.text(r(x + 68.0, y + 58.0, w - 68.0, 20.0), &edition(), 12.5, REGULAR, MUTED, 0);
            y += 80.0;
        }
        self.end_scroll(view, y.max(left) - y0 + 24.0);
    }
}
