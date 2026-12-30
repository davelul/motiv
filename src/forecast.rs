//! Henter været i bakgrunnen, sjelden og bare når det trengs.

use crate::http::{Fail, Http};
use crate::log;
use crate::weather::{places_url, read, read_code, read_places, second_url, url, Air, Now, Place};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Meldingen oppdateres hvert kvarter; oftere enn dette er bortkastet.
const EVERY: Duration = Duration::from_secs(20 * 60);
/// Så lenge stoler vi på en gammel melding når nettet er borte
const STALE: Duration = Duration::from_secs(2 * 3600);
/// Ventetid etter mislykkede forsøk. Rett etter innlogging er nettet ofte ikke klart.
const AGAIN: [u64; 5] = [10, 30, 120, 300, 1200];

enum Answer {
    Now(Result<Now, Fail>),
    Places { asked: String, found: Result<Vec<Place>, Fail> },
}

pub struct Forecast {
    notify: isize,
    msg: u32,
    inbox: Arc<Mutex<Vec<(u32, Answer)>>>,
    /// Stedet svarene gjelder. Et svar for et gammelt sted kastes.
    spot: Option<(f32, f32)>,
    round: u32,
    waiting: bool,
    next: Option<Instant>,
    fails: usize,
    last: Option<(Instant, Now)>,
    pub problem: Option<Fail>,
    /// Siste stedssøk og svaret på det
    pub asked: String,
    pub places: Option<Result<Vec<Place>, Fail>>,
}

impl Forecast {
    pub fn new(notify: HWND, msg: u32) -> Forecast {
        Forecast {
            notify: notify.0 as isize, msg, inbox: Default::default(), spot: None, round: 0, waiting: false, next: None, fails: 0,
            last: None, problem: None, asked: String::new(), places: None,
        }
    }

    /// `make` får en funksjon som henter en adresse, og kjører på en egen tråd.
    fn ask(&self, make: impl FnOnce(&dyn Fn(&str) -> Result<String, Fail>) -> Answer + Send + 'static) {
        let (inbox, notify, msg, round) = (self.inbox.clone(), self.notify, self.msg, self.round);
        std::thread::spawn(move || {
            let http = Http::new().map_err(|_| Fail::Other(3));
            let get = |url: &str| http.as_ref().map_err(|e| e.clone())?.get(url, 1 << 20).map(|b| String::from_utf8_lossy(&b).into_owned());
            inbox.lock().unwrap().push((round, make(&get)));
            unsafe {
                let _ = PostMessageW(Some(HWND(notify as _)), msg, WPARAM(0), LPARAM(0));
            }
        });
    }

    /// Kalles jevnlig. `spot` er None når været er slått av eller ingen ser skjermen.
    pub fn tend(&mut self, spot: Option<(f32, f32)>) {
        let Some(at) = spot else { return };
        if self.spot != Some(at) {
            self.spot = Some(at);
            self.round += 1;
            (self.waiting, self.next, self.fails, self.last, self.problem) = (false, None, 0, None, None);
        }
        if self.waiting || self.next.is_some_and(|t| t > Instant::now()) {
            return;
        }
        self.waiting = true;
        self.ask(move |get| {
            let first = get(&url(at.0, at.1)).and_then(|b| read(&b).ok_or(Fail::Other(4)));
            // Svikter den andre, klarer vi oss med den første.
            Answer::Now(first.map(|n| match get(&second_url(at.0, at.1)).map(|b| read_code(&b)) {
                Ok(Some(code)) => n.with(code),
                other => {
                    log!("ingen melding om tåke og torden: {other:?}");
                    n
                }
            }))
        });
    }

    pub fn find(&mut self, name: &str) {
        self.asked = name.to_string();
        self.places = None;
        let asked = name.to_string();
        let url = places_url(name);
        self.ask(move |get| {
            Answer::Places { asked, found: get(&url).and_then(|b| read_places(&b).ok_or(Fail::Other(4))) }
        });
    }

    /// Tar imot svar. Gir true når noe er nytt.
    pub fn collect(&mut self) -> bool {
        let all = std::mem::take(&mut *self.inbox.lock().unwrap());
        let any = !all.is_empty();
        for (round, a) in all {
            match a {
                Answer::Now(_) if round != self.round => {}
                Answer::Now(r) => {
                    self.waiting = false;
                    let wait = match r {
                        Ok(n) => {
                            if self.last.as_ref().is_none_or(|l| l.1 != n) {
                                log!("været: kode {}, {:?}", n.code, n.air);
                            }
                            (self.last, self.problem, self.fails) = (Some((Instant::now(), n)), None, 0);
                            EVERY
                        }
                        Err(e) => {
                            log!("fikk ikke været: {}", e.text());
                            self.problem = Some(e);
                            self.fails += 1;
                            Duration::from_secs(AGAIN[(self.fails - 1).min(AGAIN.len() - 1)])
                        }
                    };
                    self.next = Some(Instant::now() + wait);
                }
                Answer::Places { asked, found } => {
                    if asked == self.asked {
                        self.places = Some(found);
                    }
                }
            }
        }
        any
    }

    pub fn now(&self) -> Option<&Now> {
        self.last.as_ref().filter(|l| l.0.elapsed() < STALE).map(|l| &l.1)
    }

    pub fn air(&self) -> Air {
        self.now().map(|n| n.air).unwrap_or_default()
    }

    /// Minutter siden meldingen kom
    pub fn age(&self) -> Option<u64> {
        self.last.as_ref().map(|l| l.0.elapsed().as_secs() / 60)
    }

    /// Maskinen har sovet, eller brukeren er tilbake: spør på nytt nå hvis det er en stund siden.
    pub fn wake(&mut self) {
        if self.fails > 0 {
            (self.next, self.fails) = (None, 0);
        }
    }
}
