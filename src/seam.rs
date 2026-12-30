//! Sømløse løkker: slutten av videoen toner ut mens starten toner inn, og begge
//! er i bevegelse. Neste runde gjøres klar i bakgrunnen, så avspillingen aldri stopper opp.

use crate::gpu::Gpu;
use crate::log;
use crate::video::{Step, Video};
use std::sync::mpsc::{channel, Receiver};

/// Ett sekund i 100 ns
const SECOND: i64 = 10_000_000;
/// Så lenge før overgangen begynner vi å gjøre klar neste runde
const AHEAD: i64 = 3 * SECOND;
/// Korte videoer beholder begge dekoderne, i stedet for å åpne filen på nytt hele tiden.
const SHORT: i64 = 25 * SECOND;
/// Kortere videoer enn dette får gå som de er
const LEAST: i64 = 2 * SECOND;

/// Media Foundation og Direct3D-enheten tåler å flyttes mellom tråder; windows-biblioteket
/// vet bare ikke om det. Enheten er satt til å tåle flere tråder i `Gpu::new`.
struct Carry<T>(T);
unsafe impl<T> Send for Carry<T> {}

impl<T> Carry<T> {
    fn open(self) -> T {
        self.0
    }
}

struct Round {
    video: Video,
    /// Går videoen allerede rundt av seg selv? None når det ikke ble sjekket.
    natural: Option<bool>,
    end: i64,
}

pub struct Tail {
    pub video: Video,
    begins: i64,
    len: i64,
    over: bool,
}

impl Tail {
    /// Hvor mye av slutten som synes fortsatt, 1 til 0.
    pub fn left(&self, pts: i64) -> f32 {
        let x = ((pts - self.begins) as f32 / self.len.max(1) as f32).clamp(0.0, 1.0);
        1.0 - x * x * (3.0 - 2.0 * x)
    }
}

#[derive(Default)]
pub struct Seam {
    coming: Option<Receiver<Carry<windows::core::Result<Round>>>>,
    next: Option<Video>,
    pub tail: Option<Tail>,
    natural: Option<bool>,
    end: i64,
    failed: bool,
}

fn away<T: 'static>(v: T) {
    // Å rive en dekoder tar tid. Det skal ikke koste et bilde.
    let c = Carry(v);
    std::thread::spawn(move || drop(c.open()));
}

/// Gjennomsnittlig forskjell mellom to avtrykk, 0 til 255.
fn apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len().max(1) as f32
}

/// Går videoen rundt av seg selv? Da er spranget fra siste til første bilde omtrent
/// like lite som fra ett bilde til det neste.
pub fn loops_already(last: &[f32], first: &[f32], second: &[f32]) -> bool {
    apart(last, first) <= apart(first, second) * 1.8 + 0.8
}

fn round(path: &str, gpu: &Gpu, hw: bool, used: Option<Video>, check: bool, length: i64) -> windows::core::Result<Round> {
    const ANY: i64 = i64::MIN / 4;
    let mut v = match used {
        Some(v) => v,
        None => Video::open(path, hw.then_some(gpu), if check { (length - SECOND / 2).max(0) } else { 0 })?,
    };
    v.stop_at_end = true;
    v.keep_previous(false);
    let (mut natural, mut end) = (None, 0);
    if check {
        while let Step::Frame(_) = v.next(gpu, ANY)? {}
        end = v.read_to();
        let last = v.print(gpu);
        v.rewind()?;
        v.next(gpu, ANY)?;
        let first = v.print(gpu);
        v.next(gpu, ANY)?;
        let second = v.print(gpu);
        // Er lyden lengre enn bildet, traff vi forbi det siste bildet. Da vet vi det ikke før
        // avspillingen selv har vært innom slutten.
        natural = match (last, first, second) {
            (Ok(l), Ok(f), Ok(s)) => {
                log!("løkke: siste til første {:.2}, første til andre {:.2}, slutter ved {:.2} s", apart(&l, &f), apart(&f, &s), end as f64 / 1e7);
                Some(loops_already(&l, &f, &s))
            }
            _ => None,
        };
    }
    v.rewind()?;
    v.next(gpu, ANY)?;
    Ok(Round { video: v, natural, end })
}

impl Seam {
    fn prepare(&mut self, path: &str, gpu: &Gpu, hw: bool, used: Option<Video>, length: i64) {
        let (send, get) = channel();
        let (path, carry, check) = (path.to_string(), Carry((gpu.clone(), used)), self.natural.is_none());
        std::thread::spawn(move || {
            let (gpu, used) = carry.open();
            let r = round(&path, &gpu, hw, used, check, length);
            let _ = send.send(Carry(r));
        });
        self.coming = Some(get);
    }

    /// Kalles før neste bilde hentes. `last` er bildet som sist ble vist. Gir tidspunktet
    /// for det nye bildet når videoen nettopp er byttet ut med neste runde.
    fn turn(&mut self, path: &str, gpu: &Gpu, v: &mut Video, last: i64, speed: f32) -> Option<i64> {
        if let Some(Ok(r)) = self.coming.as_ref().map(|c| c.try_recv()) {
            self.coming = None;
            match r.open() {
                Ok(r) => {
                    if r.natural.is_some() {
                        (self.natural, self.end) = (r.natural, r.end);
                        log!("{}", if r.natural == Some(true) { "videoen går rundt av seg selv" } else { "videoen får myk overgang mellom rundene" });
                    }
                    if self.natural == Some(true) {
                        away(r.video);
                    } else {
                        self.next = Some(r.video);
                    }
                }
                Err(e) => {
                    log!("kan ikke gjøre klar neste runde: {e}");
                    self.failed = true;
                }
            }
        }
        let end = if self.end > 0 { self.end } else { v.length };
        let able = !self.failed && self.natural != Some(true) && end >= LEAST;
        v.stop_at_end = able;
        if !able || last < 0 {
            return None;
        }
        let hw = v.hw == Some(true);
        let step = |s: f64| (s * speed as f64) as i64;
        let blend = step(SECOND as f64).min(end / 4);
        let pos = v.file_pos(last);
        if self.next.is_none() && self.coming.is_none() && self.tail.is_none() && pos >= end - blend - step(AHEAD as f64) {
            self.prepare(path, gpu, hw, None, end);
        }
        if self.next.is_some() && self.tail.is_none() && pos + v.frame() >= end - blend {
            return Some(self.switch(v, last, (end - pos).max(SECOND / 4)));
        }
        None
    }

    /// Videoen tok slutt før overgangen rakk å begynne. Da toner vi fra siste bilde.
    /// Uten en ny runde klar begynner den bare på nytt.
    fn ended(&mut self, v: &mut Video, last: i64) -> windows::core::Result<Option<i64>> {
        self.end = v.read_to();
        if self.next.is_some() && self.tail.is_none() {
            return Ok(Some(self.switch(v, last, SECOND / 2)));
        }
        v.go_round()?;
        Ok(None)
    }

    fn switch(&mut self, v: &mut Video, last: i64, len: i64) -> i64 {
        let mut next = self.next.take().expect("sjekket av den som kaller");
        let at = last + v.frame();
        next.begin_at(at);
        let old = std::mem::replace(v, next);
        self.tail = Some(Tail { video: old, begins: at, len, over: false });
        at
    }

    /// Neste bilde i videoen, med overgangen mellom rundene tatt hånd om.
    #[allow(clippy::too_many_arguments)]
    pub fn advance(&mut self, path: &str, gpu: &Gpu, v: &mut Video, min: i64, last: i64, speed: f32, wanted: bool, double: bool) -> windows::core::Result<Step> {
        if !wanted {
            v.stop_at_end = false;
            self.stop();
            return v.next(gpu, min);
        }
        let mut turned = self.turn(path, gpu, v, last, speed);
        let mut step = None;
        if turned.is_none() {
            step = Some(v.next(gpu, min)?);
            if let Some(Step::End) = step {
                turned = self.ended(v, last)?;
                step = if turned.is_none() { Some(v.next(gpu, min)?) } else { None };
            }
        }
        if turned.is_some() && double {
            v.keep_previous(true);
        }
        let step = step.unwrap_or(Step::Frame(turned.unwrap_or(0)));
        if let Step::Frame(pts) = step {
            self.follow(path, gpu, pts);
        }
        Ok(step)
    }

    /// Lar slutten følge med til tidspunktet `pts`, og rydder når den er borte.
    fn follow(&mut self, path: &str, gpu: &Gpu, pts: i64) {
        let Some(t) = &mut self.tail else { return };
        if pts < t.begins + t.len {
            if !t.over {
                let half = t.video.frame() / 2;
                t.over = !matches!(t.video.next(gpu, pts - half), Ok(Step::Frame(_)));
            }
            return;
        }
        let old = self.tail.take().unwrap().video;
        if self.end > 0 && self.end < SHORT && !self.failed {
            let hw = old.hw == Some(true);
            self.prepare(path, gpu, hw, Some(old), self.end);
        } else {
            away(old);
        }
    }

    /// Slipper alt som er i gang, men husker det vi vet om videoen.
    pub fn stop(&mut self) {
        (self.coming, self.next, self.tail) = (None, None, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_a_loop_from_a_cut() {
        let at = |x: f32| -> Vec<f32> { (0..2304).map(|i| 128.0 + 60.0 * (i as f32 * 0.02 + x).sin()).collect() };
        // Jevn bevegelse som kommer rundt: siste bilde er ett steg før det første
        assert!(loops_already(&at(-0.05), &at(0.0), &at(0.05)));
        assert!(!loops_already(&at(1.4), &at(0.0), &at(0.05)));
        // Helt stille
        assert!(loops_already(&at(0.0), &at(0.0), &at(0.0)));
    }
}
