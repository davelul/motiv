//! Takten mellombilder vises i. Den følger skjermens egen oppdatering; ellers
//! ville bilder av og til blitt vist to ganger, og da er poenget borte.

use std::time::{Duration, Instant};

/// Velger en takt skjermen kan vise helt jevnt: hver, hver andre, hver tredje … oppdatering.
/// Returnerer antall oppdateringer per bilde.
pub fn every(hz: f64, wanted: f64) -> u32 {
    if wanted <= 0.0 {
        return 1;
    }
    ((hz / wanted).round() as u32).max(1)
}

/// Neste visning: `n` oppdateringer etter `last`, rettet inn mot skjermen, men aldri før `now`.
/// Alt er sekunder på samme klokke. `origin` er en kjent oppdatering.
pub fn next(last: f64, now: f64, origin: f64, refresh: f64, n: u32) -> f64 {
    let step = refresh * n as f64;
    let behind = ((now - last) / step).floor().max(0.0);
    let t = last + step * (behind + 1.0);
    origin + ((t - origin) / refresh).round() * refresh
}

pub struct Beat {
    zero: Instant,
    checked: Option<Instant>,
    /// (oppdateringstidspunkt, sekunder mellom hver), fra Windows
    screen: Option<(f64, f64)>,
}

/// Vi tegner like etter en oppdatering, med mest mulig tid igjen til den neste.
const AFTER: f64 = 0.001;

impl Beat {
    pub fn new() -> Beat {
        Beat { zero: Instant::now(), checked: None, screen: None }
    }

    #[cfg(not(windows))]
    fn look(&mut self) {}

    #[cfg(windows)]
    fn look(&mut self) {
        use windows::Win32::Graphics::Dwm::*;
        use windows::Win32::System::Performance::*;
        if self.checked.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        self.checked = Some(Instant::now());
        let mut i = DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
        let (mut freq, mut qpc) = (0i64, 0i64);
        unsafe {
            if DwmGetCompositionTimingInfo(Default::default(), &mut i).is_err() || QueryPerformanceFrequency(&mut freq).is_err() || QueryPerformanceCounter(&mut qpc).is_err() {
                self.screen = None;
                return;
            }
        }
        // Strukturen er pakket; kopier ut før bruk.
        let (blank, period) = (i.qpcVBlank as i64, i.qpcRefreshPeriod as f64 / freq as f64);
        let ago = (qpc - blank) as f64 / freq as f64;
        self.screen = (blank > 0 && (0.001..0.1).contains(&period) && ago.abs() < 1.0)
            .then(|| (self.zero.elapsed().as_secs_f64() - ago + AFTER, period));
    }

    /// Neste tidspunkt et bilde skal ut på en skjerm med `hz` oppdateringer i sekundet.
    pub fn next(&mut self, last: Instant, hz: f64, n: u32) -> Instant {
        self.look();
        let s = |t: Instant| t.saturating_duration_since(self.zero).as_secs_f64();
        let (last, now) = (s(last), s(Instant::now()));
        let t = match self.screen {
            // Windows oppgir takten til én skjerm. Den gjelder bare hvis det er denne.
            Some((origin, period)) if (1.0 / period - hz).abs() < 1.5 => next(last, now, origin, period, n),
            _ => next(last, now, last, 1.0 / hz, n),
        };
        self.zero + Duration::from_secs_f64(t.max(0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_rate_the_screen_can_show_evenly() {
        assert_eq!(every(60.0, 60.0), 1);
        assert_eq!(every(59.0, 60.0), 1);
        assert_eq!(every(144.0, 60.0), 2);
        assert_eq!(every(144.0, 120.0), 1);
        assert_eq!(every(120.0, 60.0), 2);
        assert_eq!(every(240.0, 60.0), 4);
        assert_eq!(every(60.0, 144.0), 1);
    }

    #[test]
    fn stays_on_the_screen_grid_and_never_repeats() {
        let (refresh, origin) = (1.0 / 144.0, 0.0031);
        let mut t = 0.5;
        for i in 0..1000 {
            // Vi våkner litt for sent, litt ulikt hver gang
            let n = next(t, t + (i % 7) as f64 * 0.0004, origin, refresh, 2);
            let slots = (n - origin) / refresh;
            assert!((slots - slots.round()).abs() < 1e-6);
            if i > 0 {
                assert!((n - t - 2.0 * refresh).abs() < 1e-6, "ujevnt steg {}", n - t);
            }
            t = n;
        }
    }

    #[test]
    fn skips_missed_slots_instead_of_rushing() {
        let n = next(1.0, 1.1, 0.0, 0.01, 1);
        assert!(n > 1.1 && n < 1.12);
    }
}
