//! Innstillinger og et lite, lesbart tekstformat (INI-aktig) for å lagre dem.

use std::fmt::Write;

macro_rules! choice {
    ($name:ident { $($var:ident = $key:literal),+ $(,)? } default $def:ident) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum $name { $($var),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            pub fn key(self) -> &'static str { match self { $($name::$var => $key),+ } }
            pub fn parse(s: &str) -> Self { match s { $($key => $name::$var,)+ _ => $name::$def } }
        }
        impl Default for $name { fn default() -> Self { $name::$def } }
    };
}

choice!(Layout { Same = "same", PerMonitor = "per-monitor", Span = "span" } default Same);
choice!(PauseMode { Focus = "focus", Covered = "covered", Fullscreen = "fullscreen", Never = "never" } default Focus);
choice!(Fit { Fill = "fill", Contain = "contain", Stretch = "stretch", Original = "original" } default Fill);

choice!(Language { Auto = "auto", Norwegian = "no", English = "en" } default Auto);

/// Utseende for én bakgrunn. Følger filen, uansett hvilken skjerm den vises på.
#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    pub fit: Fit,
    pub zoom: f32,
    pub speed: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub crisp: bool,
    /// Regn ut mellombilder: 0 = av, 1 = skjermens takt, ellers bilder per sekund
    pub boost: u32,
    /// La slutten av videoen gli over i starten
    pub seam: bool,
    /// Vis været på denne bakgrunnen, når været er slått på
    pub weather: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look { fit: Fit::Fill, zoom: 1.0, speed: 1.0, brightness: 1.0, contrast: 1.0, saturation: 1.0, crisp: false, boost: 0, seam: true, weather: true }
    }
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Item {
    pub path: String,
    pub look: Look,
    /// Hvem som laget den, og siden den kom fra. Tomt for egne filer.
    pub credit: String,
    pub link: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Config {
    /// Auto følger språket i Windows
    pub language: Language,
    /// De innebygde motivene er lagt i biblioteket. Da kan de også fjernes for godt.
    pub motifs: bool,
    /// Guiden for nye brukere er ikke fullført ennå
    pub tour: bool,
    pub layout: Layout,
    pub pause_mode: PauseMode,
    pub cover_pct: u32,
    pub pause_on_battery: bool,
    pub release_when_idle: bool,
    pub eco: bool,
    /// 0 = samme som kilden
    pub fps_cap: u32,
    pub scale_pct: u32,
    pub gif_cache_mb: u32,
    /// 0 = av
    pub rotate_min: u32,
    pub shuffle: bool,
    pub paused: bool,
    /// Nødutgang: den gamle presentasjonsmodellen, hvis den raske gir svart skjerm.
    pub legacy_present: bool,
    /// Ton over når bakgrunnen byttes
    pub fades: bool,
    /// Menylyder: 0 = av, 1 = lave, 2 = vanlige
    pub sounds: u32,
    /// Bevegelse i menyene
    pub motion: bool,
    /// Skjermsparer etter så mange minutter. 0 = av
    pub saver_min: u32,
    /// Skjermspareren viser motivene på omgang i stedet for bakgrunnen
    pub saver_motifs: bool,
    pub weather: bool,
    /// Stedet været gjelder. Uten navn er ikke noe sted valgt.
    pub place: String,
    pub lat: f32,
    pub lon: f32,
    pub shared: String,
    pub monitors: Vec<(String, String)>,
    pub library: Vec<Item>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            language: Language::Auto,
            motifs: false,
            tour: false,
            layout: Layout::Same,
            pause_mode: PauseMode::Focus,
            cover_pct: 95,
            pause_on_battery: false,
            release_when_idle: true,
            eco: true,
            fps_cap: 0,
            scale_pct: 100,
            gif_cache_mb: 128,
            rotate_min: 0,
            shuffle: false,
            paused: false,
            legacy_present: false,
            fades: true,
            sounds: 1,
            motion: true,
            saver_min: 0,
            saver_motifs: false,
            weather: false,
            place: String::new(),
            lat: 0.0,
            lon: 0.0,
            shared: String::new(),
            monitors: Vec::new(),
            library: Vec::new(),
        }
    }
}

pub fn same_path(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

impl Config {
    pub fn item(&self, path: &str) -> Option<&Item> {
        self.library.iter().find(|i| same_path(&i.path, path))
    }
    pub fn item_mut(&mut self, path: &str) -> Option<&mut Item> {
        self.library.iter_mut().find(|i| same_path(&i.path, path))
    }

    /// Hvilken fil som hører til en skjerm med gjeldende oppsett. Tom streng = ingen.
    pub fn file_for(&self, monitor: &str) -> &str {
        match self.layout {
            Layout::PerMonitor => {
                self.monitors.iter().find(|(id, _)| id == monitor).map(|(_, p)| p.as_str()).unwrap_or("")
            }
            _ => &self.shared,
        }
    }

    pub fn assign(&mut self, monitor: &str, path: &str) {
        if self.layout == Layout::PerMonitor {
            match self.monitors.iter_mut().find(|(id, _)| id == monitor) {
                Some(slot) => slot.1 = path.to_string(),
                None => self.monitors.push((monitor.to_string(), path.to_string())),
            }
        } else {
            self.shared = path.to_string();
        }
    }

    /// Gir én skjerm sin egen bakgrunn. De andre i `all` beholder det de viser nå.
    pub fn assign_only(&mut self, monitor: &str, path: &str, all: &[String]) {
        if self.layout != Layout::PerMonitor {
            let s = self.shared.clone();
            self.layout = Layout::PerMonitor;
            all.iter().for_each(|id| self.assign(id, &s));
        }
        self.assign(monitor, path);
    }

    pub fn add(&mut self, path: &str) {
        if self.item(path).is_none() {
            self.library.push(Item { path: path.to_string(), ..Item::default() });
        }
    }

    pub fn remove(&mut self, path: &str) {
        self.library.retain(|i| !same_path(&i.path, path));
        if same_path(&self.shared, path) {
            self.shared.clear();
        }
        self.monitors.retain(|(_, p)| !same_path(p, path));
    }

    /// Neste bakgrunn i biblioteket etter `current`.
    pub fn next_after(&self, current: &str, random: u64) -> Option<String> {
        let n = self.library.len();
        if n < 2 {
            return None;
        }
        let at = self.library.iter().position(|i| same_path(&i.path, current));
        let next = match (at, self.shuffle) {
            (Some(i), true) => (i + 1 + (random % (n as u64 - 1)) as usize) % n,
            (Some(i), false) => (i + 1) % n,
            (None, _) => 0,
        };
        Some(self.library[next].path.clone())
    }

    pub fn to_text(&self) -> String {
        let mut s = String::with_capacity(1024);
        let b = |v: bool| if v { "yes" } else { "no" };
        let _ = writeln!(s, "# Motiv. Kan redigeres for hånd mens programmet er avsluttet.");
        let _ = writeln!(s, "[app]");
        let _ = writeln!(s, "language={}", self.language.key());
        let _ = writeln!(s, "motifs={}", b(self.motifs));
        let _ = writeln!(s, "tour={}", b(self.tour));
        let _ = writeln!(s, "layout={}", self.layout.key());
        let _ = writeln!(s, "pause={}", self.pause_mode.key());
        let _ = writeln!(s, "cover_pct={}", self.cover_pct);
        let _ = writeln!(s, "pause_on_battery={}", b(self.pause_on_battery));
        let _ = writeln!(s, "release_when_idle={}", b(self.release_when_idle));
        let _ = writeln!(s, "eco={}", b(self.eco));
        let _ = writeln!(s, "fps_cap={}", self.fps_cap);
        let _ = writeln!(s, "scale_pct={}", self.scale_pct);
        let _ = writeln!(s, "gif_cache_mb={}", self.gif_cache_mb);
        let _ = writeln!(s, "rotate_min={}", self.rotate_min);
        let _ = writeln!(s, "shuffle={}", b(self.shuffle));
        let _ = writeln!(s, "paused={}", b(self.paused));
        let _ = writeln!(s, "legacy_present={}", b(self.legacy_present));
        let _ = writeln!(s, "fades={}", b(self.fades));
        let _ = writeln!(s, "sounds={}", self.sounds);
        let _ = writeln!(s, "motion={}", b(self.motion));
        let _ = writeln!(s, "saver_min={}", self.saver_min);
        let _ = writeln!(s, "saver_motifs={}", b(self.saver_motifs));
        let _ = writeln!(s, "weather={}", b(self.weather));
        let _ = writeln!(s, "place={}\nlat={:.2}\nlon={:.2}", self.place, self.lat, self.lon);
        let _ = writeln!(s, "shared={}", self.shared);
        for (id, path) in &self.monitors {
            let _ = writeln!(s, "\n[monitor]\nid={id}\nfile={path}");
        }
        for it in &self.library {
            let l = &it.look;
            let _ = writeln!(
                s,
                "\n[wallpaper]\nfile={}\nfit={}\nzoom={:.2}\nspeed={:.2}\nbrightness={:.2}\ncontrast={:.2}\nsaturation={:.2}\ncrisp={}\nboost={}\nseam={}\nweather={}",
                it.path, l.fit.key(), l.zoom, l.speed, l.brightness, l.contrast, l.saturation, b(l.crisp), l.boost, b(l.seam), b(l.weather)
            );
            if !it.credit.is_empty() || !it.link.is_empty() {
                let _ = writeln!(s, "credit={}\nlink={}", it.credit, it.link);
            }
        }
        s
    }

    pub fn from_text(text: &str) -> Config {
        let mut c = Config::default();
        let mut section = "";
        for raw in text.trim_start_matches('\u{feff}').lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                section = match line {
                    "[monitor]" => {
                        c.monitors.push(Default::default());
                        "monitor"
                    }
                    "[wallpaper]" => {
                        c.library.push(Item::default());
                        "wallpaper"
                    }
                    "[app]" => "app",
                    _ => "",
                };
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let yes = matches!(v, "yes" | "true" | "1");
            let int = |d: u32, lo: u32, hi: u32| v.parse::<u32>().map(|n| n.clamp(lo, hi)).unwrap_or(d);
            let num = |lo: f32, hi: f32| match v.parse::<f32>() {
                Ok(n) if n.is_finite() => n.clamp(lo, hi),
                _ => 1.0,
            };
            let degrees = |most: f32| v.parse::<f32>().ok().filter(|n| n.is_finite()).map_or(0.0, |n| n.clamp(-most, most));
            match section {
                "app" => match k {
                    "language" => c.language = Language::parse(v),
                    "motifs" => c.motifs = yes,
                    "tour" => c.tour = yes,
                    "layout" => c.layout = Layout::parse(v),
                    "pause" => c.pause_mode = PauseMode::parse(v),
                    "cover_pct" => c.cover_pct = int(95, 30, 100),
                    "pause_on_battery" => c.pause_on_battery = yes,
                    "release_when_idle" => c.release_when_idle = yes,
                    "eco" => c.eco = yes,
                    "fps_cap" => c.fps_cap = int(0, 0, 240),
                    "scale_pct" => c.scale_pct = int(100, 25, 100),
                    "gif_cache_mb" => c.gif_cache_mb = int(128, 0, 2048),
                    "rotate_min" => c.rotate_min = int(0, 0, 1440),
                    "shuffle" => c.shuffle = yes,
                    "paused" => c.paused = yes,
                    "legacy_present" => c.legacy_present = yes,
                    "fades" => c.fades = yes,
                    "sounds" => c.sounds = int(1, 0, 2),
                    "motion" => c.motion = yes,
                    "saver_min" => c.saver_min = int(0, 0, 240),
                    "saver_motifs" => c.saver_motifs = yes,
                    "weather" => c.weather = yes,
                    "place" => c.place = v.to_string(),
                    "lat" => c.lat = degrees(90.0),
                    "lon" => c.lon = degrees(180.0),
                    "shared" => c.shared = v.to_string(),
                    _ => {}
                },
                "monitor" => {
                    if let Some(m) = c.monitors.last_mut() {
                        match k {
                            "id" => m.0 = v.to_string(),
                            "file" => m.1 = v.to_string(),
                            _ => {}
                        }
                    }
                }
                "wallpaper" => {
                    if let Some(it) = c.library.last_mut() {
                        let l = &mut it.look;
                        match k {
                            "file" => it.path = v.to_string(),
                            "credit" => it.credit = v.to_string(),
                            "link" => it.link = v.to_string(),
                            "fit" => l.fit = Fit::parse(v),
                            "zoom" => l.zoom = num(1.0, 3.0),
                            "speed" => l.speed = num(0.25, 2.0),
                            "brightness" => l.brightness = num(0.1, 1.5),
                            "contrast" => l.contrast = num(0.5, 1.5),
                            "saturation" => l.saturation = num(0.0, 2.0),
                            "crisp" => l.crisp = yes,
                            "boost" => l.boost = int(0, 0, 480),
                            "seam" => l.seam = yes,
                            "weather" => l.weather = yes,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        c.monitors.retain(|(id, _)| !id.is_empty());
        c.library.retain(|i| !i.path.is_empty());
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut c = Config::default();
        c.layout = Layout::PerMonitor;
        c.pause_mode = PauseMode::Covered;
        c.fps_cap = 30;
        c.language = Language::English;
        c.motifs = true;
        c.add("motiv:sea");
        c.add(r"C:\Bilder\Skjærgård = natt #1.gif");
        c.add(r"D:\video.mp4");
        c.library[1].look = Look { fit: Fit::Contain, zoom: 1.25, speed: 0.5, brightness: 0.8, contrast: 1.1, saturation: 0.0, crisp: true, boost: 60, seam: false, weather: false };
        (c.fades, c.sounds, c.motion, c.saver_min, c.saver_motifs) = (false, 2, false, 15, true);
        (c.weather, c.place, c.lat, c.lon) = (true, "Å, Lofoten, Norge".into(), 67.88, -12.98);
        c.library[2].credit = "Ola på Pixabay".into();
        c.library[2].link = "https://pixabay.com/videos/id-1/".into();
        c.assign("DISPLAY#A", r"D:\video.mp4");
        c.assign("DISPLAY#B", r"C:\Bilder\Skjærgård = natt #1.gif");
        assert_eq!(Config::from_text(&c.to_text()), c);
    }

    #[test]
    fn files_from_older_versions_get_the_new_things() {
        let c = Config::from_text("[app]\nlanguage=no\nmotifs=yes\nshared=a.mp4\n[wallpaper]\nfile=a.mp4\nspeed=1.50\nboost=60\n");
        assert!(c.fades && c.motion && c.sounds == 1);
        assert!(!c.tour, "den som har brukt Motiv før, skal ikke møte guiden");
        assert!(!c.weather && c.saver_min == 0 && c.place.is_empty());
        assert!(c.library[0].look.seam && c.library[0].look.weather && c.library[0].look.boost == 60);
    }

    #[test]
    fn garbage_is_survivable() {
        let c = Config::from_text("lol\n[app]\nfps_cap=abc\ncover_pct=9999\n[wallpaper]\nzoom=NaN\nfile=a.gif\n[wallpaper]\n[monitor]\nfile=x\n[hva]\nlayout=span");
        assert_eq!(c.fps_cap, 0);
        assert_eq!(c.cover_pct, 100);
        assert_eq!(c.library.len(), 1);
        assert_eq!(c.library[0].look.zoom, 1.0);
        assert!(c.monitors.is_empty());
        assert_eq!(c.layout, Layout::Same);
    }

    #[test]
    fn paths_ignore_case_and_remove_clears_use() {
        let mut c = Config::default();
        c.add(r"C:\A.gif");
        c.add(r"c:\a.GIF");
        assert_eq!(c.library.len(), 1);
        c.shared = r"c:\a.gif".into();
        c.remove(r"C:\A.gif");
        assert!(c.library.is_empty() && c.shared.is_empty());
    }

    #[test]
    fn rotation_never_repeats() {
        let mut c = Config::default();
        for f in ["a", "b", "c"] {
            c.add(f);
        }
        assert_eq!(c.next_after("c", 0).unwrap(), "a");
        c.shuffle = true;
        for r in 0..20 {
            assert_ne!(c.next_after("b", r).unwrap(), "b");
        }
    }

    #[test]
    fn one_screen_gets_its_own() {
        let all = ["v".to_string(), "h".to_string()];
        let mut c = Config { shared: "felles".into(), layout: Layout::Same, monitors: vec![("h".into(), "gammel".into())], ..Config::default() };
        c.assign_only("v", "ny", &all);
        assert!(c.layout == Layout::PerMonitor);
        assert_eq!((c.file_for("v"), c.file_for("h")), ("ny", "felles"));
        c.assign_only("h", "nyere", &all);
        assert_eq!((c.file_for("v"), c.file_for("h")), ("ny", "nyere"));
    }
}
