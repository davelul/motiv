//! Været der brukeren bor: hvor vi får det fra, og hvordan en melding blir til
//! regn, snø og tåke på skjermen. Tolkningen er ren logikk.

use crate::catalog::encode;
use crate::t;
use std::collections::HashMap;
use tinyjson::JsonValue;

/// Siden vi krediterer og lenker til
pub const CREDIT: &str = "https://open-meteo.com/";

/// Det som skal vises: mengder fra 0 til 1, og vind fra -1 (mot venstre) til 1 (mot høyre).
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Air {
    pub rain: f32,
    pub snow: f32,
    pub fog: f32,
    pub wind: f32,
    pub storm: f32,
}

impl Air {
    pub fn calm(&self) -> bool {
        self.rain <= 0.0 && self.snow <= 0.0 && self.fog <= 0.0 && self.storm <= 0.0
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Now {
    pub code: u32,
    pub temp: f32,
    pub air: Air,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Place {
    pub name: String,
    pub lat: f32,
    pub lon: f32,
}

/// Værkode (WMO) og målinger til det vi tegner. `rain` i mm, `snow` i cm, `speed` i m/s,
/// `from` er retningen vinden kommer fra i grader.
pub fn air(code: u32, rain: f32, snow: f32, speed: f32, from: f32) -> Air {
    let mut a = Air::default();
    match code {
        45 | 48 => a.fog = 0.8,
        51 => a.rain = 0.18,
        53 => a.rain = 0.30,
        55 => a.rain = 0.42,
        56 => a.rain = 0.25,
        57 => a.rain = 0.42,
        61 => a.rain = 0.35,
        63 => a.rain = 0.60,
        65 => a.rain = 0.95,
        66 => a.rain = 0.40,
        67 => a.rain = 0.80,
        71 => a.snow = 0.30,
        73 => a.snow = 0.60,
        75 => a.snow = 1.0,
        77 => a.snow = 0.25,
        80 => a.rain = 0.40,
        81 => a.rain = 0.65,
        82 => a.rain = 1.0,
        85 => a.snow = 0.45,
        86 => a.snow = 0.95,
        95 => (a.rain, a.storm) = (0.75, 1.0),
        96..=99 => (a.rain, a.storm) = (0.95, 1.0),
        _ => {}
    }
    // Koden kjenner ikke sludd. Kommer det både regn og snø, deles mengden.
    let (wet, white) = (rain, snow / 0.7);
    if a.storm == 0.0 && rain > 0.0 && snow > 0.0 && a.rain + a.snow > 0.0 {
        let all = a.rain + a.snow;
        let part = (white / (wet + white)).clamp(0.0, 1.0);
        (a.rain, a.snow) = (all * (1.0 - part), all * part);
    }
    // Tett nedbør tar sikten.
    a.fog = a.fog.max((a.rain.max(a.snow) - 0.55).max(0.0) * 0.4);
    // Vi ser mot nord: vestavind blåser mot høyre. Vind rett mot oss gir litt skråstilling likevel.
    let across = -from.to_radians().sin();
    a.wind = (speed / 14.0).clamp(0.0, 1.0) * (0.35 + 0.65 * across.abs()) * if across < 0.0 { -1.0 } else { 1.0 };
    a
}

pub fn describe(code: u32) -> &'static str {
    match code {
        0 => t!("Klarvær", "Clear"),
        1 => t!("Lettskyet", "Mostly clear"),
        2 => t!("Delvis skyet", "Partly cloudy"),
        3 => t!("Overskyet", "Overcast"),
        45 | 48 => t!("Tåke", "Fog"),
        51 | 53 | 55 => t!("Yr", "Drizzle"),
        56 | 57 | 66 | 67 => t!("Underkjølt regn", "Freezing rain"),
        61 => t!("Lett regn", "Light rain"),
        63 => t!("Regn", "Rain"),
        65 => t!("Kraftig regn", "Heavy rain"),
        71 | 77 => t!("Lett snø", "Light snow"),
        73 => t!("Snø", "Snow"),
        75 => t!("Kraftig snøvær", "Heavy snow"),
        80 | 81 => t!("Regnbyger", "Rain showers"),
        82 => t!("Kraftige regnbyger", "Heavy rain showers"),
        85 | 86 => t!("Snøbyger", "Snow showers"),
        95..=99 => t!("Tordenvær", "Thunderstorm"),
        _ => t!("Ukjent vær", "Unknown weather"),
    }
}

impl Now {
    /// Legger til tåke og torden fra den andre meldingen, når det stemmer med den første:
    /// tåke bare når det er opphold, og torden bare når det alt er meldt regn.
    pub fn with(mut self, second: u32) -> Now {
        match (self.code, second) {
            (0..=3, 45 | 48) => {
                self.code = second;
                self.air.fog = 0.8;
            }
            (51..=67 | 80..=82, 95..=99) => {
                self.code = second;
                (self.air.rain, self.air.storm) = (self.air.rain.max(0.6), 1.0);
            }
            _ => {}
        }
        self
    }

    /// «Snø, −3°». Sludd har ingen egen kode, så den leses av det vi tegner.
    pub fn text(&self) -> String {
        let what = if self.air.rain > 0.0 && self.air.snow > 0.0 { t!("Sludd", "Sleet") } else { describe(self.code) };
        let n = self.temp.round() as i32;
        format!("{what}, {}{}°", if n < 0 { "\u{2212}" } else { "" }, n.abs())
    }
}

/// Tjenerne Motiv spør. (vær, stedsnavn)
fn hosts() -> (String, String) {
    #[cfg(feature = "selftest")]
    if let Ok(b) = std::env::var("MOTIV_API") {
        return (format!("{b}/meteo"), format!("{b}/geo"));
    }
    ("https://api.open-meteo.com".into(), "https://geocoding-api.open-meteo.com".into())
}

/// Stedet sendes med to desimaler, altså på omtrent en kilometer.
pub fn url(lat: f32, lon: f32) -> String {
    format!(
        "{}/v1/forecast?latitude={lat:.2}&longitude={lon:.2}&current=weather_code,temperature_2m,rain,showers,snowfall,wind_speed_10m,wind_direction_10m&wind_speed_unit=ms",
        hosts().0
    )
}

/// Norden får været fra Meteorologisk institutt, som verken melder tåke eller torden her.
/// Derfor spør vi også den tyske værtjenesten, bare om det.
pub fn second_url(lat: f32, lon: f32) -> String {
    format!("{}/v1/forecast?latitude={lat:.2}&longitude={lon:.2}&current=weather_code&models=dwd_icon_seamless", hosts().0)
}

/// Bare værkoden, fra svaret på `second_url`.
pub fn read_code(body: &str) -> Option<u32> {
    let v: JsonValue = body.parse().ok()?;
    let c: &Obj = v.get::<Obj>()?.get("current")?.get()?;
    c.get("weather_code")?.get::<f64>().filter(|n| (0.0..200.0).contains(*n)).map(|n| *n as u32)
}

pub fn places_url(name: &str) -> String {
    format!("{}/v1/search?name={}&count=5&language={}&format=json", hosts().1, encode(name), if crate::lang::english() { "en" } else { "no" })
}

type Obj = HashMap<String, JsonValue>;

pub fn read(body: &str) -> Option<Now> {
    let v: JsonValue = body.parse().ok()?;
    let c: &Obj = v.get::<Obj>()?.get("current")?.get()?;
    let num = |k: &str| c.get(k).and_then(|v| v.get::<f64>()).copied().filter(|n| n.is_finite()).map(|n| n as f32);
    let code = num("weather_code")?.clamp(0.0, 200.0) as u32;
    let or0 = |k| num(k).unwrap_or(0.0);
    Some(Now { code, temp: num("temperature_2m")?, air: air(code, or0("rain") + or0("showers"), or0("snowfall"), or0("wind_speed_10m"), or0("wind_direction_10m")) })
}

/// Steder med det navnet. Tom liste når det ikke finnes noen.
pub fn read_places(body: &str) -> Option<Vec<Place>> {
    let v: JsonValue = body.parse().ok()?;
    let root: &Obj = v.get()?;
    let Some(list) = root.get("results") else { return Some(Vec::new()) };
    let list: &Vec<JsonValue> = list.get()?;
    Some(
        list.iter()
            .filter_map(|p| {
                let p: &Obj = p.get()?;
                // Navnene havner i innstillingsfilen, så de må ikke ha linjeskift i seg.
                let text = |k: &str| p.get(k).and_then(|v| v.get::<String>()).map(|s| s.chars().filter(|c| !c.is_control()).take(80).collect::<String>()).filter(|s| !s.trim().is_empty());
                let num = |k: &str| p.get(k).and_then(|v| v.get::<f64>()).copied().filter(|n| n.is_finite()).map(|n| n as f32);
                let mut parts = vec![text("name")?];
                for k in ["admin1", "country"] {
                    if let Some(s) = text(k).filter(|s| !parts.contains(s)) {
                        parts.push(s);
                    }
                }
                Some(Place { name: parts.join(", "), lat: num("latitude")?.clamp(-90.0, 90.0), lon: num("longitude")?.clamp(-180.0, 180.0) })
            })
            .collect(),
    )
}

/// Lynet: 0 når det er mørkt. To myke blink etter hverandre, med lange, ujevne pauser.
/// Aldri flere enn to blink i sekundet, så det er trygt også for dem som tåler blinking dårlig.
pub fn flash(t: f64) -> f32 {
    const EVERY: f64 = 11.0;
    let round = (t / EVERY).floor();
    let chance = |k: f64| ((round * 12.9898 + k * 78.233).sin() * 43758.547).fract().abs();
    if chance(1.0) < 0.3 {
        return 0.0;
    }
    let at = t - round * EVERY - 0.5 - chance(2.0) * (EVERY - 3.0);
    let pulse = |x: f64, len: f64| if x < 0.0 { 0.0 } else { (x / 0.05).min(1.0) * (-x / len).exp() };
    let second = 0.55 + chance(3.0) * 0.3;
    (pulse(at, 0.16) + 0.6 * pulse(at - second, 0.30)).min(1.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_become_weather() {
        for c in [0, 1, 2, 3] {
            assert!(air(c, 0.0, 0.0, 9.0, 270.0).calm());
        }
        assert!(air(73, 0.0, 1.0, 2.0, 0.0).snow > 0.5);
        assert!(air(65, 6.0, 0.0, 2.0, 0.0).rain > air(61, 1.0, 0.0, 2.0, 0.0).rain);
        assert!(air(45, 0.0, 0.0, 0.0, 0.0).fog > 0.5);
        assert_eq!(air(95, 2.0, 0.0, 0.0, 0.0).storm, 1.0);
        // Alle kjente koder gir lovlige verdier
        for c in 0..120 {
            let a = air(c, 3.0, 2.0, 60.0, 123.0);
            for v in [a.rain, a.snow, a.fog, a.storm] {
                assert!((0.0..=1.0).contains(&v));
            }
            assert!(a.wind.abs() <= 1.0);
        }
    }

    #[test]
    fn sleet_is_shared_between_rain_and_snow() {
        let a = air(63, 1.0, 0.7, 0.0, 0.0);
        assert!((a.rain - 0.30).abs() < 0.01 && (a.snow - 0.30).abs() < 0.01);
    }

    #[test]
    fn west_wind_blows_to_the_right() {
        assert!(air(61, 1.0, 0.0, 14.0, 270.0).wind > 0.9);
        assert!(air(61, 1.0, 0.0, 14.0, 90.0).wind < -0.9);
        assert!(air(61, 1.0, 0.0, 14.0, 180.0).wind.abs() < 0.4);
        assert_eq!(air(61, 1.0, 0.0, 0.0, 270.0).wind, 0.0);
    }

    #[test]
    fn reads_the_forecast() {
        let n = read(r#"{"latitude":60.4,"current_units":{"time":"iso8601"},"current":{"time":"2026-12-22T17:00","interval":900,"weather_code":73,"temperature_2m":-3.4,"rain":0.00,"showers":0.00,"snowfall":0.35,"wind_speed_10m":5.1,"wind_direction_10m":271}}"#).unwrap();
        assert_eq!(n.code, 73);
        assert_eq!(n.text(), "Snø, −3°");
        assert!(n.air.snow > 0.5 && n.air.rain == 0.0 && n.air.wind > 0.3);
        assert!(read(r#"{"error":true,"reason":"nei"}"#).is_none());
        assert!(read("<html>").is_none());
        assert!(read(r#"{"current":{"weather_code":null,"temperature_2m":null}}"#).is_none());
    }

    #[test]
    fn fog_and_thunder_come_from_the_second_forecast() {
        let now = |code, rain| Now { code, temp: 4.0, air: air(code, rain, 0.0, 3.0, 270.0) };
        assert!(now(3, 0.0).with(45).air.fog > 0.5);
        assert_eq!(now(3, 0.0).with(45).code, 45);
        assert_eq!(now(63, 3.0).with(95).air.storm, 1.0);
        // Står det ikke til resten, gjelder den første.
        assert_eq!(now(63, 3.0).with(45), now(63, 3.0));
        assert_eq!(now(1, 0.0).with(95), now(1, 0.0));
        assert_eq!(now(3, 0.0).with(61), now(3, 0.0));
        assert_eq!(read_code(r#"{"current":{"time":"2026-12-22T18:00","interval":900,"weather_code":45}}"#), Some(45));
        assert_eq!(read_code(r#"{"current":{"weather_code":null}}"#), None);
        assert_eq!(read_code("<html>"), None);
    }

    #[test]
    fn reads_places() {
        let p = read_places(r#"{"results":[{"id":1,"name":"Bergen","latitude":60.39299,"longitude":5.32415,"country":"Norge","admin1":"Vestland"},{"name":"Oslo","latitude":59.9,"longitude":10.7,"country":"Norge","admin1":"Oslo"},{"name":"Uten\nland","latitude":1,"longitude":2},{"name":"Uten plass"}],"generationtime_ms":0.5}"#).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].name, "Bergen, Vestland, Norge");
        assert_eq!(p[1].name, "Oslo, Norge");
        assert_eq!(p[2].name, "Utenland");
        assert_eq!(read_places(r#"{"generationtime_ms":0.3}"#).unwrap().len(), 0);
        assert!(read_places("oi").is_none());
        assert!(url(60.39299, 5.32415).contains("latitude=60.39&longitude=5.32&"));
    }

    #[test]
    fn lightning_is_rare_and_never_flickers() {
        let v: Vec<f32> = (0..600_00).map(|i| flash(i as f64 / 100.0)).collect();
        let rises: Vec<usize> = (1..v.len()).filter(|&i| v[i] > 0.25 && v[i - 1] <= 0.25).collect();
        assert!((20..120).contains(&rises.len()), "{} blink på ti minutter", rises.len());
        for w in rises.windows(3) {
            assert!(w[2] - w[0] > 100, "tre blink innen ett sekund");
        }
        assert!(v.iter().filter(|x| **x > 0.02).count() < v.len() / 8);
    }
}
