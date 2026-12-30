//! De innebygde motivene: levende bakgrunner som skjermkortet tegner selv.
//! De ligger i biblioteket som vanlige bakgrunner, med adresser som `motiv:sea`.

use crate::gpu::{constants, pixel, shaders, vertex, Gpu, Views};
use crate::t;
use windows::core::Result;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM as BGRA;

pub const SRC: &[u8] = include_bytes!("scenes.hlsl");

pub struct Motif {
    pub path: &'static str,
    entry: &'static [u8],
    cache: &'static str,
    pub picture: &'static [u8],
}

macro_rules! motif {
    ($id:literal, $entry:literal) => {
        Motif {
            path: concat!("motiv:", $id),
            entry: concat!($entry, "\0").as_bytes(),
            cache: concat!("motiv-", $id, ".cache"),
            picture: include_bytes!(concat!("../assets/", $id, ".jpg")),
        }
    };
}

pub static ALL: [Motif; 7] =
    [motif!("frames", "frames"), motif!("sea", "sea"), motif!("forest", "forest"), motif!("rain", "rain"), motif!("cabin", "cabin"), motif!("embers", "embers"), motif!("aurora", "aurora")];

pub fn find(path: &str) -> Option<&'static Motif> {
    ALL.iter().find(|m| m.path == path)
}

pub fn is_scene(path: &str) -> bool {
    path.starts_with("motiv:")
}

/// Har motivet sitt eget vær? Da legger vi ikke mer oppå.
pub fn has_weather(path: &str) -> bool {
    path == "motiv:rain"
}

pub fn title(path: &str) -> Option<&'static str> {
    Some(match find(path)?.path {
        "motiv:sea" => t!("Kveldshav", "Evening sea"),
        "motiv:rain" => t!("Regn over byen", "Rain over the city"),
        "motiv:forest" => t!("Morgen i skogen", "Morning in the forest"),
        "motiv:cabin" => t!("Hytta", "The cabin"),
        "motiv:embers" => t!("Glør", "Embers"),
        "motiv:aurora" => t!("Nordlys", "Northern lights"),
        _ => t!("Rammer", "Frames"),
    })
}

#[repr(C)]
#[derive(Default)]
pub struct Uniforms {
    pub size: [f32; 2],
    pub t: f32,
    pub flash: f32,
    pub air: [f32; 4],
    pub drift: [f32; 4],
}

/// En flate vi kan tegne på og siden bruke som bilde.
pub fn surface(gpu: &Gpu, w: u32, h: u32) -> Result<(ID3D11RenderTargetView, Views)> {
    let tex = gpu.texture_for(w, h, BGRA, None, D3D11_BIND_FLAG(D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0))?;
    let mut rtv = None;
    unsafe { gpu.dev.CreateRenderTargetView(&tex, None, Some(&mut rtv))? };
    Ok((rtv.ok_or(windows::core::Error::from(E_FAIL))?, Views::Rgb(gpu.view(&tex, BGRA)?)))
}

/// Tegner én shader over hele flaten.
pub fn render(gpu: &Gpu, (vs, ps, cb): (&ID3D11VertexShader, &ID3D11PixelShader, &ID3D11Buffer), rtv: &ID3D11RenderTargetView, u: &Uniforms) {
    unsafe {
        let x = &gpu.ctx;
        x.UpdateSubresource(cb, 0, None, u as *const _ as _, 0, 0);
        x.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
        x.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: u.size[0], Height: u.size[1], MinDepth: 0.0, MaxDepth: 1.0 }]));
        x.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        x.VSSetShader(vs, None);
        x.PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
        x.PSSetShader(ps, None);
        x.Draw(3, 0);
        x.OMSetRenderTargets(None, None);
    }
}

/// Et motiv i bruk.
pub struct Scene {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    rtv: ID3D11RenderTargetView,
    views: Views,
    pub w: u32,
    pub h: u32,
    /// Bilder per sekund akkurat nå
    pub fps: u32,
}

/// Størrelsen motivet tegnes i: skjermens form, men aldri flere piksler enn 1920 × 1200 til sammen.
/// Uten skjermkort tegnes det mye grovere, for da er det prosessoren som gjør jobben.
pub fn size_for(canvas: (u32, u32), scale: f32, weak: bool) -> (u32, u32) {
    let (w, h) = (canvas.0.max(1) as f32, canvas.1.max(1) as f32);
    let most = if weak { 640.0 * 400.0 } else { 1920.0 * 1200.0 };
    let k = (most / (w * h) as f32).sqrt().min(1.0) * if scale > 0.0 { scale } else { 1.0 };
    (((w * k).round() as u32).max(16), ((h * k).round() as u32).max(16))
}

#[cfg(not(feature = "selftest"))]
fn test_air() -> [f32; 4] {
    [0.0; 4]
}

/// Selvtesten kan tegne været alene.
#[cfg(feature = "selftest")]
fn test_air() -> [f32; 4] {
    let v: Vec<f32> = std::env::var("AIR").unwrap_or_default().split(',').filter_map(|v| v.parse().ok()).collect();
    v.try_into().unwrap_or([0.0; 4])
}

impl Scene {
    pub fn open(gpu: &Gpu, m: &Motif, (w, h): (u32, u32)) -> Result<Scene> {
        Self::compile(gpu, SRC, m.entry, m.cache, w, h)
    }

    pub fn compile(gpu: &Gpu, src: &[u8], entry: &'static [u8], cache: &str, w: u32, h: u32) -> Result<Scene> {
        let code = shaders(cache, src, &[b"vs\0", entry])?;
        let (rtv, views) = surface(gpu, w, h)?;
        Ok(Scene {
            vs: vertex(&gpu.dev, &code[0])?,
            ps: pixel(&gpu.dev, &code[1])?,
            cb: constants(&gpu.dev, std::mem::size_of::<Uniforms>())?,
            rtv, views, w, h, fps: 30,
        })
    }

    /// Skjermen kan ha fått en annen form siden sist.
    pub fn fit(&mut self, gpu: &Gpu, (w, h): (u32, u32)) -> Result<()> {
        if (self.w, self.h) != (w, h) {
            (self.rtv, self.views) = surface(gpu, w, h)?;
            (self.w, self.h) = (w, h);
        }
        Ok(())
    }

    pub fn views(&self) -> Views {
        self.views.clone()
    }

    /// Tegner motivet slik det ser ut etter `seconds`.
    pub fn draw(&self, gpu: &Gpu, seconds: f64) {
        // Etter en drøy time begynner tiden på nytt, så tallene ikke mister nøyaktighet.
        let u = Uniforms { size: [self.w as f32, self.h as f32], t: (seconds % 4096.0) as f32, air: test_air(), ..Default::default() };
        render(gpu, (&self.vs, &self.ps, &self.cb), &self.rtv, &u);
    }

    #[cfg(feature = "selftest")]
    pub fn target(&self) -> &ID3D11RenderTargetView {
        &self.rtv
    }
}
