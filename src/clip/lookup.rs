//! Kjenner igjen YouTube-lenker, og leser ut det yt-dlp forteller om videoen bak dem.

use crate::t;
use std::collections::HashMap;
use tinyjson::JsonValue;

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: String,
    /// Starttid fra lenken (`t=83`, `t=1m23s`)
    pub start: Option<f64>,
}

/// En strøm vi kan hente fra
#[derive(Clone, Debug)]
pub struct Stream {
    pub format: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Delt opp i mange små filer. Da må yt-dlp hente den.
    pub pieces: bool,
    pub w: u32,
    pub h: u32,
    pub fps: f64,
    pub codec: Codec,
    pub hdr: bool,
    /// Kilobit i sekundet
    pub rate: f64,
    /// Når adressen begynner å virke, i sekunder siden 1970. 0 når det ikke er sagt.
    pub opens: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Codec {
    Other,
    Av1,
    Vp9,
    H264,
}

#[derive(Clone, Debug)]
pub struct Info {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub secs: f64,
    pub streams: Vec<Stream>,
}

impl Stream {
    /// Det folk kaller oppløsningen: den korteste siden, også for stående video.
    pub fn quality(&self) -> u32 {
        self.w.min(self.h)
    }
}

/// Så mye av en video vises for klipping. Ti timer med peis trenger ingen hele av.
pub const LONGEST: f64 = 3600.0;
/// Så stor får forhåndsvisningen bli
const LIGHT: f64 = 60e6;

impl Info {
    /// Den delen av videoen som kan klippes, i sekunder.
    pub fn reach(&self) -> f64 {
        self.secs.min(LONGEST)
    }

    /// Kvalitetene som finnes, best først.
    pub fn qualities(&self) -> Vec<u32> {
        let mut q: Vec<u32> = self.streams.iter().map(|v| v.quality()).collect();
        q.sort_unstable_by(|a, b| b.cmp(a));
        q.dedup();
        q
    }

    /// Beste strøm med akkurat denne kvaliteten. Windows viser ikke HDR riktig på skrivebordet.
    pub fn pick(&self, q: u32) -> Option<&Stream> {
        let key = |v: &Stream| (!v.hdr, !v.pieces, v.fps.round() as i64, v.codec);
        self.streams.iter().filter(|v| v.quality() == q).max_by(|a, b| key(a).cmp(&key(b)).then(a.rate.total_cmp(&b.rate)))
    }

    /// Lett strøm til forhåndsvisningen. Helst H.264, som Windows alltid kan spille.
    pub fn preview(&self) -> Option<&Stream> {
        let plain = |v: &&Stream| v.codec == Codec::H264 && !v.pieces;
        let any = self.streams.iter().any(|v| plain(&v));
        let fits = |v: &Stream| v.quality() <= 720 && v.rate * 125.0 * self.reach() <= LIGHT;
        let all = || self.streams.iter().filter(|v| !any || plain(v));
        all().filter(|v| fits(v)).max_by_key(|v| v.quality()).or_else(|| all().min_by(|a, b| a.quality().cmp(&b.quality()).then(a.rate.total_cmp(&b.rate))))
    }
}

pub fn watch_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// Kjenner igjen YouTube-lenker i alle vanlige former.
pub fn parse_link(s: &str) -> Option<Link> {
    let s = s.trim();
    let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(&host);
    let path = path.split('#').next()?;
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let arg = |k: &str| query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('='));
    let mut seg = path.split('/');
    let id = match host {
        "youtu.be" => seg.next(),
        "youtube.com" | "youtube-nocookie.com" => match seg.next()? {
            "watch" => arg("v"),
            "shorts" | "live" | "embed" | "v" => seg.next(),
            _ => None,
        },
        _ => None,
    }?;
    let ok = id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| Link { id: id.into(), start: arg("t").or_else(|| arg("start")).and_then(link_time) })
}

fn link_time(s: &str) -> Option<f64> {
    if let Ok(n) = s.parse::<u32>() {
        return Some(n as f64);
    }
    let (mut t, mut n) = (0u64, 0u64);
    for c in s.chars() {
        match c {
            '0'..='9' => n = (n * 10 + c as u64 - 48).min(1 << 30),
            'h' => (t, n) = (t + n * 3600, 0),
            'm' => (t, n) = (t + n * 60, 0),
            's' => (t, n) = (t + n, 0),
            _ => return None,
        }
    }
    Some((t + n) as f64)
}

type Obj = HashMap<String, JsonValue>;

fn text(o: &Obj, k: &str) -> String {
    o.get(k).and_then(|v| v.get::<String>()).cloned().unwrap_or_default()
}

fn num(o: &Obj, k: &str) -> f64 {
    o.get(k).and_then(|v| v.get::<f64>()).copied().filter(|n| n.is_finite()).unwrap_or(0.0)
}

pub struct Problem {
    pub text: String,
    /// Kan skyldes at YouTube har endret noe siden denne utgaven av yt-dlp
    pub outdated: bool,
}

impl From<&str> for Problem {
    fn from(s: &str) -> Problem {
        Problem { text: s.into(), outdated: false }
    }
}

pub fn parse(json: &str) -> Result<Info, Problem> {
    let unreadable = || Problem { text: t!("Klarte ikke å lese videoen.", "Couldn't read the video.").into(), outdated: true };
    let v: JsonValue = json.trim().parse().map_err(|_| unreadable())?;
    let o = v.get::<Obj>().ok_or_else(unreadable)?;
    if matches!(text(o, "live_status").as_str(), "is_live" | "is_upcoming" | "post_live") {
        return Err(t!("Direktesendinger kan ikke klippes før de er ferdige.", "Live streams can't be clipped until they have ended.").into());
    }
    let secs = num(o, "duration");
    if secs <= 0.0 {
        return Err(t!("Videoen har ingen lengde, så den kan ikke klippes.", "The video has no length, so it can't be clipped.").into());
    }
    let mut streams = vec![];
    for f in o.get("formats").and_then(|f| f.get::<Vec<JsonValue>>()).into_iter().flatten().filter_map(|f| f.get::<Obj>()) {
        let (proto, codec, url) = (text(f, "protocol"), text(f, "vcodec"), text(f, "url"));
        let pieces = proto.starts_with("m3u8");
        let (w, h) = (num(f, "width") as u32, num(f, "height") as u32);
        let locked = f.get("has_drm").and_then(|v| v.get::<bool>()) == Some(&true);
        if !(pieces || proto == "https" || proto == "http") || codec.is_empty() || codec == "none" || w == 0 || h == 0 || url.is_empty() || locked {
            continue;
        }
        let headers = f.get("http_headers").and_then(|h| h.get::<Obj>()).into_iter().flatten();
        let range = text(f, "dynamic_range");
        streams.push(Stream {
            format: text(f, "format_id"),
            url,
            headers: headers.filter(|(k, _)| !k.eq_ignore_ascii_case("accept-encoding")).filter_map(|(k, v)| Some((k.clone(), v.get::<String>()?.clone()))).collect(),
            pieces,
            w,
            h,
            fps: Some(num(f, "fps")).filter(|f| *f > 0.0).unwrap_or(30.0),
            codec: match codec.as_str() {
                c if c.starts_with("avc1") => Codec::H264,
                c if c.starts_with("vp9") || c.starts_with("vp09") => Codec::Vp9,
                c if c.starts_with("av01") => Codec::Av1,
                _ => Codec::Other,
            },
            hdr: !range.is_empty() && range != "SDR",
            rate: num(f, "tbr"),
            opens: num(f, "available_at"),
        });
    }
    if streams.is_empty() {
        return Err(Problem { text: t!("YouTube ga ingen video akkurat nå. Prøv igjen om litt.", "YouTube gave no video right now. Try again in a while.").into(), outdated: true });
    }
    let channel = Some(text(o, "channel")).filter(|c| !c.is_empty()).unwrap_or_else(|| text(o, "uploader"));
    Ok(Info { id: text(o, "id"), title: text(o, "title"), channel, secs, streams })
}

/// Oversetter feilene folk faktisk møter.
pub fn explain(errors: &str) -> Problem {
    let line = errors.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("");
    let l = line.to_lowercase();
    let has = |xs: &[&str]| xs.iter().any(|x| l.contains(x));
    if has(&["private video"]) {
        t!("Videoen er privat.", "The video is private.").into()
    } else if has(&["confirm your age", "age-restricted", "inappropriate"]) {
        t!("Videoen har aldersgrense og krever innlogging. Det kan ikke Motiv.", "The video is age-restricted and needs a login. Motiv can't do that.").into()
    } else if has(&["members-only", "join this channel", "available to this channel's members"]) {
        t!("Videoen er bare for medlemmer av kanalen.", "The video is for channel members only.").into()
    } else if has(&["not a bot", "http error 429", "too many requests"]) {
        t!("YouTube vil ha bekreftet at du ikke er en robot. Vent litt og prøv igjen. Bruker du VPN, prøv uten.", "YouTube wants to confirm that you're not a robot. Wait a while and try again. If you use a VPN, try without it.").into()
    } else if has(&["in your country", "geo restrict", "not made this video available"]) {
        t!("Videoen er ikke tilgjengelig i landet ditt.", "The video isn't available in your country.").into()
    } else if has(&["drm"]) {
        t!("Videoen er kopibeskyttet.", "The video is copy-protected.").into()
    } else if has(&["premieres in", "live event will begin", "is not currently live"]) {
        t!("Videoen er ikke publisert ennå.", "The video isn't out yet.").into()
    } else if has(&["getaddrinfo", "failed to resolve", "timed out", "network is unreachable", "connection refused", "unable to connect", "unable to download api page"]) {
        t!("Får ikke kontakt med YouTube. Sjekk nettforbindelsen.", "Can't reach YouTube. Check your internet connection.").into()
    } else if has(&["video unavailable", "has been removed", "no longer available", "account associated"]) {
        t!("Videoen finnes ikke lenger.", "The video no longer exists.").into()
    } else {
        let raw: String = line.split("ERROR:").last().unwrap_or("").trim().chars().take(140).collect();
        Problem { text: format!("{} {raw}", t!("Klarte ikke å lese videoen.", "Couldn't read the video.")).trim().into(), outdated: true }
    }
}

/// Tittelen gjort om til et gyldig filnavn, med tidspunktene når det er et utklipp.
pub fn file_name(info: &Info, from: f64, to: f64) -> String {
    let clean: String = info.title.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c }).collect();
    let short: String = clean.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
    let mut s = short.trim_matches([' ', '.']).to_string();
    let stem = s.split('.').next().unwrap_or("").trim().to_uppercase();
    let numbered = stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit());
    if s.is_empty() || numbered || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
        s = format!("YouTube {}", info.id);
    }
    if from > 0.0 || to < info.secs - 0.5 {
        let t = |x: f64| clock(x.floor(), 0).replace(':', ".");
        s = format!("{s} ({}-{})", t(from), t(to));
    }
    s
}

/// 1:02:03,4 på formen språket bruker
pub fn clock(t: f64, decimals: usize) -> String {
    let k = 10f64.powi(decimals as i32);
    let n = (t.max(0.0) * k).round() as u64;
    let (s, rest) = (n / k as u64, n % k as u64);
    let mut o = if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) };
    if decimals > 0 {
        o += &format!("{}{rest:0decimals$}", if crate::lang::english() { '.' } else { ',' });
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        let id = "dQw4w9WgXcQ";
        for l in [
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
            "https://www.youtube.com/watch?list=PLx&v=dQw4w9WgXcQ&index=2",
            "youtube.com/watch?v=dQw4w9WgXcQ#x",
            "https://youtu.be/dQw4w9WgXcQ?si=abc",
            "https://m.youtube.com/shorts/dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "  https://www.youtube.com/live/dQw4w9WgXcQ?feature=share ",
        ] {
            assert_eq!(parse_link(l).map(|x| x.id).as_deref(), Some(id), "{l}");
        }
        for l in ["", "hei", "ocean waves", "https://evil.com/watch?v=dQw4w9WgXcQ", "https://youtube.com.evil.com/watch?v=dQw4w9WgXcQ",
                  "https://youtube.com/watch?v=--exec=calc", "https://www.youtube.com/@kanal", "https://youtu.be/kort"] {
            assert!(parse_link(l).is_none(), "{l}");
        }
        assert_eq!(parse_link("https://youtu.be/dQw4w9WgXcQ?t=83").unwrap().start, Some(83.0));
        assert_eq!(parse_link("https://youtu.be/dQw4w9WgXcQ?t=1m23s").unwrap().start, Some(83.0));
    }

    fn fmt(id: &str, codec: &str, w: u32, h: u32, fps: u32, rate: u32, more: &str) -> String {
        format!(r#"{{"format_id":"{id}","protocol":"https","vcodec":"{codec}","acodec":"none","width":{w},"height":{h},"fps":{fps},"tbr":{rate},"url":"https://x/{id}"{more}}}"#)
    }

    fn info(secs: u32) -> Info {
        let f = [
            fmt("sb0", "none", 160, 90, 1, 0, ""),
            fmt("160", "avc1.4d400c", 256, 144, 30, 100, ""),
            fmt("134", "avc1.4d401e", 640, 360, 30, 400, ""),
            fmt("136", "avc1.4d401f", 1280, 720, 30, 1500, r#","http_headers":{"User-Agent":"a","Accept-Encoding":"gzip"}"#),
            fmt("299", "avc1.64002a", 1920, 1080, 60, 5000, ""),
            fmt("313", "vp9", 3840, 2160, 60, 20000, ""),
            fmt("701", "av01.0.13M.10", 3840, 2160, 60, 25000, r#","dynamic_range":"HDR10""#),
        ];
        parse(&format!(r#"{{"id":"abc","title":"A/B: «test»?","channel":"K","duration":{secs},"formats":[{}]}}"#, f.join(","))).ok().unwrap()
    }

    #[test]
    fn picks_streams() {
        let i = info(120);
        assert_eq!(i.qualities(), [2160, 1080, 720, 360, 144]);
        assert_eq!(i.pick(2160).unwrap().format, "313");
        assert_eq!(i.preview().unwrap().format, "136");
        assert_eq!(i.preview().unwrap().headers, [("User-Agent".to_string(), "a".to_string())]);
        assert_eq!(info(1100).preview().unwrap().format, "134");
        // Ti timer: bare den første timen hentes, i lav kvalitet
        assert_eq!((info(36000).reach(), info(36000).preview().unwrap().format.as_str()), (3600.0, "160"));
    }

    #[test]
    fn names_and_clock() {
        let mut i = info(130);
        assert_eq!(file_name(&i, 0.0, 130.0), "A B «test»");
        assert_eq!(file_name(&i, 62.5, 100.0), "A B «test» (1.02-1.40)");
        i.title = "nul.txt".into();
        assert_eq!(file_name(&i, 0.0, 130.0), "YouTube abc");
        i.title = "å".repeat(500);
        assert!(file_name(&i, 0.0, 9.0).chars().count() < 100);
        assert_eq!((clock(32.84, 1), clock(3725.0, 0), clock(59.96, 1)), ("0:32,8".into(), "1:02:05".into(), "1:00,0".into()));
    }

    #[test]
    fn says_what_went_wrong() {
        assert!(explain("WARNING: x\nERROR: [youtube] abc: Private video. Sign in").text.contains("privat"));
        assert!(explain("ERROR: noe helt nytt").outdated);
        assert!(parse("").is_err());
        assert!(parse(r#"{"live_status":"is_live","duration":5}"#).is_err());
    }
}
