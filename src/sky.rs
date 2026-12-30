//! Været som et lag oppå bakgrunnen. Har sin egen klokke, så snøen faller jevnt
//! også over et stillbilde, og står stille når skjermen er på pause.

use crate::gpu::{constants, pixel, shaders, vertex, Gpu, Views};
use crate::log;
use crate::scenes::{render, size_for, surface, Uniforms, SRC};
use crate::weather::{flash, Air};
use std::time::Instant;
use windows::core::Result;
use windows::Win32::Graphics::Direct3D11::*;

struct Tools {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
}

/// Skjermer med samme form deler flate.
struct Face {
    size: (u32, u32),
    rtv: ID3D11RenderTargetView,
    view: ID3D11ShaderResourceView,
    drawn: Option<f64>,
}

#[derive(Default)]
pub struct Sky {
    want: Air,
    now: Air,
    t: f64,
    drift: f64,
    at: Option<Instant>,
    tools: Option<Tools>,
    faces: Vec<Face>,
    failed: bool,
}

const LEAST: f32 = 0.004;

impl Sky {
    pub fn aim(&mut self, a: Air) {
        self.want = a;
    }

    /// Er det noe å tegne, eller noe på vei inn eller ut?
    pub fn on(&self) -> bool {
        let some = |a: &Air| a.rain > LEAST || a.snow > LEAST || a.fog > LEAST || a.storm > LEAST;
        !self.failed && (some(&self.want) || some(&self.now))
    }

    /// Flytter klokken fram til nå. Etter en pause fortsetter den der den slapp.
    pub fn step(&mut self) {
        let now = Instant::now();
        let dt = self.at.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64()).min(0.1);
        self.at = Some(now);
        self.t += dt;
        // Været skifter gradvis, over noen sekunder.
        let k = 1.0 - (-dt / 1.3).exp() as f32;
        let near = |a: &mut f32, b: f32| {
            // Litt jevn fart i tillegg, ellers henger de siste fnuggene igjen lenge.
            let step = (b - *a) * k;
            *a += step + ((b - *a) - step).clamp(-0.1 * dt as f32, 0.1 * dt as f32);
            if (*a - b).abs() < LEAST {
                *a = b;
            }
        };
        near(&mut self.now.rain, self.want.rain);
        near(&mut self.now.snow, self.want.snow);
        near(&mut self.now.fog, self.want.fog);
        near(&mut self.now.storm, self.want.storm);
        // Vinden får stå mens det klarner opp, ellers retter regnet seg opp idet det forsvinner.
        if !self.want.calm() {
            near(&mut self.now.wind, self.want.wind);
        }
        self.drift += dt * self.now.wind as f64;
        if self.t > 4096.0 {
            (self.t, self.drift) = (0.0, 0.0);
        }
    }

    /// Glemmer alt på skjermkortet.
    pub fn release(&mut self) {
        (self.tools, self.at) = (None, None);
        self.faces.clear();
        self.failed = false;
    }

    /// Laget slik det ser ut akkurat nå, for en flate på `w` × `h`.
    pub fn layer(&mut self, gpu: &Gpu, (w, h): (u32, u32), scale: f32) -> Option<ID3D11ShaderResourceView> {
        if !self.on() {
            return None;
        }
        match self.draw(gpu, size_for((w, h), scale, gpu.weak)) {
            Ok(v) => Some(v),
            Err(e) => {
                log!("kan ikke tegne været her: {e}");
                self.failed = true;
                None
            }
        }
    }

    fn draw(&mut self, gpu: &Gpu, size: (u32, u32)) -> Result<ID3D11ShaderResourceView> {
        if self.tools.is_none() {
            let code = shaders("motiv-sky.cache", SRC, &[b"vs\0", b"sky\0"])?;
            self.tools = Some(Tools { vs: vertex(&gpu.dev, &code[0])?, ps: pixel(&gpu.dev, &code[1])?, cb: constants(&gpu.dev, std::mem::size_of::<Uniforms>())? });
        }
        let at = match self.faces.iter().position(|f| f.size == size) {
            Some(i) => i,
            None => {
                // Flere enn så mange ulike skjermer på én gang er det neppe; da er de eldste utdaterte.
                if self.faces.len() > 5 {
                    self.faces.remove(0);
                }
                let (rtv, v) = surface(gpu, size.0, size.1)?;
                let Views::Rgb(view) = v else { unreachable!() };
                self.faces.push(Face { size, rtv, view, drawn: None });
                self.faces.len() - 1
            }
        };
        let (t, a, k) = (self.t, self.now, self.tools.as_ref().unwrap());
        let f = &mut self.faces[at];
        // Tegnet for en annen skjerm for et øyeblikk siden? Da er det godt nok.
        if f.drawn.is_none_or(|d| (t - d).abs() > 0.006) {
            let u = Uniforms { size: [size.0 as f32, size.1 as f32], t: t as f32, flash: a.storm * flash(t), air: [a.rain, a.snow, a.fog, a.wind], drift: [self.drift as f32, 0.0, 0.0, 0.0] };
            render(gpu, (&k.vs, &k.ps, &k.cb), &f.rtv, &u);
            f.drawn = Some(t);
        }
        Ok(f.view.clone())
    }
}
