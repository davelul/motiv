//! Utforsk: søk etter bakgrunner på nettet, og veiviseren for Pixabay-nøkkelen.

use super::*;
use crate::catalog::{label, megabytes, tidy, Hit, Page as Found, Query, Res, Source};
use crate::net::{Event, Net, KEY_REJECTED};
use crate::sys::library_dir;

const REGISTER: &str = "https://pixabay.com/accounts/register/?next=/api/docs/";
const LOGIN: &str = "https://pixabay.com/accounts/login/?next=/api/docs/#api_search_videos";
const KEY_PAGE: &str = "https://pixabay.com/api/docs/#api_search_videos";

/// Norsk, engelsk og det vi søker etter
type Idea = (&'static str, &'static str, &'static str);

const VIDEO_IDEAS: [Idea; 12] = [
    ("Natur", "Nature", "nature"), ("Hav", "Ocean", "ocean"), ("Regn", "Rain", "rain"), ("Skog", "Forest", "forest"),
    ("Nordlys", "Northern lights", "aurora"), ("Verdensrom", "Space", "space"), ("By om natten", "City at night", "city night"), ("Fjell", "Mountains", "mountains"),
    ("Snø", "Snow", "snow"), ("Ild", "Fire", "fire"), ("Abstrakt", "Abstract", "abstract"), ("Løkker", "Loops", "seamless loop"),
];
const PICTURE_IDEAS: [Idea; 12] = [
    ("Natur", "Nature", "nature"), ("Fjell", "Mountains", "mountains"), ("Skog", "Forest", "forest"), ("Nordlys", "Northern lights", "aurora"),
    ("Verdensrom", "Space", "space"), ("By om natten", "City at night", "night city"), ("Anime", "Anime", "anime"), ("Spill", "Games", "video games"),
    ("Pikselkunst", "Pixel art", "pixel art"), ("Minimalistisk", "Minimalist", "minimalism"), ("Hav", "Ocean", "ocean"), ("Abstrakt", "Abstract", "abstract"),
];

#[derive(Default)]
struct Guide {
    /// 0 konto, 1 finn nøkkelen, 2 kopier den
    step: usize,
    field: Field,
    checking: bool,
    problem: Option<String>,
    tried: String,
}

/// Treffet som forhåndsvises
struct Viewing {
    id: String,
    /// Filen som spilles, når den er klar
    path: Option<String>,
    done: u64,
    total: u64,
    problem: Option<String>,
}

struct Job {
    done: u64,
    total: u64,
    monitor: String,
    /// Bare på denne skjermen, selv om de ellers viser det samme
    only: bool,
}

/// En ferdig nedlasting: bakgrunnen, skjermen, og om den gjelder bare den
pub type Saved = (Item, String, bool);

pub struct Explore {
    /// Klipper vi fra YouTube i stedet for å søke?
    pub(super) clip: bool,
    pub cutter: super::clip::Cutter,
    source: Source,
    field: Field,
    res: Res,
    newest: bool,
    /// Søket vi venter svar på (side 1)
    asked: Option<Query>,
    /// Søket treffene hører til (side 1)
    shown: Option<Query>,
    norwegian: bool,
    hits: Vec<Hit>,
    total: usize,
    more: bool,
    page: u32,
    fetching_more: bool,
    error: Option<String>,
    to_top: bool,
    pub thumbs: HashMap<String, Thumb>,
    view: Option<Viewing>,
    jobs: HashMap<String, Job>,
    note: Option<String>,
    key: Option<String>,
    guide: Guide,
}

impl Explore {
    /// Begynner med oppløsningen til den største skjermen.
    pub fn new(monitors: &[Monitor]) -> Explore {
        let tallest = monitors.iter().map(|m| m.full.w().min(m.full.h())).max().unwrap_or(0);
        let res = if tallest >= 2100 { Res::Uhd } else if tallest >= 1400 { Res::Qhd } else { Res::Hd };
        Explore {
            clip: false, cutter: Default::default(), source: Source::Pixabay, field: Field::default(), res, newest: false, asked: None, shown: None, norwegian: false,
            hits: Vec::new(), total: 0, more: false, page: 1, fetching_more: false, error: None, to_top: false, thumbs: HashMap::new(),
            view: None, jobs: HashMap::new(), note: None, key: crate::sys::pixabay_key(), guide: Guide::default(),
        }
    }

    pub fn connected(&self) -> bool {
        self.key.is_some()
    }

    /// Er det noe å velge her, eller står veiviseren framme?
    pub(super) fn ready(&self) -> bool {
        self.clip || self.source == Source::Wallhaven || self.key.is_some()
    }

    /// Treffet som forhåndsvises
    pub(super) fn viewed(&self) -> Option<String> {
        self.view.as_ref().map(|w| w.id.clone())
    }

    pub(super) fn has(&self, id: &str) -> bool {
        self.hits.iter().any(|h| h.id == id)
    }

    pub(super) fn reopen(&mut self, id: &str, library: &[Item], net: &mut Net) {
        if let Some(i) = self.hits.iter().position(|h| h.id == id) {
            self.open_view(i, library, net);
        }
    }

    pub fn disconnect(&mut self) {
        crate::sys::set_pixabay_key(None);
        self.key = None;
        self.guide = Guide::default();
        self.forget();
    }

    /// Skal vi følge med på utklippstavlen nå? Bare mens veiviseren venter på nøkkelen.
    pub fn watching(&self) -> bool {
        !self.clip && self.source == Source::Pixabay && self.key.is_none() && self.guide.step > 0
    }

    pub fn try_key(&mut self, key: String, net: &Net) {
        if self.key.is_none() && !self.guide.checking && self.guide.tried != key {
            net.check(&key);
            self.guide = Guide { step: 2, checking: true, tried: key, ..Guide::default() };
        }
    }

    fn forget(&mut self) {
        self.view = None;
        (self.asked, self.shown, self.error) = (None, None, None);
        self.hits.clear();
        (self.total, self.more, self.fetching_more) = (0, false, false);
    }

    /// Lukker forhåndsvisningen. Gir true hvis den var åpen.
    pub fn close_view(&mut self, net: &mut Net) -> bool {
        net.stop_looking();
        self.view.take().is_some()
    }

    /// Viser treff nummer `i`. Ligger filen allerede i biblioteket, brukes den.
    fn open_view(&mut self, i: usize, library: &[Item], net: &mut Net) {
        let h = &self.hits[i];
        let local = owned(h, library).map(|o| o.path.clone());
        if local.is_none() {
            net.look(h);
        } else {
            net.stop_looking();
        }
        self.view = Some(Viewing { id: h.id.clone(), path: local, done: 0, total: h.peek().bytes, problem: None });
        self.note = None;
    }

    /// Henter neste side i god tid.
    fn fetch_more(&mut self, net: &Net) {
        if self.more && !self.fetching_more && self.asked.is_none() {
            if let Some(q) = &self.shown {
                self.fetching_more = true;
                net.search(Query { page: self.page + 1, norwegian: self.norwegian, ..q.clone() }, self.key.as_deref().unwrap_or(""));
            }
        }
    }

    fn download(&mut self, i: usize, monitor: &str, only: bool, net: &mut Net) {
        let h = &self.hits[i];
        if self.jobs.contains_key(&h.id) {
            net.cancel(&h.id);
        } else {
            self.note = None;
            self.jobs.insert(h.id.clone(), Job { done: 0, total: h.pick(self.res).bytes, monitor: monitor.into(), only });
            net.download(h, h.pick(self.res), library_dir());
        }
    }

    fn query(&self) -> Query {
        Query { source: self.source, text: tidy(&self.field.text), res: self.res, newest: self.newest, page: 1, norwegian: false }
    }

    fn show(&mut self, q: Query, p: Found) {
        self.norwegian = q.norwegian;
        self.shown = Some(Query { norwegian: false, ..q });
        (self.hits, self.total, self.more, self.page) = (p.hits, p.total, p.more, 1);
        (self.asked, self.error, self.fetching_more, self.to_top) = (None, None, false, true);
    }

    /// Viser svaret straks hvis vi har det. Gir false når nettet må spørres.
    fn instant(&mut self, net: &Net) -> bool {
        let q = self.query();
        if self.shown.as_ref() == Some(&q) {
            self.asked = None;
            return true;
        }
        let Some(p) = net.stored(&q) else { return false };
        if q.source == Source::Pixabay && p.total < 8 && !q.text.is_empty() {
            let no = Query { norwegian: true, ..q.clone() };
            match net.stored(&no) {
                Some(n) if n.total > p.total => self.show(no, n),
                Some(_) => self.show(q, p),
                None => return false,
            }
        } else {
            self.show(q, p);
        }
        true
    }

    /// Søker nå, hvis det trengs.
    pub fn search(&mut self, net: &Net) {
        if self.source == Source::Pixabay && self.key.is_none() || self.instant(net) {
            return;
        }
        let q = self.query();
        if self.asked.as_ref() != Some(&q) {
            self.error = None;
            net.search(q.clone(), self.key.as_deref().unwrap_or(""));
            self.asked = Some(q);
        }
    }

    /// Tar imot nytt fra nettet. Returnerer nedlastede bakgrunner og skjermen de var ment for.
    pub fn handle(&mut self, events: Vec<Event>, net: &mut Net) -> (Vec<Saved>, bool) {
        let (mut saved, mut connected) = (Vec::new(), false);
        for e in events {
            match e {
                Event::Found { query, result } => {
                    let first = Query { page: 1, norwegian: false, ..query.clone() };
                    if query.page == 1 {
                        if self.asked.as_ref() != Some(&first) {
                            continue;
                        }
                        match result {
                            Ok(p) => self.show(query, p),
                            Err(e) => {
                                self.forget();
                                self.error = Some(e);
                            }
                        }
                    } else if self.shown.as_ref() == Some(&first) && query.page == self.page + 1 {
                        self.fetching_more = false;
                        match result {
                            Ok(p) => {
                                for h in p.hits {
                                    if !self.hits.iter().any(|o| o.id == h.id) {
                                        self.hits.push(h);
                                    }
                                }
                                (self.more, self.page) = (p.more, query.page);
                            }
                            Err(e) => (self.more, self.note) = (false, Some(e)),
                        }
                    }
                }
                Event::Thumb { url, picture } => {
                    self.thumbs.insert(url, picture.map_or(Thumb::Failed, |p| Thumb::Ready(p, None)));
                }
                Event::Progress { id, done, total } => {
                    if let Some(j) = self.jobs.get_mut(&id) {
                        (j.done, j.total) = (done, total);
                    }
                }
                Event::PeekProgress { id, done, total } => {
                    if let Some(w) = self.view.as_mut().filter(|w| w.id == id) {
                        (w.done, w.total) = (done, total);
                    }
                }
                Event::Peek { id, result } => {
                    if let Some(w) = self.view.as_mut().filter(|w| w.id == id) {
                        match result {
                            Ok(p) => w.path = Some(p.display().to_string()),
                            Err(e) => w.problem = Some(e),
                        }
                    }
                }
                Event::Saved { hit, result } => {
                    net.finished(&hit.id);
                    let job = self.jobs.remove(&hit.id);
                    match (result, job) {
                        (Ok(p), Some(j)) => {
                            self.note = None;
                            saved.push((Item { path: p.display().to_string(), credit: hit.credit(), link: hit.page.clone(), ..Item::default() }, j.monitor, j.only));
                        }
                        // Avbrøt brukeren selv, trengs ingen beskjed.
                        (Err(e), Some(_)) if !e.is_empty() => self.note = Some(t!("Nedlastingen stoppet: {e}", "The download stopped: {e}",)),
                        _ => {}
                    }
                }
                Event::Key { key, result } => {
                    self.guide.checking = false;
                    match result {
                        Ok(()) => {
                            crate::sys::set_pixabay_key(Some(&key));
                            self.key = Some(key);
                            self.guide = Guide::default();
                            self.forget();
                            self.search(net);
                            connected = true;
                        }
                        Err(e) => self.guide.problem = Some(e),
                    }
                }
            }
        }
        (saved, connected)
    }
}

/// Bakgrunnen i biblioteket som kom fra dette treffet, hvis filen fortsatt finnes.
fn owned<'a>(h: &Hit, library: &'a [Item]) -> Option<&'a Item> {
    let mark = format!("{} ", h.id);
    library.iter().find(|i| i.path.contains(&mark) && std::path::Path::new(&i.path).exists())
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(if crate::lang::english() { ',' } else { '\u{a0}' });
        }
        o.push(c);
    }
    o
}

impl Ui {
    pub(super) fn chip(&mut self, a: R, label: &str, on: bool) -> bool {
        let (id, hot, hit) = self.press(a);
        self.fill(a, a.h / 2.0, if on { self.accent } else if hot { CONTROL_HOT } else { CONTROL });
        self.text(a, label, 12.5, REGULAR, if on { self.on_accent } else { TEXT }, 1);
        self.ring(id, a, a.h / 2.0);
        hit
    }

    /// Klikkbar tekst. Returnerer (bredde, trykket).
    pub(super) fn link(&mut self, x: f32, y: f32, label: &str, size: f32) -> (f32, bool) {
        let w = self.width(label, size, REGULAR);
        let a = r(x, y, w + 2.0, 20.0);
        let (id, hot, hit) = self.press(a);
        self.text(a, label, size, REGULAR, self.accent, 0);
        if hot {
            self.fill(r(x, y + 17.0, w, 1.0), 0.0, self.accent);
        }
        self.ring(id, a, 3.0);
        (w, hit)
    }

    /// Merkelapp over et bilde
    fn badge(&mut self, right: f32, y: f32, s: &str) -> f32 {
        let w = self.width(s, 11.5, SEMIBOLD) + 12.0;
        let a = r(right - w, y, w, 18.0);
        self.fill(a, 4.0, [0.0, 0.0, 0.0, 0.68]);
        self.text(a, s, 11.5, SEMIBOLD, TEXT, 1);
        w
    }

    pub(super) fn explore(&mut self, a: R, v: &mut View) {
        if v.net.is_none() {
            match Net::start(v.main, v.msg) {
                Ok(n) => *v.net = Some(n),
                Err(e) => {
                    self.para(a.x + 24.0, 70.0, a.w - 48.0, &t!("Får ikke startet nettverket: {}", "Can't start the network: {}", e.message()), 13.0, ERROR, 0);
                    return;
                }
            }
        }
        let x = a.x + 24.0;
        let inner = a.w - 48.0;
        self.text(r(x, 20.0, 120.0, 34.0), t!("Utforsk", "Explore"), 22.0, SEMIBOLD, TEXT, 0);
        let sources = ["Pixabay: video", t!("Wallhaven: kun stillbilder", "Wallhaven: stills only"), t!("YouTube: klipp", "YouTube: clips")];
        let sw = self.segments_width(&sources);
        let mut at = if v.explore.clip { 2 } else { (v.explore.source == Source::Wallhaven) as usize };
        if self.segments(x + inner - sw, 20.0, &sources, &mut at, None) {
            v.explore.clip = at == 2;
            if at < 2 {
                v.explore.source = [Source::Pixabay, Source::Wallhaven][at];
            }
            v.explore.forget();
            v.explore.note = None;
            self.in_field = true;
        }
        // En YouTube-lenke hører hjemme på klippesiden, uansett hvor den limes inn.
        if !v.explore.clip && self.input.paste.as_ref().is_some_and(|p| crate::clip::parse_link(p).is_some()) {
            v.explore.clip = true;
        }
        if v.explore.clip {
            return self.clip_page(a, v);
        }
        if v.explore.source == Source::Pixabay && v.explore.key.is_none() {
            return self.guide(r(a.x, 66.0, a.w, a.h - 66.0), v);
        }

        if v.explore.view.is_some() {
            return self.viewing(a, v);
        }

        // Søkefelt og oppløsning
        let names = ["1080p+", "1440p+", "4K"];
        let rw = self.segments_width(&names);
        let hint = match v.explore.source {
            Source::Pixabay => t!("Søk etter video, for eksempel ocean waves", "Search for video, such as ocean waves"),
            Source::Wallhaven => t!("Søk etter bilder på engelsk, for eksempel forest night", "Search for pictures, such as forest night"),
        };
        let changed = self.field(r(x, 66.0, inner - rw - 14.0, 40.0), &mut v.explore.field, hint, true);
        if changed && crate::clip::parse_link(&v.explore.field.text).is_some() {
            self.input.paste = Some(std::mem::take(&mut v.explore.field).text);
            v.explore.clip = true;
            v.explore.forget();
            self.again = true;
            return self.clip_page(a, v);
        }
        let enter = std::mem::take(&mut self.input.enter);
        let mut now = enter;
        let mut at = Res::ALL.iter().position(|q| *q == v.explore.res).unwrap_or(0);
        if self.segments(x + inner - rw, 69.0, &names, &mut at, None) {
            v.explore.res = Res::ALL[at];
            now = true;
        }

        // Forslag og sortering
        let orders = [t!("Populært", "Popular"), t!("Nyest", "Newest")];
        let ow = self.segments_width(&orders);
        let mut at = v.explore.newest as usize;
        if self.segments(x + inner - ow, 116.0, &orders, &mut at, None) {
            v.explore.newest = at == 1;
            now = true;
        }
        let ideas = if v.explore.source == Source::Pixabay { &VIDEO_IDEAS } else { &PICTURE_IDEAS };
        let mut cx = x;
        for (no, en, words) in ideas {
            let name = if crate::lang::english() { en } else { no };
            let w = self.width(name, 12.5, REGULAR) + 24.0;
            if cx + w > x + inner - ow - 16.0 {
                break;
            }
            let on = v.explore.field.text == *words;
            if self.chip(r(cx, 119.0, w, 28.0), name, on) {
                v.explore.field.set(if on { "" } else { words });
                now = true;
            }
            cx += w + 8.0;
        }

        // Tastetrykk: lagrede svar med en gang, ellers en liten pause før nettet spørres.
        let net = v.net.as_ref().unwrap();
        if now || (v.explore.shown.is_none() && v.explore.asked.is_none() && v.explore.error.is_none() && !changed) {
            v.explore.search(net);
        } else if changed && !v.explore.instant(net) {
            self.actions.push(Action::SearchSoon);
        }

        // Hvor treffene kommer fra
        let e = &*v.explore;
        let line = r(x, 156.0, inner, 20.0);
        let searching = e.asked.is_some();
        let what = match (e.source, searching, e.error.is_some()) {
            (_, true, _) => t!("Søker …", "Searching …").to_string(),
            (_, _, true) => String::new(),
            (Source::Pixabay, ..) if e.total >= 500 => t!("Over 500 videoer fra", "Over 500 videos from").into(),
            (Source::Pixabay, ..) => t!("{} videoer fra", "{} videos from", thousands(e.total)),
            (Source::Wallhaven, ..) => t!("Kun stillbilder, ikke video eller GIF. {} treff fra", "Still pictures only, no video or GIF. {} results from", thousands(e.total)),
        };
        self.text(line, &what, 12.5, REGULAR, MUTED, 0);
        if !searching && e.error.is_none() {
            let tw = self.width(&what, 12.5, REGULAR);
            let (name, url) = match e.source {
                Source::Pixabay => ("Pixabay", "https://pixabay.com/videos/"),
                Source::Wallhaven => ("Wallhaven", "https://wallhaven.cc/"),
            };
            if self.link(x + tw + 4.0, line.y, name, 12.5).1 {
                self.actions.push(Action::Open(url.into()));
            }
        }
        if v.cfg.layout == Layout::PerMonitor && v.monitors.len() > 1 {
            let i = v.monitors.iter().position(|m| m.id == self.monitor).unwrap_or(0);
            let s = t!("Vises på {}. Bytt", "Shown on {}. Change", v.monitors[i].inline());
            let w = self.width(&s, 12.5, REGULAR);
            if self.link(x + inner - w, line.y, &s, 12.5).1 {
                self.monitor = v.monitors[(i + 1) % v.monitors.len()].id.clone();
            }
        }
        self.results(r(a.x, 184.0, a.w, a.h - 184.0), v);
    }

    fn results(&mut self, view: R, v: &mut View) {
        let e = &mut *v.explore;
        let x = view.x + 24.0;
        let inner = view.w - 48.0;
        let middle = view.y + view.h * 0.36;
        if let Some(problem) = e.error.clone() {
            let rejected = problem == KEY_REJECTED;
            let shown = if rejected { t!("Pixabay godtar ikke nøkkelen din lenger", "Pixabay no longer accepts your key") } else { &problem };
            self.text(r(x, middle, inner, 26.0), shown, 15.0, SEMIBOLD, TEXT, 1);
            let b = r(x + inner / 2.0 - 80.0, middle + 42.0, 160.0, 36.0);
            if self.button(b, if rejected { t!("Koble til på nytt", "Connect again") } else { t!("Prøv igjen", "Try again") }, true) {
                e.error = None;
                if rejected {
                    e.disconnect();
                }
            }
            return;
        }
        if e.hits.is_empty() && e.shown.is_some() && e.asked.is_none() {
            self.text(r(x, middle, inner, 26.0), t!("Ingen treff", "No results"), 15.0, SEMIBOLD, TEXT, 1);
            self.text(r(x, middle + 28.0, inner, 22.0), t!("Prøv et annet ord, et engelsk ord eller lavere oppløsning.", "Try another word or a lower resolution."), 13.0, REGULAR, MUTED, 1);
            return;
        }
        if std::mem::take(&mut e.to_top) {
            self.scroll[0] = 0.0;
        }
        const GAP: f32 = 18.0;
        let cols = ((inner + GAP) / ((inner / 6.0).clamp(196.0, 320.0) + GAP)).floor().max(2.0);
        let tw = (inner - GAP * (cols - 1.0)) / cols;
        let th = (tw * 9.0 / 16.0).round();
        let row = th + 44.0;
        let y0 = self.begin_scroll(view);
        let net = v.net.as_mut().unwrap();
        // Tomme kort mens det aller første svaret er på vei
        if e.hits.is_empty() {
            for i in 0..(cols as usize * 3) {
                let t = r(x + (i % cols as usize) as f32 * (tw + GAP), y0 + 9.0 + (i / cols as usize) as f32 * row, tw, th);
                self.fill(t, 6.0, CARD);
            }
            self.end_scroll(view, 0.0);
            return;
        }
        let current = v.cfg.file_for(&self.monitor).to_string();
        let (mut clicked, mut fetch) = (None, None);
        for (i, h) in e.hits.iter().enumerate() {
            let t = r(x + (i as f32 % cols) * (tw + GAP), y0 + 9.0 + (i as f32 / cols).floor() * row, tw, th);
            let near = t.y < view.y + view.h * 2.0 && t.y + row > view.y - view.h;
            if near && !e.thumbs.contains_key(&h.thumb) {
                e.thumbs.insert(h.thumb.clone(), Thumb::Waiting);
                net.thumb(&h.thumb);
            } else if !near && e.thumbs.len() > 160 && matches!(e.thumbs.get(&h.thumb), Some(Thumb::Ready(..))) {
                e.thumbs.remove(&h.thumb);
            }
            if t.y > view.y + view.h || t.y + row < view.y {
                self.id += 2;
                continue;
            }
            let f = h.pick(e.res);
            let have = owned(h, &v.cfg.library);
            let busy = e.jobs.contains_key(&h.id);
            // Snarvei: last ned uten å se først. Ligger oppå flisen og må få klikket først.
            let (bx, by) = (t.x + t.w - 21.0, t.y + 21.0);
            let quick = self.press(r(bx - 16.0, by - 16.0, 32.0, 32.0));
            let (id, hot, hit) = self.press(r(t.x, t.y, t.w, th + 28.0));
            let quick_on = have.is_none() && !busy;
            let hit = hit || quick.2;
            if hit && (busy || quick.1 && quick_on) {
                fetch = Some(i);
            } else if hit {
                clicked = Some(i);
            }
            let on = have.is_some_and(|o| o.path == current);
            if on {
                self.frames(t, 6.0, 1.0, 2.5);
            }
            self.fill(t, 6.0, CARD);
            if !self.picture(t, 6.0, &h.thumb, &mut e.thumbs) && matches!(e.thumbs.get(&h.thumb), Some(Thumb::Failed)) {
                self.text(t, t!("Ingen forhåndsvisning", "No preview"), 12.0, REGULAR, MUTED, 1);
            }
            let used = self.badge(t.x + t.w - 7.0, t.y + th - 25.0, &label(f));
            if h.is_video() {
                self.badge(t.x + t.w - 12.0 - used, t.y + th - 25.0, &format!("{}:{:02}", h.secs / 60, h.secs % 60));
            }
            let below = if let Some(j) = e.jobs.get(&h.id) {
                let k = if j.total > 0 { (j.done as f32 / j.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                self.fill(t, 6.0, shade(0.68));
                self.text(r(t.x, t.y + th / 2.0 - 25.0, t.w, 24.0), &percent(k * 100.0), 16.0, SEMIBOLD, TEXT, 1);
                let bar = r(t.x + 20.0, t.y + th / 2.0 + 5.0, t.w - 40.0, 4.0);
                self.fill(bar, 2.0, white(0.25));
                self.fill(r(bar.x, bar.y, bar.w * k, bar.h), 2.0, self.accent);
                t!("Klikk for å avbryte", "Click to cancel").to_string()
            } else if hot || quick.1 {
                if quick_on {
                    self.dot(bx, by, 16.0, if quick.1 { self.accent } else { shade(0.84) });
                    self.arrow_down(bx, by, if quick.1 { self.on_accent } else { TEXT });
                }
                if !(quick.1 && quick_on) {
                    let b = r(t.x + t.w / 2.0 - 56.0, t.y + th / 2.0 - 16.0, 112.0, 32.0);
                    self.fill(b, 16.0, self.accent);
                    self.text(b, t!("Forhåndsvis", "Preview"), 12.5, SEMIBOLD, self.on_accent, 1);
                }
                if quick.1 && quick_on {
                    t!("Last ned og bruk, {}", "Download and use, {}", megabytes(f.bytes))
                } else if h.is_video() {
                    h.credit()
                } else {
                    format!("{} × {}", f.w, f.h)
                }
            } else if on {
                t!("I bruk", "In use").into()
            } else if have.is_some() {
                t!("I biblioteket", "In the library").into()
            } else if h.is_video() {
                h.author.clone()
            } else {
                format!("{} × {}", f.w, f.h)
            };
            self.text(r(t.x, t.y + th + 8.0, t.w, 19.0), &below, 12.0, REGULAR, if hot { TEXT } else { MUTED }, 0);
            self.ring(id, t, 8.0);
        }
        let content = (e.hits.len() as f32 / cols).ceil() * row + 18.0;
        self.end_scroll(view, content);
        // Neste side er på plass før du når bunnen.
        if self.scroll[0] + view.h * 2.2 > content {
            e.fetch_more(net);
        }
        if let Some(n) = e.note.clone() {
            let w = (self.width(&n, 13.0, REGULAR) + 36.0).min(inner);
            let b = r(x + (inner - w) / 2.0, view.y + view.h - 56.0, w, 38.0);
            if self.button(b, &n, false) {
                e.note = None;
            }
        }
        if let Some(i) = fetch {
            e.download(i, &self.monitor, self.single, net);
        }
        if let Some(i) = clicked {
            e.open_view(i, &v.cfg.library, net);
            self.turn(0.0);
            self.focus = None;
            self.in_field = false;
            self.again = true;
        }
    }

    /// Ett treff i stort format, før noe lastes ned.
    fn viewing(&mut self, a: R, v: &mut View) {
        let target = self.chosen(v);
        let e = &mut *v.explore;
        let net = v.net.as_mut().unwrap();
        let id = e.view.as_ref().unwrap().id.clone();
        let Some(i) = e.hits.iter().position(|h| h.id == id) else {
            e.close_view(net);
            self.again = true;
            return;
        };
        let x = a.x + 24.0;
        let inner = a.w - 48.0;
        if i + 6 > e.hits.len() {
            e.fetch_more(net);
        }

        // Scenen har samme form som skjermen, så du ser det slik det blir.
        let shape = v.monitors.iter().find(|m| m.id == self.monitor).or(v.monitors.first()).map_or(16.0 / 9.0, |m| m.full.w() as f32 / m.full.h().max(1) as f32);
        let (top, room) = (66.0, a.h - 66.0 - 104.0);
        let sw = inner.min(room * shape);
        let sh = sw / shape;
        let s = r(x + (inner - sw) / 2.0, top + (room - sh) / 2.0, sw, sh);
        let h = e.hits[i].clone();
        self.fill(s, 0.0, CARD);
        self.picture(s, 0.0, &h.thumb, &mut e.thumbs);
        let w = e.view.as_mut().unwrap();
        // Lar den seg ikke spille, kastes den, så neste forsøk henter den på nytt.
        if let Some(bad) = w.path.as_ref().and_then(|p| v.infos.iter().find(|f| f.path == *p && f.error)) {
            self.actions.push(Action::Delete(bad.path.clone()));
            (w.problem, w.path) = (Some(bad.text.clone()), None);
        }
        if let Some(p) = &w.path {
            let k = self.dpi / 96.0;
            let px = |v: f32| (v * k).round() as i32;
            self.stage = Some((p.clone(), crate::geometry::Rect::new(px(s.x), px(s.y), px(s.x + s.w), px(s.y + s.h)), false));
        } else if let Some(p) = w.problem.clone() {
            let b = r(s.x, s.y + s.h / 2.0 - 20.0, s.w, 40.0);
            self.fill(b, 0.0, [0.0, 0.0, 0.0, 0.7]);
            self.text(b, &p, 13.0, REGULAR, ERROR, 1);
        } else {
            // Miniatyren står her mens den lette utgaven hentes.
            let t = if w.total > 0 { (w.done as f32 / w.total as f32).clamp(0.03, 1.0) } else { 0.03 };
            self.fill(r(s.x, s.y + s.h - 4.0, s.w, 4.0), 0.0, [0.0, 0.0, 0.0, 0.5]);
            self.fill(r(s.x, s.y + s.h - 4.0, s.w * t, 4.0), 0.0, self.accent);
        }

        let y = a.h - 88.0;
        // Bla
        let mut go = None;
        for (right, cx) in [(false, x + 18.0), (true, x + 62.0)] {
            let can = if right { i + 1 < e.hits.len() } else { i > 0 };
            let (_, hit) = self.round(cx, y + 24.0, 18.0, if can { CONTROL } else { CARD }, if can { CONTROL_HOT } else { CARD });
            self.chevron(cx, y + 24.0, right, if can { TEXT } else { white(0.25) });
            let key = if right { Key::Right } else { Key::Left };
            let pressed = self.input.key == Some(key);
            if pressed {
                self.input.key = None;
            }
            if can && (hit || pressed) {
                go = Some(if right { i + 1 } else { i - 1 });
            }
        }

        let f = h.pick(e.res);
        let have = owned(&h, &v.cfg.library).map(|o| o.path.clone());
        let current = have.as_deref() == Some(v.cfg.file_for(&self.monitor)) && have.is_some();
        let close = r(x + inner - 82.0, y + 5.0, 82.0, 38.0);
        // Knappen sier hvilken skjerm det gjelder når det er flere. Er det trangt, sier rammen det alene.
        let target = target.filter(|_| inner >= 720.0);
        let size = megabytes(f.bytes);
        let label = match (&have, current, &target) {
            (_, true, Some(s)) => t!("I bruk på {}", "In use on {}", s),
            (_, true, None) => t!("I bruk på skrivebordet", "In use on the desktop").into(),
            (Some(_), _, Some(s)) => t!("Bruk på {}", "Use on {}", s),
            (Some(_), _, None) => t!("Bruk på skrivebordet", "Use on the desktop").into(),
            (None, _, Some(s)) => t!("Last ned og bruk på {}, {}", "Download and use on {}, {}", s, size),
            (None, _, None) => t!("Last ned og bruk, {}", "Download and use, {}", size),
        };
        let main_w = (self.width(&label, 13.0, SEMIBOLD) + 32.0).clamp(226.0, 380.0);
        let main = r(close.x - 10.0 - main_w, y + 5.0, main_w, 38.0);

        // Hva dette er
        let tx = x + 98.0;
        let tw = main.x - tx - 16.0;
        let title = if h.title.is_empty() { format!("{} × {}", f.w, f.h) } else { super::file_name(&h.title).to_string() };
        self.text(r(tx, y + 3.0, tw, 22.0), &title, 14.5, SEMIBOLD, TEXT, 0);
        // Er det trangt, går opphavet foran målene. De står på flisen også.
        let facts = if h.is_video() { format!("{} × {} · {}:{:02}", f.w, f.h, h.secs / 60, h.secs % 60) } else { t!("Stillbilde", "Still picture").to_string() };
        let credit = h.credit();
        let (fw, dot, cw) = (self.width(&facts, 12.5, REGULAR), self.width(" · ", 12.5, REGULAR) + 3.0, self.width(&credit, 12.5, REGULAR));
        let both = fw + dot + cw <= tw;
        if both || cw > tw {
            self.text(r(tx, y + 25.0, fw + 2.0, 20.0), &facts, 12.5, REGULAR, MUTED, 0);
        }
        if both {
            self.text(r(tx + fw, y + 25.0, dot, 20.0), "·", 12.5, REGULAR, MUTED, 1);
        }
        let cx = if both { tx + fw + dot } else { tx };
        if cw <= tw && self.link(cx, y + 25.0, &credit, 12.5).1 && !h.page.is_empty() {
            self.actions.push(Action::Open(h.page.clone()));
        }

        // Valget
        let enter = self.focus.is_none() && self.input.key == Some(Key::Activate);
        if enter {
            self.input.key = None;
        }
        if let Some(j) = e.jobs.get(&h.id) {
            let k = if j.total > 0 { (j.done as f32 / j.total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let (id, hot, hit) = self.press(main);
            self.fill(main, 6.0, if hot { CONTROL_HOT } else { CONTROL });
            self.fill(r(main.x, main.y + main.h - 4.0, main.w * k, 4.0), 2.0, self.accent);
            self.text(main, &t!("Laster ned {}. Avbryt", "Downloading {}. Cancel", percent(k * 100.0)), 13.0, REGULAR, TEXT, 1);
            self.ring(id, main, 6.0);
            if hit {
                net.cancel(&h.id);
            }
        } else if current {
            self.stroke(main, 6.0, self.accent, 1.5);
            self.text(main, &label, 13.0, SEMIBOLD, self.accent, 1);
        } else if let Some(p) = have {
            if self.button(main, &label, true) || enter {
                self.apply(&p, v.cfg, v.monitors);
                self.again = true;
            }
        } else if self.button(main, &label, true) || enter {
            e.download(i, &self.monitor, self.single, net);
            self.again = true;
        }
        let note = e.note.clone();
        if let Some(n) = note {
            self.text(r(x, y - 22.0, inner, 20.0), &n, 12.5, REGULAR, ERROR, 1);
        }
        if self.button(close, t!("Tilbake", "Back"), false) {
            e.close_view(net);
            self.turn(0.0);
            self.again = true;
        }
        if let Some(n) = go {
            e.open_view(n, &v.cfg.library, net);
            self.again = true;
        }
    }

    /// Hele veien fra ingen konto til ferdig tilkoblet.
    fn guide(&mut self, a: R, v: &mut View) {
        let e = &mut *v.explore;
        let w = (a.w - 64.0).min(600.0);
        let x = a.x + (a.w - w) / 2.0;
        let mut y = a.y + 18.0;
        self.text(r(x, y, w, 28.0), t!("Koble til Pixabay", "Connect to Pixabay"), 18.0, SEMIBOLD, TEXT, 0);
        y += 34.0;
        y += self.para(x, y, w, t!("Pixabay har gratis videoer i opptil 4K. Alle trenger sin egen, gratis nøkkel. Det tar et par minutter, og du gjør det bare én gang.", "Pixabay has free videos in up to 4K. Everyone needs their own free key. It takes a couple of minutes, and you only do it once."), 13.5, MUTED, 0) + 22.0;

        let steps = [t!("Lag en gratis konto", "Create a free account"), t!("Finn nøkkelen din", "Find your key"), t!("Kopier nøkkelen", "Copy the key")];
        for (i, title) in steps.iter().enumerate() {
            let (done, active) = (i < e.guide.step, i == e.guide.step);
            let top = y;
            let c = (x + 14.0, y + 14.0);
            self.dot(c.0, c.1, 14.0, if active || done { self.accent } else { CONTROL });
            if done {
                self.line(c.0 - 5.5, c.1 + 0.5, c.0 - 1.5, c.1 + 4.5, self.on_accent, 2.2);
                self.line(c.0 - 1.5, c.1 + 4.5, c.0 + 6.0, c.1 - 4.5, self.on_accent, 2.2);
            } else {
                self.text(r(x, y, 28.0, 28.0), &(i + 1).to_string(), 14.0, SEMIBOLD, if active { self.on_accent } else { MUTED }, 1);
            }
            let (tx, iw) = (x + 44.0, w - 44.0);
            // Et ferdig steg kan åpnes igjen
            let head = r(tx, y, iw, 28.0);
            if done && !e.guide.checking {
                let (id, _, hit) = self.press(head);
                if hit {
                    e.guide = Guide { step: i, ..Guide::default() };
                }
                self.ring(id, head, 4.0);
            }
            self.text(head, title, 15.0, SEMIBOLD, if active || done { TEXT } else { MUTED }, 0);
            y += 32.0;
            if active {
                let go = |ui: &mut Ui, url: &str, step: usize, e: &mut Explore| {
                    ui.actions.push(Action::Open(url.into()));
                    e.guide = Guide { step, ..Guide::default() };
                };
                match i {
                    0 => {
                        y += self.para(tx, y, iw, t!("Registrer deg hos Pixabay i nettleseren. Bekreft e-posten hvis de ber om det. Har du konto, logger du bare inn.", "Sign up at Pixabay in your browser. Confirm the email if they ask for it. If you have an account, just log in."), 13.0, MUTED, 0) + 14.0;
                        if self.button(r(tx, y, 130.0, 36.0), t!("Lag konto", "Create account"), true) {
                            go(self, REGISTER, 1, e);
                        }
                        if self.button(r(tx + 140.0, y, 150.0, 36.0), t!("Jeg har konto", "I have an account"), false) {
                            go(self, LOGIN, 1, e);
                        }
                        y += 36.0;
                    }
                    1 => {
                        y += self.para(tx, y, iw, t!("Når du er logget inn, åpner du nøkkelsiden. Se etter tabellen «Parameters». Nøkkelen står på den øverste linjen:", "Once you are logged in, open the key page. Look for the table “Parameters”. The key is on the top row:"), 13.0, MUTED, 0) + 10.0;
                        // Slik ser linjen ut på siden
                        let t = r(tx, y, iw.min(500.0), 40.0);
                        self.fill(t, 6.0, CARD);
                        self.text(r(t.x + 14.0, t.y, 110.0, t.h), "key (required)", 13.0, SEMIBOLD, TEXT, 0);
                        self.text(r(t.x + 130.0, t.y, 40.0, t.h), "str", 13.0, REGULAR, MUTED, 0);
                        let k = r(t.x + 172.0, t.y + 8.0, t.w - 186.0, 24.0);
                        self.stroke(k, 5.0, self.accent, 1.5);
                        self.text(k.inset(6.0), t!("Nøkkelen din står her", "Your key is here"), 12.5, REGULAR, self.accent, 1);
                        y += 54.0;
                        if self.button(r(tx, y, 160.0, 36.0), t!("Åpne nøkkelsiden", "Open the key page"), true) {
                            go(self, KEY_PAGE, 2, e);
                        }
                        y += 36.0;
                    }
                    _ => {
                        y += self.para(tx, y, iw, t!("Merk hele nøkkelen, med tallene, bindestreken og bokstavene, og trykk Ctrl+C. Motiv oppdager den og gjør resten.", "Select the whole key, with the digits, the hyphen and the letters, and press Ctrl+C. Motiv notices it and does the rest."), 13.0, MUTED, 0) + 12.0;
                        let (s, c) = match (&e.guide.problem, e.guide.checking) {
                            (_, true) => (t!("Fant nøkkelen. Sjekker den hos Pixabay …", "Found the key. Checking it with Pixabay …"), self.accent),
                            (Some(p), _) => (p.as_str(), ERROR),
                            _ => (t!("Venter på at du kopierer nøkkelen …", "Waiting for you to copy the key …"), self.accent),
                        };
                        self.dot(tx + 5.0, y + 9.0, 4.0, c);
                        y += self.para(tx + 18.0, y, iw - 18.0, s, 13.0, if c == ERROR { ERROR } else { TEXT }, 0) + 14.0;
                        let fw = iw - 240.0;
                        self.field(r(tx, y, fw, 36.0), &mut e.guide.field, t!("Eller lim den inn her", "Or paste it here"), false);
                        let enter = std::mem::take(&mut self.input.enter);
                        if (self.button(r(tx + fw + 10.0, y, 96.0, 36.0), t!("Koble til", "Connect"), false) || enter) && !e.guide.field.text.is_empty() {
                            match crate::catalog::find_key(&e.guide.field.text) {
                                Some(k) => {
                                    e.guide.tried.clear();
                                    e.try_key(k, v.net.as_ref().unwrap());
                                }
                                None => e.guide.problem = Some(t!("Det ser ikke ut som en Pixabay-nøkkel. Den har tall, en bindestrek og 25 tegn til.", "That doesn't look like a Pixabay key. It has digits, a hyphen and 25 more characters.").into()),
                            }
                        }
                        if self.button(r(tx + fw + 116.0, y, 124.0, 36.0), t!("Åpne siden igjen", "Open page again"), false) {
                            self.actions.push(Action::Open(KEY_PAGE.into()));
                        }
                        y += 36.0;
                    }
                }
                y += 6.0;
            }
            if i < 2 {
                self.fill(r(x + 13.0, top + 34.0, 2.0, (y - top - 28.0).max(8.0)), 1.0, if done { self.accent } else { white(0.12) });
            }
            y += 14.0;
        }
        y += 6.0;
        self.para(x, y, w, t!("Nøkkelen lagres kryptert på denne PC-en og sendes bare til Pixabay. Motiv ser på utklippstavlen kun mens veiviseren venter på den.", "The key is stored encrypted on this PC and is only sent to Pixabay. Motiv looks at the clipboard only while this guide is waiting for it."), 12.0, MUTED, 0);
    }
}
