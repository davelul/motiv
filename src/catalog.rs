//! Kildene i Utforsk: hvordan de spørres, og hvordan svarene leses. Ren logikk.

use crate::t;
use std::collections::HashMap;
use tinyjson::JsonValue;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    /// Video. Krever brukerens egen, gratis nøkkel.
    Pixabay,
    /// Kun stillbilder. Ingen nøkkel.
    Wallhaven,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Res {
    Hd,
    Qhd,
    Uhd,
}

impl Res {
    pub const ALL: [Res; 3] = [Res::Hd, Res::Qhd, Res::Uhd];
    pub fn size(self) -> (u32, u32) {
        match self {
            Res::Hd => (1920, 1080),
            Res::Qhd => (2560, 1440),
            Res::Uhd => (3840, 2160),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Query {
    pub source: Source,
    pub text: String,
    pub res: Res,
    pub newest: bool,
    pub page: u32,
    /// Søk på norsk hos Pixabay
    pub norwegian: bool,
}

/// Én utgave av en video eller et bilde.
#[derive(Clone, PartialEq, Debug)]
pub struct FileOpt {
    pub url: String,
    pub w: u32,
    pub h: u32,
    pub bytes: u64,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Hit {
    /// Unik på tvers av kildene
    pub id: String,
    pub source: Source,
    pub thumb: String,
    pub page: String,
    pub author: String,
    pub title: String,
    pub secs: u32,
    /// Minste først
    pub files: Vec<FileOpt>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Page {
    pub hits: Vec<Hit>,
    pub total: usize,
    pub more: bool,
}

const PER_PAGE: u32 = 60;

fn base(source: Source) -> String {
    #[cfg(feature = "selftest")]
    if let Ok(b) = std::env::var("MOTIV_API") {
        return format!("{b}/{}", if source == Source::Pixabay { "pixabay" } else { "wallhaven" });
    }
    match source {
        Source::Pixabay => "https://pixabay.com".into(),
        Source::Wallhaven => "https://wallhaven.cc".into(),
    }
}

/// Bare adresser hos kildene selv, og bare kryptert.
pub fn trusted(url: &str) -> bool {
    #[cfg(feature = "selftest")]
    if url.starts_with("http://127.0.0.1:") {
        return true;
    }
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or("").to_ascii_lowercase();
    ["pixabay.com", "wallhaven.cc"].iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|p| p.ends_with('.')))
}

pub fn encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// Ryddet søketekst, så «  Hav » og «hav» deler hurtiglager.
pub fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(100).collect()
}

impl Query {
    /// Adressen uten nøkkel. Brukes også som navn i hurtiglageret.
    pub fn url(&self) -> String {
        let (w, h) = self.res.size();
        let q = encode(&self.text);
        match self.source {
            Source::Pixabay => format!(
                "{}/api/videos/?q={q}&lang={}&min_width={w}&min_height={h}&safesearch=true&order={}&page={}&per_page={PER_PAGE}",
                base(self.source),
                if self.norwegian { "no" } else { "en" },
                if self.newest { "latest" } else { "popular" },
                self.page
            ),
            Source::Wallhaven => format!(
                "{}/api/v1/search?q={q}&categories=110&purity=100&ratios=landscape&atleast={w}x{h}&order=desc&sorting={}&page={}",
                base(self.source),
                match (self.newest, self.text.is_empty()) {
                    (true, _) => "date_added",
                    (false, true) => "toplist&topRange=1M",
                    (false, false) => "favorites",
                },
                self.page
            ),
        }
    }

    pub fn url_with_key(&self, key: &str) -> String {
        match self.source {
            Source::Pixabay => format!("{}&key={}", self.url(), encode(key)),
            Source::Wallhaven => self.url(),
        }
    }
}

pub fn check_url(key: &str) -> String {
    format!("{}/api/videos/?per_page=3&key={}", base(Source::Pixabay), encode(key))
}

/// Finner en Pixabay-nøkkel i det som ble kopiert: tall, bindestrek og 25 heksadesimale tegn.
pub fn find_key(text: &str) -> Option<String> {
    if text.len() > 4000 {
        return None;
    }
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').find_map(|w| {
        let (a, b) = w.split_once('-')?;
        let ok = (4..=12).contains(&a.len())
            && a.bytes().all(|c| c.is_ascii_digit())
            && b.len() == 25
            && b.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
        ok.then(|| w.to_string())
    })
}

type Obj = HashMap<String, JsonValue>;

fn text(o: &Obj, k: &str) -> String {
    // Navn kommer fra nettet: ingen linjeskift eller styretegn inn i våre filer.
    o.get(k).and_then(|v| v.get::<String>()).map(|s| s.chars().filter(|c| !c.is_control()).take(300).collect()).unwrap_or_default()
}

fn num(o: &Obj, k: &str) -> f64 {
    match o.get(k) {
        Some(JsonValue::Number(n)) if n.is_finite() && *n >= 0.0 => *n,
        // Wallhaven sender noen tall som tekst når en konto er innblandet
        Some(JsonValue::String(s)) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn obj<'a>(o: &'a Obj, k: &str) -> Option<&'a Obj> {
    o.get(k)?.get()
}

fn file(url: String, o: &Obj, w: &str, h: &str, bytes: &str) -> Option<FileOpt> {
    let f = FileOpt { url, w: num(o, w) as u32, h: num(o, h) as u32, bytes: num(o, bytes) as u64 };
    (trusted(&f.url) && f.w > 0 && f.h > 0).then_some(f)
}

pub fn parse(q: &Query, body: &str) -> Option<Page> {
    let v: JsonValue = body.parse().ok()?;
    let root: &Obj = v.get()?;
    let list = |k: &str| root.get(k).and_then(|v| v.get::<Vec<JsonValue>>());
    match q.source {
        Source::Pixabay => {
            let hits: Vec<Hit> = list("hits")?
                .iter()
                .filter_map(|h| {
                    let h: &Obj = h.get()?;
                    let v = obj(h, "videos")?;
                    let mut files: Vec<FileOpt> = ["tiny", "small", "medium", "large"]
                        .iter()
                        .filter_map(|k| obj(v, k))
                        .filter_map(|f| file(text(f, "url"), f, "width", "height", "size"))
                        .collect();
                    files.sort_by_key(|f| f.w as u64 * f.h as u64);
                    // Minste miniatyr som er skarp nok
                    let thumb = ["tiny", "small", "medium", "large"].iter().filter_map(|k| obj(v, k)).map(|f| text(f, "thumbnail")).find(|t| trusted(t))?;
                    let page = text(h, "pageURL");
                    let tags = text(h, "tags");
                    Some(Hit {
                        id: format!("pixabay-{}", num(h, "id") as u64),
                        source: q.source,
                        thumb,
                        page: if trusted(&page) { page } else { String::new() },
                        author: text(h, "user"),
                        title: tags.split(',').map(str::trim).filter(|t| !t.is_empty()).take(3).collect::<Vec<_>>().join(" "),
                        secs: num(h, "duration") as u32,
                        files,
                    })
                })
                .filter(|h| !h.files.is_empty())
                .collect();
            let total = num(root, "totalHits") as usize;
            Some(Page { more: ((q.page * PER_PAGE) as usize) < total && !hits.is_empty(), hits, total })
        }
        Source::Wallhaven => {
            let hits: Vec<Hit> = list("data")?
                .iter()
                .filter_map(|h| {
                    let h: &Obj = h.get()?;
                    if text(h, "purity") != "sfw" {
                        return None;
                    }
                    let f = file(text(h, "path"), h, "dimension_x", "dimension_y", "file_size")?;
                    let thumb = text(obj(h, "thumbs")?, "large");
                    let page = text(h, "url");
                    let id = text(h, "id");
                    Some(Hit {
                        id: format!("wallhaven-{}", id.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>()),
                        source: q.source,
                        thumb: trusted(&thumb).then_some(thumb)?,
                        page: if trusted(&page) { page } else { String::new() },
                        author: String::new(),
                        title: String::new(),
                        secs: 0,
                        files: vec![f],
                    })
                })
                .collect();
            let m = obj(root, "meta")?;
            Some(Page { more: num(m, "current_page") < num(m, "last_page"), hits, total: num(m, "total") as usize })
        }
    }
}

impl Hit {
    /// Minste utgave som fyller oppløsningen, ellers den største som finnes.
    pub fn pick(&self, res: Res) -> &FileOpt {
        let (w, h) = res.size();
        self.files.iter().find(|f| f.w * 100 >= w * 97 && f.h * 100 >= h * 80).or(self.files.last()).expect("aldri tom")
    }

    /// Det som vises før nedlasting: en lett utgave av videoen, eller selve bildet.
    pub fn peek(&self) -> &FileOpt {
        self.files.iter().find(|f| f.w >= 900).unwrap_or(&self.files[0])
    }

    pub fn is_video(&self) -> bool {
        self.source == Source::Pixabay
    }

    /// Filnavn uten tegn Windows ikke liker.
    pub fn file_name(&self, f: &FileOpt) -> String {
        let ext = f.url.split(['?', '#']).next().and_then(|u| u.rsplit('.').next()).unwrap_or("").to_ascii_lowercase();
        let ext = match (self.source, ext.as_str()) {
            (Source::Pixabay, _) => "mp4",
            (_, "png") => "png",
            _ => "jpg",
        };
        let title: String = self.title.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
        let mut title = title.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(50).collect::<String>();
        if let Some(c) = title.chars().next() {
            title = c.to_uppercase().chain(title.chars().skip(1)).collect::<String>() + " ";
        }
        format!("{title}{} {}p.{ext}", self.id, f.h)
    }

    pub fn credit(&self) -> String {
        match self.source {
            Source::Pixabay if !self.author.is_empty() => t!("{} på Pixabay", "{} on Pixabay", self.author),
            Source::Pixabay => "Pixabay".into(),
            Source::Wallhaven => "Wallhaven".into(),
        }
    }
}

/// «4K», «1440p», «1080p» … etter det som faktisk lastes ned.
pub fn label(f: &FileOpt) -> String {
    match (f.w, f.h) {
        (w, h) if w >= 7600 || h >= 4200 => "8K".into(),
        (w, _) if w >= 4900 => "5K".into(),
        (w, h) if w >= 3800 || h >= 2100 => "4K".into(),
        (w, h) if w >= 2500 || h >= 1400 => "1440p".into(),
        (w, h) if w >= 1900 || h >= 1060 => "1080p".into(),
        (_, h) => format!("{h}p"),
    }
}

pub fn megabytes(b: u64) -> String {
    let m = b as f64 / 1e6;
    if m < 10.0 { crate::lang::decimal(format!("{m:.1} MB")) } else { format!("{m:.0} MB") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(source: Source, text: &str, res: Res) -> Query {
        Query { source, text: text.into(), res, newest: false, page: 1, norwegian: false }
    }

    // Fra Pixabays egen dokumentasjon, med «large» gjort om til 4K
    const PIX: &str = r#"{"total":42,"totalHits":142,"hits":[{"id":125,"pageURL":"https://pixabay.com/videos/id-125/","type":"film","tags":"flowers, yellow, blossom","duration":12,"videos":{
      "large":{"url":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_large.mp4","width":3840,"height":2160,"size":6615235,"thumbnail":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_large.jpg"},
      "medium":{"url":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_medium.mp4","width":1920,"height":1080,"size":3562083,"thumbnail":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_medium.jpg"},
      "small":{"url":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_small.mp4","width":1280,"height":720,"size":1030736,"thumbnail":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_small.jpg"},
      "tiny":{"url":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_tiny.mp4","width":960,"height":540,"size":426799,"thumbnail":"https://cdn.pixabay.com/video/2015/08/08/125-135736646_tiny.jpg"}},
      "views":4462,"user_id":1281706,"user":"Coverr-Free-Footage","userImageURL":""},
      {"id":126,"videos":{"large":{"url":"","width":0,"height":0,"size":0,"thumbnail":""},"medium":{"url":"https://evil.example/x.mp4","width":1920,"height":1080,"size":1,"thumbnail":"https://evil.example/x.jpg"}}}]}"#;
    // Ekte svar fra Wallhaven, kortet ned
    const WALL: &str = r##"{"data":[{"id":"yqvj5g","url":"https:\/\/wallhaven.cc\/w\/yqvj5g","purity":"sfw","category":"general","dimension_x":6144,"dimension_y":3456,"resolution":"6144x3456","file_size":16644736,"file_type":"image\/jpeg","colors":["#000000"],"path":"https:\/\/w.wallhaven.cc\/full\/yq\/wallhaven-yqvj5g.jpg","thumbs":{"large":"https:\/\/th.wallhaven.cc\/lg\/yq\/yqvj5g.jpg","original":"x","small":"y"}},
      {"id":"abc","purity":"nsfw","dimension_x":10,"dimension_y":10,"path":"https:\/\/w.wallhaven.cc\/a.jpg","thumbs":{"large":"https:\/\/th.wallhaven.cc\/a.jpg"}}],"meta":{"current_page":1,"last_page":20,"per_page":24,"total":471,"query":"forest","seed":null}}"##;

    #[test]
    fn reads_pixabay_and_picks_the_smallest_file_that_fits() {
        let p = parse(&q(Source::Pixabay, "x", Res::Hd), PIX).unwrap();
        assert_eq!((p.hits.len(), p.total, p.more), (1, 142, true));
        let h = &p.hits[0];
        assert_eq!((h.pick(Res::Hd).w, h.pick(Res::Qhd).w, h.pick(Res::Uhd).w), (1920, 3840, 3840));
        assert!(h.thumb.ends_with("_tiny.jpg"));
        assert_eq!(h.file_name(h.pick(Res::Hd)), "Flowers yellow blossom pixabay-125 1080p.mp4");
        assert_eq!(h.credit(), "Coverr-Free-Footage på Pixabay");
    }

    #[test]
    fn previews_use_the_light_version() {
        let p = parse(&q(Source::Pixabay, "x", Res::Uhd), PIX).unwrap();
        assert_eq!(p.hits[0].peek().w, 960);
    }

    #[test]
    fn reads_wallhaven_and_drops_everything_not_sfw() {
        let p = parse(&q(Source::Wallhaven, "forest", Res::Qhd), WALL).unwrap();
        assert_eq!((p.hits.len(), p.total, p.more), (1, 471, true));
        assert_eq!(label(p.hits[0].pick(Res::Hd)), "5K");
        assert_eq!(p.hits[0].file_name(&p.hits[0].files[0]), "wallhaven-yqvj5g 3456p.jpg");
    }

    #[test]
    fn addresses() {
        let u = q(Source::Pixabay, "blå himmel & hav", Res::Qhd).url_with_key("12-ab");
        assert!(u.starts_with("https://pixabay.com/api/videos/?q=bl%C3%A5+himmel+%26+hav&"));
        assert!(u.contains("min_width=2560&min_height=1440") && u.ends_with("&key=12-ab"));
        assert!(!q(Source::Pixabay, "x", Res::Hd).url().contains("key="));
        assert!(q(Source::Wallhaven, "", Res::Uhd).url().contains("atleast=3840x2160&order=desc&sorting=toplist"));
        assert_eq!(tidy("  Blå   HIMMEL "), "blå himmel");
    }

    #[test]
    fn only_trusts_the_sources() {
        assert!(trusted("https://cdn.pixabay.com/a.jpg") && trusted("https://wallhaven.cc/w/1"));
        for bad in ["http://pixabay.com/a", "https://pixabay.com.evil.no/a", "https://evilpixabay.com/a", "file:///c:/a", "https://evil.no/?pixabay.com"] {
            assert!(!trusted(bad), "{bad}");
        }
    }

    #[test]
    fn finds_the_key_in_whatever_was_copied() {
        let k = "12345678-0123456789abcdef012345678";
        assert_eq!(find_key(k).as_deref(), Some(k));
        assert_eq!(find_key(&format!("  Your API key: {k}\r\n")).as_deref(), Some(k));
        assert_eq!(find_key("key=12345678-0123456789abcdef012345678&q=x").as_deref(), Some(k));
        for bad in ["", "hemmelig passord", "12345678-0123", "2026-12-22", "a2345678-0123456789abcdef012345678"] {
            assert_eq!(find_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn broken_answers_are_not_a_crash() {
        for s in [Source::Pixabay, Source::Wallhaven] {
            for b in ["", "<html>", "{}", "[]", r#"{"hits":[1,null,{}],"data":[{}],"meta":{}}"#] {
                let _ = parse(&q(s, "", Res::Hd), b);
            }
        }
    }
}
