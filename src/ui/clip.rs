//! Klipp fra YouTube: lenken, forhåndsvisningen og tidslinjen med de to håndtakene.

use super::*;
use crate::clip::{Step, clock, parse_link, watch_url, Choice, Clipper, Link, Loaded, Stage, Tools, STRIP_COLS, TILE};
use crate::engine::Trim;
use std::sync::Arc;

/// Korteste klipp, i sekunder
const LEAST: f64 = 0.5;
/// Så mye velges når en ny video åpnes
const FIRST: f64 = 20.0;
const VIEW: u64 = 0xC11B;

#[derive(Clone, Copy, PartialEq, Default)]
enum Grip {
    #[default]
    Start,
    End,
    Whole,
}

/// Valgene på siden. Tidene er i sekunder.
#[derive(Default)]
pub struct Cutter {
    pub(super) field: Field,
    /// Videoen valgene gjelder
    path: String,
    from: f64,
    to: f64,
    at: f64,
    turn: u32,
    playing: bool,
    grip: Option<Grip>,
    /// Avstanden fra pekeren til det den holder i
    grab: f64,
    /// Håndtaket piltastene flytter
    last: Grip,
    quality: u32,
    /// Utsnittet av tidslinjen som vises stort
    view: (f64, f64),
    note: Option<(bool, String)>,
    seen: bool,
}

impl Cutter {
    fn seek(&mut self, at: f64) {
        self.at = at.max(0.0);
        self.turn = self.turn.wrapping_add(1);
    }

    /// Tilbake til et tomt felt.
    pub fn clear(&mut self) {
        self.field.set("");
        (self.path, self.note, self.seen) = (String::new(), None, false);
    }

    /// Klippet er lagret og i bruk.
    pub fn saved(&mut self) {
        self.note = Some((true, t!("Klippet er i biblioteket og i bruk.", "The clip is in the library and in use.").into()));
    }

    /// Nytt klipp: en passe lang bit der lenken peker, eller hele når videoen er kort.
    fn begin(&mut self, l: &Loaded, wish: u32) {
        let d = l.reach;
        self.path = l.path.clone();
        let start = l.start.filter(|s| *s < d - 1.0).unwrap_or(0.0);
        (self.from, self.to) = if d <= 45.0 && start == 0.0 { (0.0, d) } else { (start.min(d - LEAST).max(0.0), (start + FIRST).min(d)) };
        (self.grip, self.last, self.note, self.playing) = (None, Grip::Start, None, true);
        self.view = (0.0, d);
        let q = choices(l);
        self.quality = q.iter().copied().find(|q| *q >= wish).or(q.last().copied()).unwrap_or(0);
        self.seek(self.from);
    }

    /// Flytter håndtaket til `t`, innenfor det som går an.
    fn put(&mut self, g: Grip, t: f64, d: f64, fps: f64) {
        let snap = |t: f64| (t * fps).round() / fps;
        match g {
            Grip::Start => self.from = snap(t).clamp(0.0, (self.to - LEAST).max(0.0)),
            Grip::End => self.to = if t >= d - 0.5 / fps { d } else { snap(t).clamp((self.from + LEAST).min(d), d) },
            Grip::Whole => {
                let len = self.to - self.from;
                self.from = snap(t.clamp(0.0, d - len)).min(d - len).max(0.0);
                self.to = (self.from + len).min(d);
            }
        }
        self.note = None;
        let at = if g == Grip::End { self.to - 1.0 / fps } else { self.from };
        self.seek(at);
    }
}

/// Oppløsningene det er vits i å velge mellom, lavest først.
fn choices(l: &Loaded) -> Vec<u32> {
    let all = l.info.qualities();
    let mut q: Vec<u32> = all.iter().copied().filter(|q| (700..=2200).contains(q)).take(3).collect();
    if q.is_empty() {
        q.extend(all.iter().copied().find(|q| *q <= 2200).or(all.last().copied()));
    }
    q.reverse();
    q
}

fn name_of(q: u32) -> String {
    match q {
        2100..=2200 => "4K".into(),
        q => format!("{q}p"),
    }
}

impl Ui {
    /// Bildet i miniatyrlageret, lagt på skjermkortet.
    fn film_sheet(&self, name: &str, thumbs: &mut HashMap<String, Thumb>) -> Option<ID2D1Bitmap> {
        self.picture(r(-9.0, -9.0, 1.0, 1.0), 0.0, name, thumbs);
        match thumbs.get(name) {
            Some(Thumb::Ready(_, b)) => b.clone(),
            _ => None,
        }
    }

    /// Filmstripen fra `t0` til `t1` over flaten `a`.
    fn film(&self, a: R, sheet: &ID2D1Bitmap, tiles: u32, t0: f64, t1: f64, d: f64) {
        let rt = self.rt.as_ref().unwrap();
        let tw = a.h * TILE.0 as f32 / TILE.1 as f32;
        let n = (a.w / tw).ceil() as u32;
        unsafe { rt.PushAxisAlignedClip(&a.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        for i in 0..n {
            let t = t0 + (t1 - t0) * ((i as f64 + 0.5) * tw as f64 / a.w as f64).min(1.0);
            let k = ((t / d * tiles as f64) as u32).min(tiles.saturating_sub(1));
            let (sx, sy) = ((k % STRIP_COLS * TILE.0) as f32, (k / STRIP_COLS * TILE.1) as f32);
            let src = r(sx, sy, TILE.0 as f32, TILE.1 as f32);
            unsafe { rt.DrawBitmap(sheet, Some(&r(a.x + i as f32 * tw, a.y, tw, a.h).d2d()), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&src.d2d())) };
        }
        unsafe { rt.PopAxisAlignedClip() };
    }

    pub(super) fn clip_page(&mut self, a: R, v: &mut View) {
        if v.clipper.is_none() {
            match Clipper::start(v.main, v.msg_clip) {
                Ok(c) => *v.clipper = Some(c),
                Err(e) => {
                    self.para(a.x + 24.0, 70.0, a.w - 48.0, &t!("Får ikke startet nettverket: {}", "Can't start the network: {}", e.message()), 13.0, ERROR, 0);
                    return;
                }
            }
        }
        let tools = v.clipper.as_ref().unwrap().read(|s| s.tools.clone());
        if tools != Tools::Ready {
            return self.clip_tools(a, tools, v);
        }
        let x = a.x + 24.0;
        let inner = a.w - 48.0;
        let c = v.clipper.as_mut().unwrap();
        let ready = c.read(|s| if let Stage::Ready(l) = &s.stage { Some(l.clone()) } else { None });

        // Lenken, og oppløsningen når videoen er kjent
        let qs = ready.as_ref().map(|l| choices(l)).unwrap_or_default();
        let names: Vec<String> = qs.iter().map(|q| name_of(*q)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let qw = if names.is_empty() { 0.0 } else { self.segments_width(&names) + 14.0 };
        let e = &mut *v.explore;
        if !std::mem::replace(&mut e.cutter.seen, true) && ready.is_none() {
            self.in_field = true;
        }
        let mut link = None;
        if let Some(l) = self.input.paste.take() {
            if parse_link(&l).is_some() {
                e.cutter.field.set(l.trim());
                link = parse_link(&l);
            }
        }
        let changed = self.field(r(x, 66.0, inner - qw, 40.0), &mut e.cutter.field, t!("Lim inn en YouTube-lenke", "Paste a YouTube link"), true);
        let enter = std::mem::take(&mut self.input.enter);
        if changed || enter {
            e.cutter.note = None;
            let typed = parse_link(&e.cutter.field.text);
            if e.cutter.field.text.trim().is_empty() {
                c.close();
            } else if typed.is_none() && enter {
                e.cutter.note = Some((false, t!("Dette er ikke en lenke til en YouTube-video.", "This isn't a link to a YouTube video.").into()));
            }
            link = typed.or(link);
        }
        if let Some(l) = link {
            self.open_clip(l, c, &mut e.cutter);
            return;
        }
        if qs.len() > 1 {
            let mut at = qs.iter().position(|q| *q == e.cutter.quality).unwrap_or(0);
            if self.segments(x + inner - qw + 14.0, 69.0, &names, &mut at, None) {
                e.cutter.quality = qs[at];
                e.cutter.note = None;
            }
        } else if let Some(n) = names.first() {
            self.text(r(x + inner - qw, 69.0, qw, 34.0), n, 13.0, REGULAR, MUTED, 2);
        }
        match ready {
            Some(l) => self.clip_editor(a, &l, v),
            None => self.clip_waiting(a, v),
        }
    }

    fn open_clip(&mut self, l: Link, c: &mut Clipper, k: &mut Cutter) {
        if c.read(|s| s.id != l.id || matches!(s.stage, Stage::Failed(_) | Stage::Empty)) {
            c.open(l);
        }
        (k.note, self.in_field, self.focus) = (None, false, None);
        self.again = true;
    }

    /// Før videoen er klar: tomt, på vei, eller noe gikk galt.
    fn clip_waiting(&mut self, a: R, v: &mut View) {
        let (x, inner) = (a.x + 24.0, a.w - 48.0);
        let c = v.clipper.as_mut().unwrap();
        enum Now {
            Empty,
            Looking(String, f32),
            Failed(String),
        }
        let (now, id, poster) = c.read(|s| {
            let now = match &s.stage {
                Stage::Looking { title, part } => Now::Looking(title.clone(), *part),
                Stage::Failed(e) => Now::Failed(e.clone()),
                _ => Now::Empty,
            };
            (now, s.id.clone(), s.poster.take())
        });
        let e = &mut *v.explore;
        let picture = format!("yt:{id}");
        if let Some(p) = poster {
            e.thumbs.insert(picture.clone(), Thumb::Ready(p, None));
        }
        let room = r(x, 118.0, inner, a.h - 118.0 - 120.0);
        let sw = inner.min(room.h * 16.0 / 9.0);
        let s = r(x + (inner - sw) / 2.0, room.y, sw, sw * 9.0 / 16.0);
        let below = s.y + s.h + 18.0;
        match now {
            Now::Empty => {
                let y = a.h * 0.42;
                self.text(r(x, y, inner, 28.0), t!("Lag en bakgrunn av en YouTube-video", "Make a wallpaper from a YouTube video"), 17.0, SEMIBOLD, TEXT, 1);
                self.para(x + inner / 2.0 - 230.0, y + 34.0, 460.0, t!("Kopier lenken til videoen og trykk Ctrl+V her. Så velger du akkurat den delen du vil ha.", "Copy the link to the video and press Ctrl+V here. Then choose exactly the part you want."), 13.5, MUTED, 1);
                if let Some((_, n)) = e.cutter.note.clone() {
                    self.text(r(x, 112.0, inner, 22.0), &n, 12.5, REGULAR, ERROR, 0);
                }
            }
            Now::Looking(title, part) => {
                self.fill(s, 0.0, CARD);
                self.picture(s, 0.0, &picture, &mut e.thumbs);
                let bar = r(s.x, s.y + s.h - 4.0, s.w, 4.0);
                self.fill(bar, 0.0, [0.0, 0.0, 0.0, 0.5]);
                // Det første steget har ingen kjent lengde, så da går en liten bit fram og tilbake.
                if title.is_empty() {
                    let k = self.sway();
                    self.fill(r(bar.x + (bar.w - 90.0) * k, bar.y, 90.0, bar.h), 0.0, self.accent);
                } else {
                    self.fill(r(bar.x, bar.y, bar.w * part.max(0.02), bar.h), 0.0, self.accent);
                }
                self.text(r(x, below, inner, 24.0), if title.is_empty() { t!("Finner videoen …", "Finding the video …") } else { &title }, 14.5, SEMIBOLD, TEXT, 1);
                let sub = if title.is_empty() { t!("YouTube bruker gjerne noen sekunder på å svare.", "YouTube usually takes a few seconds to answer.") } else { t!("Gjør klar forhåndsvisningen …", "Preparing the preview …") };
                self.text(r(x, below + 24.0, inner, 20.0), sub, 12.5, REGULAR, MUTED, 1);
            }
            Now::Failed(problem) => {
                let y = a.h * 0.42;
                self.para(x + inner / 2.0 - 260.0, y, 520.0, &problem, 14.5, TEXT, 1);
                if self.button(r(x + inner / 2.0 - 70.0, y + 62.0, 140.0, 36.0), t!("Prøv igjen", "Try again"), true) {
                    if let Some(l) = parse_link(&e.cutter.field.text) {
                        c.open(l);
                    }
                }
            }
        }
    }

    /// Fram og tilbake mellom 0 og 1, mens noe uten kjent lengde er i gang.
    fn sway(&mut self) -> f32 {
        if !self.motion || !self.allowed {
            return 0.0;
        }
        self.soon = true;
        let t = self.born.elapsed().as_secs_f32() / 2.4;
        0.5 - 0.5 * (t * std::f32::consts::TAU).cos()
    }

    fn clip_editor(&mut self, a: R, l: &Arc<Loaded>, v: &mut View) {
        let (x, inner) = (a.x + 24.0, a.w - 48.0);
        let target = self.chosen(v).filter(|_| inner >= 720.0);
        let screen = v.monitors.iter().find(|m| m.id == self.monitor).or(v.monitors.first());
        let shape = screen.map_or(16.0 / 9.0, |m| m.full.w() as f32 / m.full.h().max(1) as f32);
        let wish = screen.map_or(1080, |m| m.full.w().min(m.full.h()) as u32);
        let d = l.reach;
        let e = &mut *v.explore;
        let k = &mut e.cutter;
        let sheet_name = format!("yt:{}:film", l.info.id);
        if k.path != l.path {
            k.begin(l, wish);
            self.moving.remove(&VIEW);
            self.moving.remove(&(VIEW ^ 1));
        }
        let film = v.clipper.as_ref().and_then(|c| c.read(|s| s.strip.clone()));
        let tiles = film.as_ref().map_or(0, |f| f.1);
        if let (false, Some(f)) = (e.thumbs.contains_key(&sheet_name), &film) {
            e.thumbs.insert(sheet_name.clone(), Thumb::Ready(f.0.clone(), None));
        }
        let fps = l.info.pick(k.quality).map_or(30.0, |s| s.fps).clamp(5.0, 240.0);

        // Nedenfra og opp
        let y = a.h - 88.0;
        let long = d > 45.0;
        let over = r(x + 12.0, y - 34.0, inner - 24.0, 20.0);
        let strip = r(x + 12.0, if long { over.y - 62.0 } else { y - 68.0 }, inner - 24.0, 52.0);
        let times = strip.y - 34.0;

        // Utsnittet i tidslinjen følger klippet når ingen holder i det.
        let len = k.to - k.from;
        if k.grip.is_none() {
            let span = (len * 1.9).max(8.0).min(d);
            let mid = ((k.from + k.to) / 2.0).clamp(span / 2.0, d - span / 2.0);
            let least = (span / 2000.0) as f32;
            k.view = (self.glide(VIEW, (mid - span / 2.0) as f32, 0.35, least) as f64, self.glide(VIEW ^ 1, (mid + span / 2.0) as f32, 0.35, least) as f64);
        }
        let place = |t: f64, k: &Cutter| strip.x + ((t - k.view.0) / (k.view.1 - k.view.0)) as f32 * strip.w;
        let time = |x: f32, k: &Cutter| k.view.0 + ((x - strip.x) / strip.w) as f64 * (k.view.1 - k.view.0);

        // Grep: håndtakene først, så klippet, så resten av stripen
        let quiet = self.sound;
        let (sx, ex) = (place(k.from, k), place(k.to, k));
        let areas = [
            (Grip::Start, r(sx - 18.0, strip.y - 4.0, 24.0, strip.h + 8.0)),
            (Grip::End, r(ex - 6.0, strip.y - 4.0, 24.0, strip.h + 8.0)),
            (Grip::Whole, r(strip.x, strip.y, strip.w, strip.h)),
        ];
        let mut lit = None;
        for (g, area) in areas {
            let (id, hot, _) = self.press(area);
            lit = lit.or(hot.then_some(g));
            if self.active == Some(id) && self.input.pressed {
                let t = time(self.input.x, k);
                // Et trykk utenfor klippet flytter det dit.
                k.grab = match g {
                    Grip::Start => t - k.from,
                    Grip::End => t - k.to,
                    Grip::Whole if t < k.from || t > k.to => len / 2.0,
                    Grip::Whole => t - k.from,
                };
                (k.grip, k.last) = (Some(g), g);
            }
        }
        let mut jump = false;
        if long {
            let (id, _, _) = self.press(r(over.x - 12.0, over.y - 3.0, over.w + 24.0, over.h + 6.0));
            jump = self.active == Some(id) && self.input.down;
        }
        self.sound = quiet;
        if jump {
            let t = ((self.input.x - over.x) / over.w).clamp(0.0, 1.0) as f64 * d;
            k.put(Grip::Whole, t - len / 2.0, d, fps);
            (k.last, k.playing) = (Grip::Whole, false);
            // Den store stripen følger med uten å henge etter.
            let half = (k.view.1 - k.view.0) / 2.0;
            let mid = ((k.from + k.to) / 2.0).clamp(half, (d - half).max(half));
            self.moving.insert(VIEW, (mid - half) as f32);
            self.moving.insert(VIEW ^ 1, (mid + half) as f32);
            k.view = (mid - half, mid + half);
            self.again = true;
        }
        if let Some(g) = k.grip.filter(|_| self.input.down) {
            // Holdes det helt ute ved kanten, ruller tidslinjen videre.
            let span = k.view.1 - k.view.0;
            let step = span.min(60.0) * self.dt as f64 * 0.8;
            let (left, right) = (self.input.x < strip.x + 4.0 && k.view.0 > 0.0, self.input.x > strip.x + strip.w - 4.0 && k.view.1 < d);
            if left {
                k.view.0 = (k.view.0 - step).max(0.0);
            }
            if right {
                k.view.1 = (k.view.1 + step).min(d);
            }
            // Flyttes hele klippet, skal utsnittet være like langt hele veien.
            if g == Grip::Whole {
                let (a, b) = k.view;
                k.view = if left { (a, a + span) } else if right { (b - span, b) } else { (a, b) };
            }
            self.soon |= left || right;
            let before = (k.from, k.to);
            let t = time(self.input.x.clamp(strip.x, strip.x + strip.w), k) - k.grab;
            k.put(g, t, d, fps);
            if before == (k.from, k.to) && !self.input.pressed {
                // Ingenting flyttet seg: ikke hent det samme bildet om igjen.
                k.turn = k.turn.wrapping_sub(1);
            }
            k.playing = false;
        }
        if self.input.released && (k.grip.is_some() || !k.playing && self.active.is_some() && jump_ended(&over, &self.input, long)) {
            if k.grip.take() == Some(Grip::End) {
                // Vis de siste sekundene, og så runden rundt.
                let at = (k.to - 1.5).max(k.from);
                k.seek(at);
            } else {
                k.seek(k.from);
            }
            self.moving.insert(VIEW, k.view.0 as f32);
            self.moving.insert(VIEW ^ 1, k.view.1 as f32);
            (k.playing, self.focus, self.again) = (true, None, true);
        }

        // Ett bilde om gangen
        let mut nudge = match self.input.key {
            Some(Key::Left) if self.focus.is_none() => Some((k.last, -1.0)),
            Some(Key::Right) if self.focus.is_none() => Some((k.last, 1.0)),
            _ => None,
        };
        if nudge.is_some() {
            self.input.key = None;
        }

        // Tidene
        let label = [t!("Start", "Start"), t!("Slutt", "End")];
        for (i, g) in [Grip::Start, Grip::End].into_iter().enumerate() {
            let s = clock(if i == 0 { k.from } else { k.to }, 2);
            let (lw, vw) = (self.width(label[i], 13.0, REGULAR), 66.0f32.max(self.width(&s, 14.0, SEMIBOLD)));
            let full = lw + 8.0 + vw + 56.0;
            let tx = if i == 0 { x } else { x + inner - full };
            self.text(r(tx, times, lw + 2.0, 24.0), label[i], 13.0, REGULAR, MUTED, 0);
            self.text(r(tx + lw + 8.0, times, vw + 2.0, 24.0), &s, 14.0, SEMIBOLD, if k.last == g { self.accent } else { TEXT }, 0);
            for (n, right) in [false, true].into_iter().enumerate() {
                let cx = tx + lw + 8.0 + vw + 14.0 + n as f32 * 28.0;
                let (_, hit) = self.round(cx, times + 12.0, 12.0, CONTROL, CONTROL_HOT);
                self.chevron(cx, times + 12.0, right, TEXT);
                if hit {
                    nudge = Some((g, if right { 1.0 } else { -1.0 }));
                    self.focus = None;
                }
            }
        }
        self.text(r(x + inner / 2.0 - 100.0, times, 200.0, 24.0), &crate::lang::decimal(t!("{:.1} sekunder", "{:.1} seconds", k.to - k.from)), 13.0, REGULAR, MUTED, 1);
        if let Some((g, by)) = nudge {
            let now = if g == Grip::End { k.to } else { k.from };
            k.put(g, now + by / fps, d, fps);
            (k.last, k.playing) = (g, false);
            self.again = true;
        }

        // Tidslinjen
        let film = self.film_sheet(&sheet_name, &mut e.thumbs);
        let k = &mut e.cutter;
        let (sx, ex) = (place(k.from, k), place(k.to, k));
        self.fill(strip, 0.0, CARD);
        if let Some(b) = &film {
            self.film(strip, b, tiles, k.view.0, k.view.1, d);
        }
        let dim = [BODY[0], BODY[1], BODY[2], 0.74];
        self.fill(r(strip.x, strip.y, (sx - strip.x).max(0.0), strip.h), 0.0, dim);
        self.fill(r(ex, strip.y, (strip.x + strip.w - ex).max(0.0), strip.h), 0.0, dim);
        let now = if k.playing { (v.place as f64 / 1e7).clamp(k.from, k.to) } else { k.at };
        if k.grip.is_none() {
            let px = place(now, k).clamp(sx, ex - 2.0);
            self.fill(r(px, strip.y, 2.0, strip.h), 1.0, TEXT);
        }
        let gold = self.accent;
        let rt = self.rt.clone().unwrap();
        unsafe { rt.PushAxisAlignedClip(&r(strip.x - 12.0, strip.y - 4.0, strip.w + 24.0, strip.h + 8.0).d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
        for gy in [strip.y - 3.0, strip.y + strip.h] {
            self.fill(r(sx - 2.0, gy, ex - sx + 4.0, 3.0), 0.0, gold);
        }
        for (g, hx) in [(Grip::Start, sx - 12.0), (Grip::End, ex)] {
            let on = k.grip == Some(g) || k.grip.is_none() && lit == Some(g);
            self.fill(r(hx, strip.y - 3.0, 12.0, strip.h + 6.0), 3.5, if on { mix(gold, TEXT, 0.35) } else { gold });
            self.fill(r(hx + 5.0, strip.y + strip.h / 2.0 - 8.0, 2.0, 16.0), 1.0, self.on_accent);
        }
        unsafe { rt.PopAxisAlignedClip() };
        if long {
            self.fill(over, 0.0, CARD);
            if let Some(b) = &film {
                self.film(over, b, tiles, 0.0, d, d);
            }
            self.fill(over, 0.0, [BODY[0], BODY[1], BODY[2], 0.55]);
            let p = |t: f64| over.x + (t / d) as f32 * over.w;
            let w = (p(k.to) - p(k.from)).max(5.0);
            let m = r(p(k.from).min(over.x + over.w - w), over.y - 2.0, w, over.h + 4.0);
            self.fill(m, 2.0, [gold[0], gold[1], gold[2], 0.35]);
            self.stroke(m, 2.0, gold, 1.5);
        }

        // Bildet, i samme form som skjermen
        let (top, room) = (118.0, times - 12.0 - 118.0);
        let sw = inner.min(room * shape);
        let sh = sw / shape;
        let s = r(x + (inner - sw) / 2.0, top + (room - sh) / 2.0, sw, sh);
        self.fill(s, 0.0, CARD);
        let bad = v.infos.iter().find(|f| f.path == l.path && f.error).map(|f| f.text.clone());
        if let Some(b) = bad {
            self.text(s, &b, 13.0, REGULAR, ERROR, 1);
        } else if s.h > 40.0 {
            let px = |v: f32, d: f32| (v * d / 96.0).round() as i32;
            self.stage = Some((l.path.clone(), crate::geometry::Rect::new(px(s.x, self.dpi), px(s.y, self.dpi), px(s.x + s.w, self.dpi), px(s.y + s.h, self.dpi)), false));
            let t = |s: f64| (s * 1e7).round() as i64;
            self.trim = Some((Trim { from: t(k.from), to: t(k.to), at: t(k.at), turn: k.turn }, k.playing));
            self.soon |= k.playing;
        }

        // Spill og pause
        let (_, hit) = self.round(x + 18.0, y + 24.0, 18.0, CONTROL, CONTROL_HOT);
        let space = self.focus.is_none() && self.input.key == Some(Key::Activate);
        if space {
            self.input.key = None;
        }
        if hit || space {
            k.playing = !k.playing;
            if !k.playing {
                k.at = now;
            }
            (self.focus, self.again) = (None, true);
        }
        let (cx, cy) = (x + 18.0, y + 24.0);
        if k.playing {
            self.fill(r(cx - 5.5, cy - 6.5, 4.0, 13.0), 1.0, TEXT);
            self.fill(r(cx + 1.5, cy - 6.5, 4.0, 13.0), 1.0, TEXT);
        } else {
            for i in 0..11 {
                let t = i as f32;
                self.fill(r(cx - 4.0 + t, cy - 6.5 + t * 0.6, 1.4, 13.0 - t * 1.2), 0.0, TEXT);
            }
        }

        // Valget
        let c = v.clipper.as_mut().unwrap();
        let (work, problem) = c.read(|s| (s.work.as_ref().map(|w| (w.part, w.step)), s.problem.clone()));
        let label = match (&work, &target) {
            (Some((_, Step::Starting)), _) => t!("Starter … Avbryt", "Starting … Cancel").into(),
            (Some((p, Step::Cutting)), _) => t!("Klipper {}. Avbryt", "Clipping {}. Cancel", percent(p * 100.0)),
            (Some((p, Step::Fetching)), _) => t!("Henter {}. Avbryt", "Fetching {}. Cancel", percent(p * 100.0)),
            (None, Some(s)) => t!("Klipp og bruk på {}", "Clip and use on {}", s),
            (None, None) => t!("Klipp og bruk", "Clip and use").into(),
        };
        let mw = (self.width(&label, 13.0, SEMIBOLD) + 32.0).clamp(226.0, 380.0);
        let main = r(x + inner - mw, y + 5.0, mw, 38.0);
        if let Some((p, step)) = work {
            let (id, hot, hit) = self.press(main);
            self.fill(main, 6.0, if hot { CONTROL_HOT } else { CONTROL });
            if step == Step::Starting {
                let k = self.sway();
                self.fill(r(main.x + (main.w - 60.0) * k, main.y + main.h - 4.0, 60.0, 4.0), 2.0, self.accent);
            } else {
                self.fill(r(main.x, main.y + main.h - 4.0, main.w * p.clamp(0.0, 1.0), 4.0), 2.0, self.accent);
            }
            self.text(main, &label, 13.0, REGULAR, TEXT, 1);
            self.ring(id, main, 6.0);
            if hit {
                c.cancel();
            }
        } else if self.button(main, &label, true) {
            let whole_end = k.to >= d - 0.01 && l.reach >= l.info.secs;
            let to = if whole_end { l.info.secs } else { k.to };
            c.cut(l.clone(), Choice { from: k.from, to, quality: k.quality, monitor: self.monitor.clone(), only: self.single });
            (k.note, self.focus, self.again) = (None, None, true);
        }

        // Hva dette er
        let tx = x + 52.0;
        let tw = main.x - tx - 16.0;
        self.text(r(tx, y + 3.0, tw, 22.0), &l.info.title, 14.5, SEMIBOLD, TEXT, 0);
        let line = r(tx, y + 25.0, tw, 20.0);
        if let Some(p) = problem {
            self.text(line, &p, 12.5, REGULAR, ERROR, 0);
        } else if let Some((good, n)) = k.note.clone() {
            self.text(line, &n, 12.5, REGULAR, if good { self.accent } else { ERROR }, 0);
        } else {
            let who = t!("{} på YouTube", "{} on YouTube", l.info.channel);
            let w = self.width(&who, 12.5, REGULAR);
            if w <= tw && self.link(tx, y + 25.0, &who, 12.5).1 {
                self.actions.push(Action::Open(watch_url(&l.info.id)));
            }
            let more = if l.reach < l.info.secs { t!(" · viser den første timen av {}", " · showing the first hour of {}", clock(l.info.secs, 0)) } else { format!(" · {}", clock(l.info.secs, 0)) };
            if w + self.width(&more, 12.5, REGULAR) <= tw {
                self.text(r(tx + w + 1.0, y + 25.0, tw - w, 20.0), &more, 12.5, REGULAR, MUTED, 0);
            }
        }
    }

    /// Første gang: hva som trengs, og hvor det kommer fra.
    fn clip_tools(&mut self, a: R, now: Tools, v: &mut View) {
        let w = (a.w - 64.0).min(560.0);
        let x = a.x + (a.w - w) / 2.0;
        let mut y = 96.0;
        self.text(r(x, y, w, 28.0), t!("Lag bakgrunner av YouTube-videoer", "Make wallpapers from YouTube videos"), 18.0, SEMIBOLD, TEXT, 0);
        y += 36.0;
        y += self.para(x, y, w, t!("Lim inn en lenke, dra i to håndtak, og få akkurat den delen du vil ha i biblioteket.", "Paste a link, drag two handles, and get exactly the part you want in your library."), 13.5, MUTED, 0) + 16.0;
        y += self.para(x, y, w, t!("Motiv trenger tre gratis verktøy til dette: yt-dlp, ffmpeg og Deno. De hentes fra de offisielle sidene på GitHub, bare denne ene gangen. Det er omtrent 140 MB å laste ned, og de tar 350 MB på disken. Du kan fjerne dem igjen under System.", "Motiv needs three free tools for this: yt-dlp, ffmpeg and Deno. They come from the official pages on GitHub, just this once. It's about 140 MB to download, and they take up 350 MB on the disk. You can remove them again under System."), 13.5, TEXT, 0) + 22.0;
        let c = v.clipper.as_mut().unwrap();
        if let Tools::Fetching(done, total) = now {
            let k = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let bar = r(x, y + 4.0, w, 6.0);
            self.fill(bar, 3.0, CONTROL);
            self.fill(r(bar.x, bar.y, (bar.w * k).max(6.0), bar.h), 3.0, self.accent);
            let s = if total > 0 && done >= total { t!("Pakker ut …", "Unpacking …").to_string() } else { t!("Henter verktøyene, {}", "Getting the tools, {}", percent(k * 100.0)) };
            self.text(r(x, y + 18.0, w - 110.0, 34.0), &s, 13.0, REGULAR, MUTED, 0);
            if self.button(r(x + w - 100.0, y + 20.0, 100.0, 32.0), t!("Avbryt", "Cancel"), false) {
                c.cancel();
            }
            y += 60.0;
        } else {
            if let Tools::Failed(e) = &now {
                y += self.para(x, y, w, &t!("Fikk ikke hentet alt. {e}", "Couldn't get everything. {e}",), 13.0, ERROR, 0) + 12.0;
            }
            if self.button(r(x, y, 170.0, 38.0), if matches!(now, Tools::Failed(_)) { t!("Prøv igjen", "Try again") } else { t!("Hent verktøyene", "Get the tools") }, true) {
                c.install();
                self.again = true;
            }
            y += 60.0;
        }
        self.para(x, y, w, t!("YouTubes vilkår tillater vanligvis ikke nedlasting uten samtykke. Bruk det til egne videoer og annet du har lov til å lagre.", "YouTube's terms usually don't allow downloading without consent. Use it for your own videos and others you're allowed to save."), 12.5, MUTED, 0);
    }
}

/// Slapp brukeren nettopp oversikten?
fn jump_ended(over: &R, i: &Input, long: bool) -> bool {
    long && i.y >= over.y - 40.0 && i.y <= over.y + over.h + 40.0
}
