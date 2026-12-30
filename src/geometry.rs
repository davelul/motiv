//! Ren geometri: hvor mye av en skjerm som er dekket, når den skal pauses,
//! og hvordan et bilde legges ut på en skjerm.

use crate::config::{Fit, Look, PauseMode};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub l: i32,
    pub t: i32,
    pub r: i32,
    pub b: i32,
}

impl Rect {
    pub const fn new(l: i32, t: i32, r: i32, b: i32) -> Self {
        Rect { l, t, r, b }
    }
    pub fn w(&self) -> i32 {
        self.r - self.l
    }
    pub fn h(&self) -> i32 {
        self.b - self.t
    }
    pub fn area(&self) -> i64 {
        self.w().max(0) as i64 * self.h().max(0) as i64
    }
    pub fn clip(&self, o: &Rect) -> Option<Rect> {
        let r = Rect::new(self.l.max(o.l), self.t.max(o.t), self.r.min(o.r), self.b.min(o.b));
        (r.w() > 0 && r.h() > 0).then_some(r)
    }
    pub fn union(&self, o: &Rect) -> Rect {
        Rect::new(self.l.min(o.l), self.t.min(o.t), self.r.max(o.r), self.b.max(o.b))
    }
}

/// Et vanlig programvindu som ligger over skrivebordet.
#[derive(Clone, Copy, Debug)]
pub struct Win {
    pub rect: Rect,
    pub focused: bool,
}

/// Andel (0..=1) av `area` som er dekket av minst ett vindu.
pub fn covered(area: &Rect, wins: &[Win]) -> f64 {
    let clipped: Vec<Rect> = wins.iter().filter_map(|w| w.rect.clip(area)).collect();
    if clipped.is_empty() || area.area() == 0 {
        return 0.0;
    }
    if clipped.iter().any(|r| r == area) {
        return 1.0;
    }
    let mut xs: Vec<i32> = clipped.iter().flat_map(|r| [r.l, r.r]).collect();
    xs.sort_unstable();
    xs.dedup();
    let mut sum = 0i64;
    let mut spans: Vec<(i32, i32)> = Vec::with_capacity(clipped.len());
    for x in xs.windows(2) {
        spans.clear();
        spans.extend(clipped.iter().filter(|r| r.l <= x[0] && r.r >= x[1]).map(|r| (r.t, r.b)));
        spans.sort_unstable();
        let (mut len, mut end) = (0i64, i32::MIN);
        for &(t, b) in &spans {
            let t = t.max(end);
            if b > t {
                len += (b - t) as i64;
                end = b;
            }
        }
        sum += len * (x[1] - x[0]) as i64;
    }
    sum as f64 / area.area() as f64
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    Playing,
    Manual,
    Focus,
    Covered,
    Fullscreen,
    Battery,
    Away,
    Saver,
}

/// Skal én skjerm pauses? `full` er hele skjermen, `work` er uten oppgavelinjen.
pub fn decide(mode: PauseMode, cover_pct: u32, full: &Rect, work: &Rect, wins: &[Win]) -> Why {
    let is_full = wins.iter().any(|w| w.rect.clip(full).is_some_and(|r| r == *full));
    if mode == PauseMode::Never {
        return Why::Playing;
    }
    if is_full {
        return Why::Fullscreen;
    }
    if mode == PauseMode::Fullscreen {
        return Why::Playing;
    }
    // Avrundingsmargin: maksimerte vinduer kan mangle en piksel langs kanten.
    if covered(work, wins) * 100.0 + 0.5 >= cover_pct as f64 {
        return Why::Covered;
    }
    if mode == PauseMode::Focus {
        // Vinduet «tilhører» skjermen der størstedelen av det ligger.
        let here = wins.iter().any(|w| {
            w.focused && w.rect.clip(full).is_some_and(|r| r.area() * 2 >= w.rect.area())
        });
        if here {
            return Why::Focus;
        }
    }
    Why::Playing
}

/// Hvor bildet havner på en skjerm.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    /// x, y, bredde, høyde i skjermpiksler
    pub view: [f32; 4],
    /// u0, v0, u1, v1
    pub uv: [f32; 4],
    /// Skjermpiksler per kildepiksel (minste akse)
    pub magnify: f32,
}

/// `canvas` er flaten bildet fordeles over, `out` er skjermens del av den.
pub fn place(look: &Look, src: (u32, u32), canvas: &Rect, out: &Rect) -> Option<Placement> {
    let (sw, sh) = (src.0 as f32, src.1 as f32);
    let (cw, ch) = (canvas.w() as f32, canvas.h() as f32);
    if sw < 1.0 || sh < 1.0 || cw < 1.0 || ch < 1.0 {
        return None;
    }
    let (rx, ry) = (cw / sw, ch / sh);
    let (kx, ky) = match look.fit {
        Fit::Fill => (rx.max(ry), rx.max(ry)),
        Fit::Contain => (rx.min(ry), rx.min(ry)),
        Fit::Stretch => (rx, ry),
        Fit::Original => (1.0, 1.0),
    };
    let (kx, ky) = (kx * look.zoom, ky * look.zoom);
    let (dw, dh) = (sw * kx, sh * ky);
    // Bildets hjørne, relativt til denne skjermen
    let dx = (canvas.l - out.l) as f32 + (cw - dw) / 2.0;
    let dy = (canvas.t - out.t) as f32 + (ch - dh) / 2.0;
    let (x0, y0) = (dx.max(0.0), dy.max(0.0));
    let (x1, y1) = ((dx + dw).min(out.w() as f32), (dy + dh).min(out.h() as f32));
    if x1 - x0 < 0.5 || y1 - y0 < 0.5 {
        return None;
    }
    Some(Placement {
        view: [x0, y0, x1 - x0, y1 - y0],
        uv: [(x0 - dx) / dw, (y0 - dy) / dh, (x1 - dx) / dw, (y1 - dy) / dh],
        magnify: kx.min(ky),
    })
}

/// Hvor mye mindre vi kan tegne uten synlig tap: 1080p på en 4K-skjerm tegnes i
/// 1080p, og Windows skalerer opp til slutt.
pub fn render_scale(look: &Look, magnify: f32, user: f32) -> f32 {
    if look.crisp || look.fit == Fit::Original {
        return user;
    }
    (user * (1.0 / magnify).min(1.0)).clamp(0.05, 1.0)
}

/// Hvordan like skjermer skilles fra hverandre.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Side {
    Left,
    Right,
    Upper,
    Lower,
    /// Nummer fra venstre
    Number(usize),
}

/// Skjermer med eget navn får `None`. To like får sidene sine, flere like får nummer.
pub fn sides(names: &[&str], full: &[Rect]) -> Vec<Option<Side>> {
    let same = |i: usize| names.iter().filter(|n| **n == names[i]).count() > 1;
    let mut order: Vec<usize> = (0..full.len()).collect();
    order.sort_by_key(|i| (full[*i].l, full[*i].t));
    (0..names.len())
        .map(|i| {
            if !same(i) {
                return None;
            }
            if names.len() != 2 {
                return Some(Side::Number(order.iter().position(|o| *o == i).unwrap_or(0) + 1));
            }
            let (a, b) = (full[i], full[1 - i]);
            let (dx, dy) = ((a.l + a.r) - (b.l + b.r), (a.t + a.b) - (b.t + b.b));
            Some(match (dx.abs() >= dy.abs(), dx < 0, dy < 0) {
                (true, true, _) => Side::Left,
                (true, false, _) => Side::Right,
                (_, _, true) => Side::Upper,
                _ => Side::Lower,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Rect = Rect::new(0, 0, 1920, 1080);
    const A_WORK: Rect = Rect::new(0, 0, 1920, 1032);
    const B: Rect = Rect::new(1920, -200, 4480, 1240);
    const B_WORK: Rect = Rect::new(1920, -200, 4480, 1192);

    fn win(l: i32, t: i32, r: i32, b: i32, focused: bool) -> Win {
        Win { rect: Rect::new(l, t, r, b), focused }
    }

    #[test]
    fn overlap_counts_once() {
        let a = Rect::new(0, 0, 100, 100);
        let w = [win(0, 0, 50, 100, false), win(25, 0, 75, 100, false), win(-50, 50, 200, 60, false)];
        assert!((covered(&a, &w) - 0.775).abs() < 1e-9);
        assert_eq!(covered(&a, &[]), 0.0);
        assert_eq!(covered(&a, &[win(200, 200, 300, 300, false)]), 0.0);
    }

    #[test]
    fn two_monitors_are_independent() {
        // Maksimert vindu på A, ledig skrivebord på B
        let w = [win(-8, -8, 1928, 1040, true)];
        assert_eq!(decide(PauseMode::Focus, 95, &A, &A_WORK, &w), Why::Covered);
        assert_eq!(decide(PauseMode::Focus, 95, &B, &B_WORK, &w), Why::Playing);
    }

    #[test]
    fn small_focused_window_pauses_only_its_monitor() {
        let w = [win(100, 100, 700, 500, true)];
        assert_eq!(decide(PauseMode::Focus, 95, &A, &A_WORK, &w), Why::Focus);
        assert_eq!(decide(PauseMode::Focus, 95, &B, &B_WORK, &w), Why::Playing);
        assert_eq!(decide(PauseMode::Covered, 95, &A, &A_WORK, &w), Why::Playing);
        let unfocused = [win(100, 100, 700, 500, false)];
        assert_eq!(decide(PauseMode::Focus, 95, &A, &A_WORK, &unfocused), Why::Playing);
    }

    #[test]
    fn hidden_desktop_pauses_even_without_focus() {
        let w = [win(0, 0, 960, 1032, false), win(960, 0, 1920, 1032, false), win(2000, 0, 2400, 400, true)];
        assert_eq!(decide(PauseMode::Focus, 95, &A, &A_WORK, &w), Why::Covered);
        assert_eq!(decide(PauseMode::Focus, 95, &B, &B_WORK, &w), Why::Focus);
    }

    #[test]
    fn fullscreen_and_never() {
        let game = [win(0, 0, 1920, 1080, true)];
        assert_eq!(decide(PauseMode::Fullscreen, 95, &A, &A_WORK, &game), Why::Fullscreen);
        assert_eq!(decide(PauseMode::Never, 95, &A, &A_WORK, &game), Why::Playing);
        let max = [win(-8, -8, 1928, 1040, true)];
        assert_eq!(decide(PauseMode::Fullscreen, 95, &A, &A_WORK, &max), Why::Playing);
    }

    #[test]
    fn fill_crops_and_contain_letterboxes() {
        let mut l = Look::default();
        let p = place(&l, (1000, 1000), &A, &A).unwrap();
        assert_eq!(p.view, [0.0, 0.0, 1920.0, 1080.0]);
        assert!((p.uv[1] - 0.21875).abs() < 1e-5 && (p.uv[3] - 0.78125).abs() < 1e-5);
        l.fit = Fit::Contain;
        let p = place(&l, (1000, 1000), &A, &A).unwrap();
        assert_eq!(p.view, [420.0, 0.0, 1080.0, 1080.0]);
        assert_eq!(p.uv, [0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn span_splits_image_between_monitors() {
        let canvas = Rect::new(0, 0, 2000, 500);
        let l = Look { fit: Fit::Stretch, ..Look::default() };
        let left = place(&l, (400, 100), &canvas, &Rect::new(0, 0, 1000, 500)).unwrap();
        let right = place(&l, (400, 100), &canvas, &Rect::new(1000, 0, 2000, 500)).unwrap();
        assert_eq!(left.uv, [0.0, 0.0, 0.5, 1.0]);
        assert_eq!(right.uv, [0.5, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn renders_no_more_pixels_than_the_source_has() {
        let l = Look::default();
        let uhd = Rect::new(0, 0, 3840, 2160);
        let p = place(&l, (1920, 1080), &uhd, &uhd).unwrap();
        assert_eq!(render_scale(&l, p.magnify, 1.0), 0.5);
        let p = place(&l, (3840, 2160), &A, &A).unwrap();
        assert_eq!(render_scale(&l, p.magnify, 1.0), 1.0);
    }

    #[test]
    fn equal_screens_are_told_apart() {
        let (l, r, up) = (Rect::new(0, 0, 3840, 2160), Rect::new(3840, 200, 7680, 2360), Rect::new(100, -2160, 3940, 0));
        assert_eq!(sides(&["A", "A"], &[r, l]), [Some(Side::Right), Some(Side::Left)]);
        assert_eq!(sides(&["A", "A"], &[l, up]), [Some(Side::Lower), Some(Side::Upper)]);
        assert_eq!(sides(&["A", "B"], &[l, r]), [None, None]);
        assert_eq!(sides(&["A", "B", "A"], &[r, up, l]), [Some(Side::Number(3)), None, Some(Side::Number(1))]);
    }
}
