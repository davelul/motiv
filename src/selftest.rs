//! `Motiv.exe --flow mappe bredde høyde t bilde bilde ...` lager bildet ved tiden
//! t mellom hvert par og skriver det til mappe/ut_NNN.rgba.

use crate::color::IDENTITY;
use crate::flow::Flow;
use crate::gpu::{Constants, Gpu, Views};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM as RGBA;

pub fn run() {
    crate::sys::log_open();
    let r = if std::env::args().nth(1).as_deref() == Some("--scene") { scene() } else { go() };
    if let Err(e) = r {
        crate::log!("selvtest: {e}");
    }
}

/// `--scene mappe bredde høyde tid navn navn ...` tegner motiver til mappe/navn.bgra.
/// Skygget kildekode kan gis i SCENE_HLSL.
fn scene() -> windows::core::Result<()> {
    let a: Vec<String> = std::env::args().skip(2).collect();
    let (dir, w, h, t) = (&a[0], a[1].parse::<u32>().unwrap(), a[2].parse::<u32>().unwrap(), a[3].parse::<f64>().unwrap());
    let gpu = Gpu::new()?;
    let src = std::env::var("SCENE_HLSL").ok().and_then(|p| std::fs::read(p).ok()).unwrap_or(include_bytes!("scenes.hlsl").to_vec());
    for name in &a[4..] {
        let entry: &'static [u8] = Box::leak(format!("{name}\0").into_bytes().into_boxed_slice());
        let began = std::time::Instant::now();
        let s = match crate::scenes::Scene::compile(&gpu, &src, entry, "test.cache", w, h) {
            Ok(s) => s,
            Err(e) => {
                crate::log!("{name}: {e}");
                continue;
            }
        };
        let made = began.elapsed().as_millis();
        unsafe {
            let tex: ID3D11Texture2D = s.target().GetResource()?.cast()?;
            let (mut d, mut copy) = (D3D11_TEXTURE2D_DESC::default(), None);
            tex.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
            gpu.dev.CreateTexture2D(&d, None, Some(&mut copy))?;
            let copy = copy.unwrap();
            let read = || -> windows::core::Result<Vec<u8>> {
                gpu.ctx.CopyResource(&copy, &tex);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let rows = std::slice::from_raw_parts(m.pData as *const u8, m.RowPitch as usize * h as usize);
                let out = rows.chunks(m.RowPitch as usize).flat_map(|r| &r[..w as usize * 4]).copied().collect();
                gpu.ctx.Unmap(&copy, 0);
                Ok(out)
            };
            s.draw(&gpu, t);
            read()?;
            let began = std::time::Instant::now();
            for i in 0..5 {
                s.draw(&gpu, t + i as f64);
            }
            read()?;
            let each = began.elapsed().as_millis() / 5;
            s.draw(&gpu, t);
            std::fs::write(format!("{dir}/{name}.bgra"), read()?).unwrap();
            crate::log!("{name}: laget på {made} ms, tegnet på {each} ms");
        }
    }
    crate::log!("selvtest ferdig");
    Ok(())
}

fn go() -> windows::core::Result<()> {
    let a: Vec<String> = std::env::args().skip(2).collect();
    let (dir, w, h, t) = (&a[0], a[1].parse::<u32>().unwrap(), a[2].parse::<u32>().unwrap(), a[3].parse::<f32>().unwrap());
    let gpu = Gpu::new()?;
    let mut flow = Flow::new(&gpu, w, h)?;
    let target = gpu.texture_for(w, h, RGBA, None, D3D11_BIND_RENDER_TARGET)?;
    let (mut rtv, mut copy) = (None, None);
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe {
        gpu.dev.CreateRenderTargetView(&target, None, Some(&mut rtv))?;
        target.GetDesc(&mut d);
        (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
        gpu.dev.CreateTexture2D(&d, None, Some(&mut copy))?;
    }
    let (rtv, copy) = (rtv.unwrap(), copy.unwrap());
    let mut last: Option<Views> = None;
    for f in &a[4..] {
        let px = std::fs::read(format!("{dir}/{f}.rgba")).unwrap();
        let tex = gpu.texture(w, h, RGBA, Some((&px, w * 4)))?;
        let v = Views::Rgb(gpu.view(&tex, RGBA)?);
        flow.push(&gpu, &v);
        if let (Some(p), Some(b)) = (&last, flow.between(&v)) {
            let misfit = b.misfit;
            let c = Constants { uvm: [1.0, 0.0, 0.0, 1.0], uvo: [0.0, 0.0, t, 0.0], m: IDENTITY };
            gpu.draw(&rtv, false, [0.0, 0.0, w as f32, h as f32], p, Some(&b), &c, false);
            let score = unsafe {
                let r: ID3D11Texture2D = misfit.GetResource()?.cast()?;
                let mut d = D3D11_TEXTURE2D_DESC::default();
                r.GetDesc(&mut d);
                (d.Usage, d.BindFlags, d.CPUAccessFlags) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32);
                let mut c = None;
                gpu.dev.CreateTexture2D(&d, None, Some(&mut c))?;
                let c = c.unwrap();
                gpu.ctx.CopyResource(&c, &r);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.ctx.Map(&c, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let h = *(m.pData as *const u16) as u32;
                f32::from_bits(((h >> 10 & 31) + 112) << 23 | (h & 1023) << 13)
            };
            crate::log!("{dir} {f}: feil {score:.4}");
            unsafe {
                gpu.ctx.CopyResource(&copy, &target);
                let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                gpu.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                let rows = std::slice::from_raw_parts(m.pData as *const u8, m.RowPitch as usize * h as usize);
                let out: Vec<u8> = rows.chunks(m.RowPitch as usize).flat_map(|r| &r[..w as usize * 4]).copied().collect();
                gpu.ctx.Unmap(&copy, 0);
                std::fs::write(format!("{dir}/ut_{f}.rgba"), out).unwrap();
            }
        }
        last = Some(v);
    }
    crate::log!("selvtest ferdig");
    Ok(())
}
