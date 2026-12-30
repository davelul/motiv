//! Alle fargejusteringer slås sammen til én 3x4-matrise på CPU-en. Lysstyrke,
//! kontrast og metning koster derfor ingenting ekstra på skjermkortet.

use crate::config::Look;

pub type Mat = [[f32; 4]; 3];

pub const IDENTITY: Mat = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Yuv {
    Bt601,
    Bt709,
    Bt2020,
}

/// YUV (0..1-tekstur) til RGB.
pub fn yuv_to_rgb(space: Yuv, full_range: bool) -> Mat {
    let (kr, kb) = match space {
        Yuv::Bt601 => (0.299, 0.114),
        Yuv::Bt709 => (0.2126, 0.0722),
        Yuv::Bt2020 => (0.2627, 0.0593),
    };
    let kg = 1.0 - kr - kb;
    let (sy, sc, oy) = if full_range { (1.0, 1.0, 0.0) } else { (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0) };
    let oc = 128.0 / 255.0;
    let row = |u: f32, v: f32| {
        let (u, v) = (u * sc, v * sc);
        [sy, u, v, -sy * oy - (u + v) * oc]
    };
    [
        row(0.0, 2.0 * (1.0 - kr)),
        row(-2.0 * kb * (1.0 - kb) / kg, -2.0 * kr * (1.0 - kr) / kg),
        row(2.0 * (1.0 - kb), 0.0),
    ]
}

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut o = [[0.0; 4]; 3];
    for i in 0..3 {
        for j in 0..4 {
            o[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum::<f32>() + if j == 3 { a[i][3] } else { 0.0 };
        }
    }
    o
}

pub fn combine(base: &Mat, look: &Look) -> Mat {
    let (s, k) = (look.saturation, look.contrast * look.brightness);
    let lum = [0.2126, 0.7152, 0.0722];
    let off = 0.5 * (1.0 - look.contrast) * look.brightness;
    let mut m = [[0.0; 4]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = k * ((1.0 - s) * lum[j] + if i == j { s } else { 0.0 });
        }
        m[i][3] = off;
    }
    mul(&m, base)
}

pub fn apply(m: &Mat, v: [f32; 3]) -> [f32; 3] {
    let f = |r: &[f32; 4]| (r[0] * v[0] + r[1] * v[1] + r[2] * v[2] + r[3]).clamp(0.0, 1.0);
    [f(&m[0]), f(&m[1]), f(&m[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 0.01, "{a:?} != {b:?}");
        }
    }

    #[test]
    fn video_black_white_red() {
        let c = |y: f32, u: f32, v: f32| [y / 255.0, u / 255.0, v / 255.0];
        for s in [Yuv::Bt601, Yuv::Bt709, Yuv::Bt2020] {
            let m = yuv_to_rgb(s, false);
            near(apply(&m, c(16.0, 128.0, 128.0)), [0.0; 3]);
            near(apply(&m, c(235.0, 128.0, 128.0)), [1.0; 3]);
        }
        near(apply(&yuv_to_rgb(Yuv::Bt709, false), c(63.0, 102.0, 240.0)), [1.0, 0.0, 0.0]);
        near(apply(&yuv_to_rgb(Yuv::Bt601, false), c(81.0, 90.0, 240.0)), [1.0, 0.0, 0.0]);
    }

    #[test]
    fn neutral_look_changes_nothing() {
        let m = combine(&IDENTITY, &Look::default());
        near(apply(&m, [0.2, 0.5, 0.9]), [0.2, 0.5, 0.9]);
    }

    #[test]
    fn grayscale_and_brightness() {
        let l = Look { saturation: 0.0, brightness: 0.5, ..Look::default() };
        let o = apply(&combine(&IDENTITY, &l), [1.0, 0.0, 0.0]);
        near(o, [0.1063, 0.1063, 0.1063]);
    }
}
