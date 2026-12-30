//! Sidene for været og skjermspareren.

use super::*;
use crate::weather::{Air, CREDIT};

/// Stedet brukeren er i ferd med å skrive inn
#[derive(Default)]
pub struct Placing {
    open: bool,
    pub field: Field,
}

/// En prøve av et bestemt vær, som varer en liten stund
#[derive(Clone, Copy)]
pub struct Trial {
    which: usize,
    pub air: Air,
    pub until: Instant,
}

const TRIAL: std::time::Duration = std::time::Duration::from_secs(25);

fn samples() -> [(&'static str, Air); 4] {
    let none = Air::default();
    [
        (t!("Regn", "Rain"), Air { rain: 0.65, wind: 0.35, fog: 0.05, ..none }),
        (t!("Snø", "Snow"), Air { snow: 0.65, wind: 0.25, ..none }),
        (t!("Tåke", "Fog"), Air { fog: 0.8, wind: 0.15, ..none }),
        (t!("Torden", "Thunder"), Air { rain: 0.9, wind: 0.5, fog: 0.14, storm: 1.0, ..none }),
    ]
}

impl Ui {
    /// Lukker stedssøket uten å velge noe. Gir true hvis det var åpent.
    pub fn cancel_placing(&mut self) -> bool {
        let was = std::mem::take(&mut self.placing).open;
        self.in_field &= !was;
        was
    }

    /// Ber motoren spille `path` på plassen `a` i vinduet. Venter til siden har falt til ro.
    fn play_in(&mut self, a: R, view: R, path: &str, sky: bool) {
        if self.settled() && a.y >= view.y && a.y + a.h <= view.y + view.h {
            let k = self.dpi / 96.0;
            let px = |v: f32| (v * k).round() as i32;
            self.stage = Some((path.to_string(), crate::geometry::Rect::new(px(a.x), px(a.y), px(a.x + a.w), px(a.y + a.h)), sky));
        }
    }

    /// Bakgrunnen på skjermen brukeren holder på med, eller et motiv når den er tom.
    pub(super) fn shown(&mut self, v: &View) -> String {
        if !v.monitors.iter().any(|m| m.id == self.monitor) {
            self.monitor = v.monitors.iter().find(|m| m.primary).or(v.monitors.first()).map(|m| m.id.clone()).unwrap_or_default();
        }
        let file = v.cfg.file_for(&self.monitor);
        if file.is_empty() { "motiv:sea".into() } else { file.to_string() }
    }

    /// Et stort, levende bilde av `file` i en kolonne. Gir bunnen av det.
    pub(super) fn living(&mut self, x: f32, y: f32, w: f32, view: R, file: &str, v: &mut View) -> f32 {
        let s = r(x + 8.0, y + 16.0, w - 16.0, ((w - 16.0) * 9.0 / 16.0).round());
        self.frames(s, 0.0, 1.0, 2.5);
        self.fill(s, 0.0, OX);
        self.picture(s, 0.0, file, v.thumbs);
        let sky = v.cfg.weather && !scenes::has_weather(file) && v.cfg.item(file).is_none_or(|i| i.look.weather);
        self.play_in(s, view, file, sky);
        s.y + s.h
    }

    pub(super) fn weather(&mut self, a: R, v: &mut View) {
        let (view, mut x, mut y, mut w) = self.sheet(a, t!("Vær", "Weather"));
        let y0 = y;
        if v.trial.is_some_and(|t| t.until <= Instant::now()) {
            *v.trial = None;
        }

        // Bakgrunnen din med været på, så du ser det også når skrivebordet er dekket.
        if !v.monitors.iter().any(|m| m.id == self.monitor) {
            self.monitor = v.monitors.iter().find(|m| m.primary).or(v.monitors.first()).map(|m| m.id.clone()).unwrap_or_default();
        }
        let file = v.cfg.file_for(&self.monitor).to_string();
        let file = if file.is_empty() || scenes::has_weather(&file) { "motiv:forest".to_string() } else { file };
        // Med to kolonner får bildet hele den venstre, og teksten står under.
        let two = self.two;
        let pw = if two { w - 16.0 } else { (w * 0.5).min(400.0) };
        let s = r(x + 8.0, y + 16.0, pw, (pw * 9.0 / 16.0).round());
        self.frames(s, 0.0, 1.0, 2.5);
        self.fill(s, 0.0, OX);
        self.picture(s, 0.0, &file, v.thumbs);
        self.play_in(s, view, &file, true);

        let (tx, ty) = if two { (s.x, s.y + s.h + 28.0) } else { (s.x + s.w + 30.0, s.y) };
        let tw = x + w - tx;
        let now = v.forecast.now().cloned();
        let (head, about) = if let Some(t) = &*v.trial {
            (samples()[t.which].0.to_string(), t!("Bare en prøve. Den går over av seg selv.", "Just a sample. It passes by itself.").to_string())
        } else if !v.cfg.weather {
            (t!("Været er slått av", "Weather is off").to_string(), t!("Du kan prøve det her før du slår det på.", "You can try it here before turning it on.").to_string())
        } else if v.cfg.place.is_empty() {
            (t!("Hvor er du?", "Where are you?").to_string(), t!("Velg et sted under, så følger været med.", "Choose a place below, and the weather follows.").to_string())
        } else if let Some(n) = &now {
            let age = match v.forecast.age().unwrap_or(0) {
                0 | 1 => t!("Oppdatert nå nettopp.", "Updated just now.").to_string(),
                m if m < 60 => t!("Oppdatert for {m} minutter siden.", "Updated {m} minutes ago.",),
                _ => t!("Oppdatert for over en time siden.", "Updated more than an hour ago.").to_string(),
            };
            let calm = if n.air.calm() { t!("Ingen nedbør nå, så bakgrunnen er som vanlig. ", "Nothing is falling now, so the wallpaper looks as usual. ") } else { "" };
            (n.text(), format!("{calm}{age}"))
        } else if let Some(p) = &v.forecast.problem {
            (t!("Ingen værmelding", "No forecast").to_string(), format!("{} {}", p.text(), t!("Motiv prøver igjen av seg selv.", "Motiv tries again by itself.")))
        } else {
            (t!("Henter været …", "Getting the weather …").to_string(), v.cfg.place.clone())
        };
        self.text(r(tx, ty - 4.0, tw, 30.0), &head, 20.0, SEMIBOLD, TEXT, 0);
        let h = self.para(tx, ty + 30.0, tw, &about, 13.0, MUTED, 0);
        let mut cy = if two { ty + 66.0 + h } else { (ty + 44.0 + h).max(s.y + s.h - 66.0) };
        self.text(r(tx, cy - 22.0, tw, 20.0), t!("Prøv", "Try"), 12.5, REGULAR, MUTED, 0);
        cy += 4.0;
        let mut cx = tx;
        for (i, (label, air)) in samples().into_iter().enumerate() {
            let cw = self.width(label, 12.5, REGULAR) + 28.0;
            if cx + cw > tx + tw {
                (cx, cy) = (tx, cy + 36.0);
            }
            let on = v.trial.is_some_and(|t| t.which == i);
            if self.chip(r(cx, cy, cw, 30.0), label, on) {
                *v.trial = (!on).then(|| Trial { which: i, air, until: Instant::now() + TRIAL });
            }
            cx += cw + 8.0;
        }
        y = (s.y + s.h).max(cy + 30.0) + 18.0;
        if !two {
            self.fill(r(x, y, w, 1.0), 0.0, LINE);
        }
        let left = self.next_column(&mut x, &mut y, y0, &mut w);

        let was = v.cfg.weather;
        self.row_toggle(x, &mut y, w, t!("Vær på bakgrunnen", "Weather on the wallpaper"), t!("Regn, snø, sludd, tåke og torden følger værmeldingen der du bor.", "Rain, snow, sleet, fog and thunder follow the forecast where you live."), &mut v.cfg.weather);
        if v.cfg.weather && !was && v.cfg.place.is_empty() {
            (self.placing.open, self.in_field) = (true, true);
        }

        if v.cfg.place.is_empty() || self.placing.open {
            self.place(x, &mut y, w, v);
        } else {
            let place = v.cfg.place.clone();
            let (bx, by) = self.row(x, &mut y, w, 120.0, t!("Sted", "Place"), &place);
            if self.button(r(bx, by, 120.0, 34.0), t!("Bytt sted", "Change place"), false) {
                (self.placing, self.in_field) = (Placing { open: true, ..Default::default() }, true);
                v.forecast.places = None;
            }
        }
        y += 16.0;
        y += self.para(x, y, w, t!("Motiv sender bare stedet du har valgt, avrundet til nærmeste kilometer. Det skjer hvert 20. minutt mens været er på.", "Motiv only sends the place you chose, rounded to the nearest kilometre. It does so every 20 minutes while the weather is on."), 12.5, MUTED, 0) + 6.0;
        if self.link(x, y, t!("Værdata fra Open-Meteo.com", "Weather data by Open-Meteo.com"), 12.5).1 {
            self.actions.push(Action::Open(CREDIT.into()));
        }
        self.end_scroll(view, (y + 20.0).max(left) - y0 + 24.0);
    }

    /// Søkefeltet for stedet, med treffene under.
    fn place(&mut self, x: f32, y: &mut f32, w: f32, v: &mut View) {
        self.text(r(x, *y + 14.0, w, 20.0), t!("Sted", "Place"), 14.0, REGULAR, TEXT, 0);
        let chosen = !v.cfg.place.is_empty();
        let fw = if chosen { w - 130.0 } else { w };
        let mut f = std::mem::take(&mut self.placing.field);
        if self.field(r(x, *y + 42.0, fw, 38.0), &mut f, t!("Byen eller stedet der du bor", "The town or place where you live"), true) {
            self.actions.push(Action::PlaceSoon);
        }
        let empty = f.text.trim().chars().count() < 2;
        self.placing.field = f;
        if chosen && self.button(r(x + w - 120.0, *y + 42.0, 120.0, 38.0), t!("Avbryt", "Cancel"), false) {
            (self.placing, self.in_field) = (Placing::default(), false);
            v.forecast.places = None;
            *y += 98.0;
            return;
        }
        *y += 90.0;
        let enter = std::mem::take(&mut self.input.enter);
        let mut take = None;
        match v.forecast.places.as_ref().filter(|_| !empty) {
            Some(Ok(list)) if list.is_empty() => {
                self.text(r(x, *y, w, 24.0), t!("Fant ikke noe sted med det navnet.", "Found no place with that name."), 13.0, REGULAR, MUTED, 0);
                *y += 32.0;
            }
            Some(Ok(list)) => {
                for (i, p) in list.iter().enumerate() {
                    let b = r(x, *y, fw, 36.0);
                    let (id, hot, hit) = self.press(b);
                    self.fill(b, 6.0, if hot { CONTROL_HOT } else { CARD });
                    self.text(r(b.x + 14.0, b.y, b.w - 28.0, b.h), &p.name, 13.5, REGULAR, TEXT, 0);
                    self.ring(id, b, 6.0);
                    if hit || enter && i == 0 {
                        take = Some(p.clone());
                    }
                    *y += 40.0;
                }
            }
            Some(Err(e)) => {
                let e = e.text();
                *y += self.para(x, *y, w, &e, 13.0, ERROR, 0) + 12.0;
            }
            None => {}
        }
        if let Some(p) = take {
            // Første gang er det for å få været på. Senere rører vi ikke bryteren.
            v.cfg.weather |= !chosen;
            (v.cfg.place, v.cfg.lat, v.cfg.lon) = (p.name, (p.lat * 100.0).round() / 100.0, (p.lon * 100.0).round() / 100.0);
            (self.placing, self.in_field) = (Placing::default(), false);
            v.forecast.places = None;
            self.sound = Some(Sound::On);
            self.again = true;
        }
        self.fill(r(x, *y + 4.0, w, 1.0), 0.0, LINE);
        *y += 5.0;
    }

    pub(super) fn saver(&mut self, a: R, v: &mut View) {
        let (view, mut x, mut y, mut w) = self.sheet(a, t!("Skjermsparer", "Screen saver"));
        let y0 = y;
        let mut left = y;
        if self.two {
            let file = if v.cfg.saver_motifs { "motiv:sea".to_string() } else { self.shown(v) };
            y = self.living(x, y, w, view, &file, v);
            left = self.next_column(&mut x, &mut y, y0, &mut w);
        }
        const MIN: [u32; 5] = [0, 5, 10, 15, 30];
        let mut at = Self::pick(&MIN, v.cfg.saver_min);
        if self.row_choice(x, &mut y, w, t!("Start etter", "Start after"), t!("Når du ikke har rørt mus eller tastatur. Venter mens du ser film, spiller eller viser noe i fullskjerm.", "When you haven't touched the mouse or keyboard. Waits while you watch films, play games or present in full screen."), &[t!("Av", "Off"), "5 min", "10 min", "15 min", "30 min"], &mut at) {
            v.cfg.saver_min = MIN[at];
        }
        let mut at = v.cfg.saver_motifs as usize;
        let about = if v.cfg.saver_motifs { t!("De innebygde motivene, med et nytt hvert tredje minutt.", "The built-in motifs, with a new one every three minutes.") } else { t!("Det samme som på skrivebordet, uten ikoner og oppgavelinje.", "The same as on the desktop, without icons and taskbar.") };
        if self.row_choice(x, &mut y, w, t!("Viser", "Shows"), about, &[t!("Bakgrunnen din", "Your wallpaper"), t!("Motivene på omgang", "The motifs in turn")], &mut at) {
            v.cfg.saver_motifs = at == 1;
        }
        let (bx, by) = self.row(x, &mut y, w, 120.0, t!("Se hvordan det blir", "See how it looks"), t!("Rør musen eller en tast for å komme tilbake.", "Move the mouse or press a key to come back."));
        if self.button(r(bx, by, 120.0, 34.0), t!("Vis nå", "Show now"), false) {
            self.actions.push(Action::Saver);
        }
        y += 16.0;
        y += self.para(x, y, w, t!("Skjermspareren låser ikke PC-en. Skjermen slår seg av som før, etter det du har valgt i Windows.", "The screen saver doesn't lock the PC. The screen turns off as before, following what you chose in Windows."), 12.5, MUTED, 0);
        self.end_scroll(view, y.max(left) - y0 + 24.0);
    }
}
