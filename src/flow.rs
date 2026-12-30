//! Finner bevegelsen mellom to bilder på skjermkortet, slik at vi kan tegne
//! bilder som ligger imellom. Regnes én gang per ekte bilde, i lav oppløsning.

use crate::gpu::{constants, pixel, shaders, vertex, Between, Gpu, Views};
use windows::core::Result;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Lengste side i bildet bevegelsen måles i.
const LONG_SIDE: u32 = 480;
/// Bevegelsen lagres i halv oppløsning av det igjen; den varierer lite fra piksel til piksel.
const FINEST: usize = 1;

struct Target {
    srv: ID3D11ShaderResourceView,
    rtv: ID3D11RenderTargetView,
    w: u32,
    h: u32,
}

impl Target {
    fn new(gpu: &Gpu, w: u32, h: u32, format: DXGI_FORMAT) -> Result<Target> {
        let bind = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
        let t = gpu.texture_for(w, h, format, None, bind)?;
        let srv = gpu.view(&t, format)?;
        let mut rtv = None;
        unsafe { gpu.dev.CreateRenderTargetView(&t, None, Some(&mut rtv))? };
        Ok(Target { srv, rtv: rtv.ok_or(E_FAIL)?, w, h })
    }

    fn px(&self) -> [f32; 2] {
        [1.0 / self.w as f32, 1.0 / self.h as f32]
    }
}

pub struct Flow {
    vs: ID3D11VertexShader,
    luma_y: ID3D11PixelShader,
    luma_rgb: ID3D11PixelShader,
    level: ID3D11PixelShader,
    flow: ID3D11PixelShader,
    relax: ID3D11PixelShader,
    total: ID3D11PixelShader,
    mid: [ID3D11PixelShader; 2],
    cb: ID3D11Buffer,
    luma: Target,
    old: Vec<Target>,
    new: Vec<Target>,
    raw: Vec<Target>,
    fine: Vec<Target>,
    misfit: Target,
    frames: u32,
}

impl Flow {
    pub fn new(gpu: &Gpu, w: u32, h: u32) -> Result<Flow> {
        #[allow(unused_mut)]
        let mut src = include_bytes!("flow.hlsl").to_vec();
        #[allow(unused_mut)]
        let mut long = LONG_SIDE;
        #[cfg(feature = "selftest")]
        {
            if let Ok(p) = std::env::var("FLOW_HLSL") {
                src = std::fs::read(p).unwrap();
            }
            long = std::env::var("FLOW_LONG").ok().and_then(|v| v.parse().ok()).unwrap_or(long);
        }
        let code = shaders("flow.cache", &src, &[b"vs\0", b"luma_y\0", b"luma_rgb\0", b"level\0", b"flow\0", b"relax\0", b"total\0"])?;
        let mid = [&include_bytes!("shader.hlsl")[..], include_bytes!("between.hlsl")].concat();
        let mid = shaders("between.cache", &mid, &[b"mid_yuv\0", b"mid_rgb\0"])?;
        let k = (long as f32 / w.max(h) as f32).min(1.0);
        let (mut lw, mut lh) = (((w as f32 * k) as u32).max(8), ((h as f32 * k) as u32).max(8));
        const F4: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let luma = Target::new(gpu, lw, lh, DXGI_FORMAT_R16_FLOAT)?;
        let (mut old, mut new, mut raw, mut fine) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        loop {
            for v in [&mut old, &mut new] {
                v.push(Target::new(gpu, lw, lh, F4)?);
            }
            // Det fineste nivået brukes bare til å måle i, ikke til å lagre flyt.
            for v in [&mut raw, &mut fine] {
                v.push(Target::new(gpu, lw, lh, F4)?);
            }
            if lw.min(lh) < 14 || old.len() == 7 {
                break;
            }
            (lw, lh) = (lw.div_ceil(2), lh.div_ceil(2));
        }
        Ok(Flow {
            vs: vertex(&gpu.dev, &code[0])?,
            luma_y: pixel(&gpu.dev, &code[1])?,
            luma_rgb: pixel(&gpu.dev, &code[2])?,
            level: pixel(&gpu.dev, &code[3])?,
            flow: pixel(&gpu.dev, &code[4])?,
            relax: pixel(&gpu.dev, &code[5])?,
            total: pixel(&gpu.dev, &code[6])?,
            mid: [pixel(&gpu.dev, &mid[0])?, pixel(&gpu.dev, &mid[1])?],
            cb: constants(&gpu.dev, 32)?,
            luma, old, new, raw, fine,
            misfit: Target::new(gpu, 1, 1, DXGI_FORMAT_R16_FLOAT)?,
            frames: 0,
        })
    }

    fn pass(&self, gpu: &Gpu, to: &Target, ps: &ID3D11PixelShader, from: [Option<&Target>; 3], c: [f32; 8]) {
        self.pass_srv(gpu, to, ps, from.map(|t| t.map(|t| t.srv.clone())), c);
    }

    fn pass_srv(&self, gpu: &Gpu, to: &Target, ps: &ID3D11PixelShader, from: [Option<ID3D11ShaderResourceView>; 3], c: [f32; 8]) {
        unsafe {
            let x = &gpu.ctx;
            // Først slippe det som var i bruk: forrige mål er ofte neste kilde.
            x.PSSetShaderResources(0, Some(&[None, None, None]));
            x.OMSetRenderTargets(Some(&[Some(to.rtv.clone())]), None);
            x.UpdateSubresource(&self.cb, 0, None, c.as_ptr() as _, 0, 0);
            x.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: to.w as f32, Height: to.h as f32, MaxDepth: 1.0, ..Default::default() }]));
            x.PSSetShader(ps, None);
            x.PSSetShaderResources(0, Some(&from));
            x.Draw(3, 0);
        }
    }

    /// Tar imot neste ekte bilde. Fra og med det andre finnes det en bevegelse.
    pub fn push(&mut self, gpu: &Gpu, v: &Views) {
        std::mem::swap(&mut self.old, &mut self.new);
        unsafe {
            let x = &gpu.ctx;
            x.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            x.VSSetShader(&self.vs, None);
            x.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            x.PSSetSamplers(0, Some(&[Some(gpu.linear.clone())]));
        }
        let c = |a: [f32; 2], b: [f32; 2], o: f32| [a[0], a[1], b[0], b[1], o, 0.0, 0.0, 0.0];
        let (ps, srv) = match v {
            Views::Rgb(a) => (&self.luma_rgb, a),
            Views::Yuv(a, _) => (&self.luma_y, a),
        };
        self.pass_srv(gpu, &self.luma, ps, [Some(srv.clone()), None, None], c(self.luma.px(), [0.0; 2], 0.0));
        for (i, l) in self.new.iter().enumerate() {
            let from = if i == 0 { &self.luma } else { &self.new[i - 1] };
            self.pass(gpu, l, &self.level, [Some(from), None, None], c(l.px(), [0.0; 2], (i > 0) as u32 as f32));
        }
        self.frames += 1;
        if self.frames > 1 {
            let top = self.new.len() - 1;
            for i in (FINEST.min(top)..=top).rev() {
                let above = (i < top).then(|| &self.fine[i + 1]);
                // Måler i ett hakk finere bilde enn flyten lagres i, der det finnes.
                let px = self.new[i].px();
                self.pass(gpu, &self.raw[i], &self.flow, [Some(&self.old[i]), Some(&self.new[i]), above], c(px, above.map_or(px, |a| a.px()), above.is_some() as u32 as f32));
                self.pass(gpu, &self.fine[i], &self.relax, [None, None, Some(&self.raw[i])], c(px, px, 0.0));
            }
            self.pass(gpu, &self.misfit, &self.total, [None, None, Some(&self.fine[FINEST.min(top)])], [0.0; 8]);
        }
        unsafe {
            gpu.ctx.PSSetShaderResources(0, Some(&[None, None, None]));
            gpu.ctx.OMSetRenderTargets(None, None);
        }
    }

    /// Det som trengs for å tegne på vei mot `next`, når det finnes to bilder å gå mellom.
    pub fn between<'a>(&'a self, next: &'a Views) -> Option<Between<'a>> {
        let motion = &self.fine[FINEST.min(self.fine.len() - 1)].srv;
        (self.frames > 1).then_some(Between { next, motion, misfit: &self.misfit.srv, ps: &self.mid })
    }
}
