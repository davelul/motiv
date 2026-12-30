//! Guiden som møter deg første gang: språk, bakgrunn, slik virker det, og fast plass på PC-en.

use super::*;

const STEPS: usize = 4;

#[derive(Default)]
pub struct Tour {
    step: usize,
    /// Høyden på teksten i hvert steg, så den kan stå midt på
    tall: [f32; STEPS],
    /// Valgene i siste steg: Start-menyen og oppstart. None til guiden er åpnet.
    wish: Option<(bool, bool)>,
    /// Åpnet på nytt fra System. Da viser bryterne det som gjelder nå.
    pub again: bool,
    pub problem: Option<String>,
}

/// Liten, rolig bølge fra 0 til 1 mellom to tidspunkter
fn rise(t: f32, from: f32, to: f32) -> f32 {
    let k = ((t - from) / (to - from)).clamp(0.0, 1.0);
    k * k * (3.0 - 2.0 * k)
}

impl Ui {
    fn step_to(&mut self, to: usize, v: &mut View) {
        if to == self.tour.step || to >= STEPS {
            return;
        }
        self.sound = Some(Sound::Turn(to as u8));
        self.turn(if to > self.tour.step { 1.0 } else { -1.0 });
        self.tour.step = to;
        self.tour.problem = None;
        self.focus = None;
        self.again = true;
        // Noe skal vises på skrivebordet når du kommer hit, ellers er det ikke noe å se.
        if to == 1 && v.monitors.iter().all(|m| v.cfg.file_for(&m.id).is_empty()) {
            v.cfg.shared = "motiv:sea".into();
        }
    }

    pub(super) fn welcome(&mut self, a: R, v: &mut View) {
        if let Some(forward) = self.input.travel.take() {
            let to = if forward { self.tour.step + 1 } else { self.tour.step.saturating_sub(1) };
            self.step_to(to, v);
        }
        if self.tour.wish.is_none() {
            self.tour.wish = Some(if self.tour.again { (v.installed, v.autostart) } else { (true, true) });
        }
        let edge = (a.w * 0.04).clamp(32.0, 64.0);
        self.emblem(edge, 22.0, 34.0, true);
        self.name(edge + 46.0, 30.0, 17.0, TEXT);

        let away = self.glide(TURN, 0.0, 0.20, 0.01);
        let step = self.tour.step;
        let (top, foot) = (76.0, a.h - 78.0);
        let room = a.w - edge * 2.0;
        let gap = 52.0;
        let lw = ((room - gap) * 0.55).max(room - gap - 520.0).min((foot - top) * 16.0 / 9.0);
        let lh = (lw * 9.0 / 16.0).round();
        let s = r(edge + 8.0, (top + (foot - top - lh) / 2.0).round(), lw - 8.0, lh);
        self.scene(s, v);

        let x = edge + lw + gap;
        let w = (a.w - edge - x).min(520.0);
        let y0 = (top + ((foot - top) - self.tour.tall[step]).max(0.0) / 2.0).round();
        self.shift = (self.way * away * 18.0 * self.dpi / 96.0).round() * 96.0 / self.dpi;
        self.move_by(self.shift);
        let y = match step {
            0 => self.hello(x, y0, w, v),
            1 => self.choose(x, y0, w, v),
            2 => self.manners(x, y0, w),
            _ => self.settle(x, y0, w, v),
        };
        self.shift = 0.0;
        self.move_by(0.0);
        if (y - y0 - self.tour.tall[step]).abs() > 0.5 {
            self.tour.tall[step] = y - y0;
            self.again = true;
        }
        if away > 0.0 {
            self.fill(r(x - 8.0, top - 14.0, a.w - x + 8.0, foot - top + 24.0), 0.0, [BODY[0], BODY[1], BODY[2], away]);
        }

        // Hvor langt du er kommet, og knappene.
        let by = a.h - 58.0;
        let at = self.glide(key("guide"), step as f32, 0.22, 0.01);
        for i in 0..STEPS {
            let near = (1.0 - (at - i as f32).abs()).clamp(0.0, 1.0);
            let before: f32 = (0..i).map(|j| 16.0 + 18.0 * (1.0 - (at - j as f32).abs()).clamp(0.0, 1.0)).sum();
            self.fill(r(edge + before, by + 15.0, 8.0 + 18.0 * near, 8.0), 4.0, mix(CONTROL_HOT, self.accent, near));
        }
        let last = step + 1 == STEPS;
        let label = match step {
            0 => t!("Kom i gang", "Get started"),
            _ if last => t!("Ferdig", "Done"),
            _ => t!("Neste", "Next"),
        };
        let nw = 132.0;
        let enter = self.focus.is_none() && self.input.key == Some(Key::Activate);
        if enter {
            self.input.key = None;
        }
        let arrow = match self.input.key {
            Some(Key::Right) if !last => 1,
            Some(Key::Left) if step > 0 => -1,
            _ => 0,
        };
        let next = self.button(r(a.w - edge - nw, by, nw, 38.0), label, true) || enter || arrow > 0;
        let back = step > 0 && self.button(r(a.w - edge - nw - 108.0, by, 98.0, 38.0), t!("Tilbake", "Back"), false) || arrow < 0;
        let skip = t!("Hopp over", "Skip");
        let sw = self.width(skip, 13.0, REGULAR);
        if !last && self.link(a.w - edge - sw, 29.0, skip, 13.0).1 {
            self.leave(v);
        } else if next && last {
            let (menu, auto) = self.tour.wish.unwrap_or_default();
            self.actions.push(Action::Settle { menu, auto });
        } else if next {
            self.step_to(step + 1, v);
        } else if back {
            self.step_to(step - 1, v);
        }
    }

    fn leave(&mut self, v: &mut View) {
        v.cfg.tour = false;
        self.finish();
    }

    /// Guiden er ferdig: biblioteket glir inn i stedet.
    pub fn finish(&mut self) {
        self.tour = Tour::default();
        self.focus = None;
        self.page = Page::Wallpapers;
        (self.scroll, self.content) = ([0.0; 2], [0.0; 2]);
        self.turn(1.0);
        self.again = true;
    }

    fn heading(&mut self, x: f32, y: f32, w: f32, title: &str, about: &str) -> f32 {
        self.text(r(x, y, w, 36.0), title, 26.0, SEMIBOLD, TEXT, 0);
        let y = y + 44.0;
        y + self.para(x, y, w, about, 14.0, MUTED, 0) + 22.0
    }

    /// Til venstre: bakgrunnen din, levende. I steget om hvordan det virker, en liten PC i stedet.
    fn scene(&mut self, s: R, v: &mut View) {
        let file = self.shown(v);
        self.frames(s, 0.0, 1.0, 3.0);
        self.fill(s, 0.0, OX);
        self.picture(s, 0.0, &file, v.thumbs);
        if self.tour.step == 2 {
            return self.desk(s);
        }
        let k = self.dpi / 96.0;
        let px = |v: f32| (v * k).round() as i32;
        let sky = v.cfg.weather && !scenes::has_weather(&file) && v.cfg.item(&file).is_none_or(|i| i.look.weather);
        self.stage = Some((file, crate::geometry::Rect::new(px(s.x), px(s.y), px(s.x + s.w), px(s.y + s.h)), sky));
    }

    /// Et skrivebord i miniatyr: et vindu kommer fram, bakgrunnen tar pause, og ikonet slukner.
    fn desk(&mut self, s: R) {
        let moves = self.motion && self.allowed;
        let t = if moves { self.born.elapsed().as_secs_f32() % 7.0 } else { 0.0 };
        let over = rise(t, 2.2, 2.7) - rise(t, 5.6, 6.1);
        let rests = rise(t, 2.5, 2.9) - rise(t, 5.8, 6.2);
        let u = s.w / 100.0;
        unsafe { self.rt.as_ref().unwrap().PushAxisAlignedClip(&s.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
        self.fill(s, 0.0, shade(0.5 * rests));
        let bar = r(s.x, s.y + s.h - 6.4 * u, s.w, 6.4 * u);
        if over > 0.0 {
            let win = r(s.x + 17.0 * u, s.y + 8.0 * u + (1.0 - over) * 46.0 * u, 58.0 * u, 34.0 * u);
            self.fill(win.inset(-0.3 * u), 1.6 * u, LINE);
            self.fill(win, 1.4 * u, CARD);
            self.fill(r(win.x, win.y + 1.4 * u, win.w, 3.4 * u), 0.0, RAIL);
            self.fill(r(win.x, win.y, win.w, 3.4 * u), 1.4 * u, RAIL);
            for i in 0..3 {
                self.dot(win.x + win.w - (2.6 + 2.6 * i as f32) * u, win.y + 2.4 * u, 0.6 * u, MUTED);
            }
            for (i, k) in [0.82, 0.64, 0.74, 0.40].into_iter().enumerate() {
                self.fill(r(win.x + 4.0 * u, win.y + (9.0 + 5.4 * i as f32) * u, (win.w - 8.0 * u) * k, 1.8 * u), 0.9 * u, CONTROL_HOT);
            }
        }
        self.fill(bar, 0.0, RAIL);
        for i in 0..5 {
            self.fill(r(s.x + s.w / 2.0 + (i as f32 * 5.4 - 12.4) * u, bar.y + 1.7 * u, 3.0 * u, 3.0 * u), 0.7 * u, CONTROL_HOT);
        }
        // Ikonet i systemstatusfeltet, og en lapp som peker på det.
        let ico = r(s.x + s.w - 14.0 * u, bar.y + 1.2 * u, 4.0 * u, 4.0 * u);
        self.emblem(ico.x, ico.y, ico.w, rests < 0.5);
        self.stroke(ico.inset(-0.8 * u), 1.4 * u, self.accent, 1.5);
        self.fill(r(s.x + s.w - 7.0 * u, bar.y + 2.8 * u, 4.6 * u, 0.9 * u), 0.4 * u, MUTED);
        let say = if rests < 0.5 { t!("Lyser: spiller", "Lit: playing") } else { t!("Mørkt: på pause", "Dark: paused") };
        let tw = self.width(say, 12.5, SEMIBOLD) + 24.0;
        let tip = r((ico.x + ico.w / 2.0 - tw / 2.0).min(s.x + s.w - tw - 8.0), ico.y - 0.8 * u - 40.0, tw, 28.0);
        self.fill(tip, 6.0, self.accent);
        self.fill(r(ico.x + ico.w / 2.0 - 1.0, tip.y + tip.h, 2.0, 9.0), 0.0, self.accent);
        self.text(tip, say, 12.5, SEMIBOLD, self.on_accent, 1);
        unsafe { self.rt.as_ref().unwrap().PopAxisAlignedClip() };
        self.soon |= moves;
    }

    fn hello(&mut self, x: f32, y: f32, w: f32, v: &mut View) -> f32 {
        let mut y = self.heading(
            x, y, w,
            t!("Velkommen til Motiv", "Welcome to Motiv"),
            t!("Motiv gir deg levende bakgrunner på skrivebordet: video, GIF og motiver som tegnes mens du ser på.", "Motiv gives you living wallpapers on the desktop: video, GIF, and motifs drawn as you watch."),
        );
        self.text(r(x, y, w, 20.0), t!("Språk", "Language"), 13.0, REGULAR, MUTED, 0);
        y += 26.0;
        let mut at = crate::lang::english() as usize;
        if self.segments(x, y, &["Norsk", "English"], &mut at, None) {
            v.cfg.language = [Language::Norwegian, Language::English][at];
        }
        y += 34.0 + 24.0;
        y + self.para(x, y, w, t!("Fire korte steg, så er du i gang.", "Four short steps and you're set."), 14.0, MUTED, 0)
    }

    fn choose(&mut self, x: f32, y: f32, w: f32, v: &mut View) -> f32 {
        let y = self.heading(
            x, y, w,
            t!("Velg en bakgrunn", "Pick a wallpaper"),
            t!("Skrivebordet bytter med en gang. Du kan ombestemme deg når som helst.", "The desktop changes right away. You can change your mind at any time."),
        );
        const GAP: f32 = 14.0;
        let tw = ((w - GAP * 2.0) / 3.0).floor();
        let th = (tw * 9.0 / 16.0).round();
        let current = v.cfg.file_for(&self.monitor).to_string();
        let place = |i: usize| r(x + (i % 3) as f32 * (tw + GAP), y + (i / 3) as f32 * (th + 36.0), tw, th);
        for (i, m) in scenes::ALL.iter().enumerate() {
            let t = place(i);
            let (id, hot, hit) = self.press(r(t.x, t.y, t.w, th + 26.0));
            let on = m.path == current;
            if hit && !on {
                v.cfg.add(m.path);
                self.apply(m.path, v.cfg, v.monitors);
                self.sound = Some(Sound::Open);
            }
            let open = self.ease(key(m.path) ^ 0x33, on, 0.26);
            if open > 0.0 {
                self.frames(t, 6.0, 1.0, 2.0 * open);
            }
            self.fill(t, 6.0, CARD);
            self.picture(t, 6.0, m.path, v.thumbs);
            if hot && !on {
                self.stroke(t, 5.5, [TEXT[0], TEXT[1], TEXT[2], 0.6], 1.5);
            }
            self.text(r(t.x, t.y + th + 7.0, t.w, 18.0), file_name(m.path), 12.0, if on { SEMIBOLD } else { REGULAR }, if on || hot { TEXT } else { MUTED }, 0);
            self.ring(id, t, 8.0);
        }
        // Din egen fil på den ledige plassen.
        let n = scenes::ALL.len();
        let t = place(n);
        let own = !current.is_empty() && !scenes::is_scene(&current);
        let (id, hot, hit) = self.press(r(t.x, t.y, t.w, th + 26.0));
        if own {
            self.frames(t, 6.0, 1.0, 2.0);
        }
        self.fill(t, 6.0, if hot { CONTROL_HOT } else { CONTROL });
        if !own || !self.picture(t, 6.0, &current, v.thumbs) {
            let (cx, cy) = (t.x + tw / 2.0, t.y + th / 2.0);
            self.line(cx - 9.0, cy, cx + 9.0, cy, TEXT, 2.0);
            self.line(cx, cy - 9.0, cx, cy + 9.0, TEXT, 2.0);
        }
        self.text(r(t.x, t.y + th + 7.0, t.w + tw, 18.0), t!("Din egen fil", "Your own file"), 12.0, if own { SEMIBOLD } else { REGULAR }, if own || hot { TEXT } else { MUTED }, 0);
        self.ring(id, t, 8.0);
        if hit {
            self.actions.push(Action::AddFiles);
        }
        y + (n / 3 + 1) as f32 * (th + 36.0) - 10.0
    }

    fn manners(&mut self, x: f32, y: f32, w: f32) -> f32 {
        let mut y = self.heading(x, y, w, t!("Slik virker det", "How it works"), t!("Motiv passer seg selv. Dette er greit å vite.", "Motiv looks after itself. This is good to know."));
        let facts = [
            (t!("Lukk vinduet når du vil", "Close the window whenever you like"), t!("Bakgrunnen fortsetter. Klikk på ikonet ved klokken for å åpne Motiv igjen. Det kan ligge bak den lille pilen.", "The wallpaper keeps going. Click the icon by the clock to open Motiv again. It may be behind the small arrow.")),
            (t!("Pause av seg selv", "Pauses by itself"), t!("Når du bruker noe annet, stopper bakgrunnen, så spill og arbeid får hele maskinen.", "When you use something else, the wallpaper stops, so games and work get the whole machine.")),
            (t!("Fyll på med mer", "Add more"), t!("Slipp filer inn i vinduet, eller gå til Utforsk for å søke på nettet og klippe fra YouTube.", "Drop files into the window, or go to Explore to search online and clip from YouTube.")),
        ];
        for (i, (name, about)) in facts.into_iter().enumerate() {
            let (cx, cy) = (x + 20.0, y + 22.0);
            if i == 0 {
                self.emblem(cx - 20.0, cy - 20.0, 40.0, true);
            } else {
                self.fill(r(cx - 20.0, cy - 20.0, 40.0, 40.0), 9.0, OX);
            }
            match i {
                1 => {
                    self.fill(r(cx - 7.0, cy - 8.0, 5.0, 16.0), 1.5, self.accent);
                    self.fill(r(cx + 2.0, cy - 8.0, 5.0, 16.0), 1.5, self.accent);
                }
                2 => {
                    self.line(cx - 8.0, cy, cx + 8.0, cy, self.accent, 2.5);
                    self.line(cx, cy - 8.0, cx, cy + 8.0, self.accent, 2.5);
                }
                _ => {}
            }
            self.text(r(x + 56.0, y, w - 56.0, 22.0), name, 15.0, SEMIBOLD, TEXT, 0);
            y += 24.0 + self.para(x + 56.0, y + 24.0, w - 56.0, about, 13.5, MUTED, 0) + 22.0;
        }
        y - 22.0
    }

    fn settle(&mut self, x: f32, y: f32, w: f32, v: &mut View) -> f32 {
        let mut y = self.heading(x, y, w, t!("Gi Motiv en fast plass", "Give Motiv a home"), t!("Så er bakgrunnen der når du slår på PC-en igjen.", "Then the wallpaper is there when you turn the PC on again."));
        let (mut menu, mut auto) = self.tour.wish.unwrap_or_default();
        self.row_toggle(x, &mut y, w, t!("Legg i Start-menyen", "Add to the Start menu"), t!("Kopierer Motiv til programmappen din, så du kan slette det du lastet ned.", "Copies Motiv to your programs folder, so you can delete what you downloaded."), &mut menu);
        self.row_toggle(x, &mut y, w, t!("Start med Windows", "Start with Windows"), t!("Starter skjult, bare med ikonet ved klokken.", "Starts hidden, with only the icon by the clock."), &mut auto);
        self.tour.wish = Some((menu, auto));
        y += 18.0;
        let (s, c) = match &self.tour.problem {
            Some(p) => (p.clone(), ERROR),
            None if !menu && crate::install::fleeting() => (t!("Motiv kjører rett fra zip-filen nå. Uten en fast plass forsvinner det når Windows rydder.", "Motiv is running straight from the zip file. Without a home it disappears when Windows cleans up.").to_string(), ERROR),
            None if menu && !v.installed => (t!("Motiv starter på nytt fra den nye plassen når du trykker Ferdig. Alt dette kan endres under System.", "Motiv restarts from its new place when you press Done. You can change all of this under System.").to_string(), MUTED),
            None => (t!("Alt dette kan endres under System.", "You can change all of this under System.").to_string(), MUTED),
        };
        y + self.para(x, y, w, &s, 13.0, c, 0)
    }
}
