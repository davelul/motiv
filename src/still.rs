//! Stillbilder via Windows' egne kodeker (WIC). Brukes også til miniatyrer.

use windows::core::{Interface, Result, PCWSTR};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

#[derive(Clone)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    /// BGRA
    pub px: Vec<u8>,
}

/// Leser et bilde, nedskalert så det akkurat dekker `cover` hvis det er større.
pub fn load(path: &str, cover: (u32, u32)) -> Result<Pixels> {
    unsafe {
        let fac = factory()?;
        let p = crate::sys::wide(path);
        let dec = fac.CreateDecoderFromFilename(PCWSTR(p.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        pixels(&fac, &dec, cover)
    }
}

/// Som `load`, men fra minnet.
pub fn decode(data: &[u8], cover: (u32, u32)) -> Result<Pixels> {
    unsafe {
        let fac = factory()?;
        let s = fac.CreateStream()?;
        s.InitializeFromMemory(data)?;
        let dec = fac.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        pixels(&fac, &dec, cover)
    }
}

unsafe fn factory() -> Result<IWICImagingFactory> {
    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
}

unsafe fn pixels(fac: &IWICImagingFactory, dec: &IWICBitmapDecoder, cover: (u32, u32)) -> Result<Pixels> {
    let mut src: IWICBitmapSource = dec.GetFrame(0)?.cast()?;
    let (mut w, mut h) = (0, 0);
    src.GetSize(&mut w, &mut h)?;
    if w == 0 || h == 0 {
        return Err(windows::Win32::Foundation::E_FAIL.into());
    }
    let k = (cover.0 as f64 / w as f64).max(cover.1 as f64 / h as f64).min(1.0);
    let k = k.min(16384.0 / w.max(h) as f64);
    if k < 1.0 {
        w = ((w as f64 * k).round() as u32).max(1);
        h = ((h as f64 * k).round() as u32).max(1);
        let s = fac.CreateBitmapScaler()?;
        s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
        src = s.cast()?;
    }
    let conv = fac.CreateFormatConverter()?;
    conv.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
    let mut px = vec![0u8; w as usize * h as usize * 4];
    conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
    Ok(Pixels { w, h, px })
}
