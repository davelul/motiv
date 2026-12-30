//! Video via Media Foundation. Dekodingen skjer på skjermkortets videodel når
//! den kan, og bildet forlater da aldri skjermkortet.

use crate::t;
use crate::color::{yuv_to_rgb, Mat, Yuv};
use crate::gpu::{Gpu, Views};
use crate::log;
use crate::sys::{proc, wide};
use std::ffi::c_void;
use windows::core::{Interface, Result, HRESULT, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

pub enum Step {
    /// Et nytt bilde er klart. Verdien er tidspunktet (100 ns) det skal vises.
    Frame(i64),
    /// Det kommer ikke flere bilder.
    Static,
    /// Slutten på videoen er nådd, og den skal ikke begynne på nytt av seg selv.
    End,
}

const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

/// Funksjonene hentes først når noen faktisk spiller en video.
struct Mf {
    attributes: unsafe extern "system" fn(*mut *mut c_void, u32) -> HRESULT,
    media_type: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    manager: unsafe extern "system" fn(*mut u32, *mut *mut c_void) -> HRESULT,
    reader: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT,
}

fn mf() -> Result<&'static Mf> {
    static MF: std::sync::OnceLock<Result<Mf>> = std::sync::OnceLock::new();
    MF.get_or_init(|| unsafe {
        type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
        let start: Startup = proc("mfplat.dll", b"MFStartup\0")?;
        start(MF_VERSION, MFSTARTUP_LITE).ok()?;
        Ok(Mf {
            attributes: proc("mfplat.dll", b"MFCreateAttributes\0")?,
            media_type: proc("mfplat.dll", b"MFCreateMediaType\0")?,
            manager: proc("mfplat.dll", b"MFCreateDXGIDeviceManager\0")?,
            reader: proc("mfreadwrite.dll", b"MFCreateSourceReaderFromURL\0")?,
        })
    })
    .as_ref()
    .map_err(|e| e.clone())
}

unsafe fn made<T: Interface>(f: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Result<T> {
    let mut p = std::ptr::null_mut();
    f(&mut p).ok()?;
    if p.is_null() {
        return Err(E_FAIL.into());
    }
    Ok(T::from_raw(p))
}

enum Planes {
    None,
    /// Én NV12-tekstur, fylt direkte fra dekoderen
    Gpu { tex: ID3D11Texture2D, views: Views },
    /// To vanlige teksturer, fylt fra minnet
    Cpu { y: ID3D11Texture2D, uv: ID3D11Texture2D, views: Views },
}

pub struct Video {
    reader: IMFSourceReader,
    _manager: Option<IMFDXGIDeviceManager>,
    /// Synlig størrelse
    pub w: u32,
    pub h: u32,
    pub fps: f32,
    /// Sett når første bilde er lest: ligger bildene på skjermkortet?
    pub hw: Option<bool>,
    /// 0, 90, 180 eller 270 grader med klokken for å rette opp bildet
    pub rotation: u32,
    pub matrix: Mat,
    coded: (u32, u32),
    frame_dur: i64,
    loop_off: i64,
    end: i64,
    got_any: bool,
    /// Hvor lang filen sier at den er. 0 når den ikke vet det.
    pub length: i64,
    /// Si fra ved slutten i stedet for å begynne på nytt
    pub stop_at_end: bool,
    /// Tidspunktet i filen for bildet som ligger klart
    ts: i64,
    /// Tidspunktet til filens første bilde. Bare kjent når noen klipper i videoen.
    base: i64,
    /// Neste bilde er det første i en ny runde
    fresh: bool,
    /// To sett når vi også trenger forrige bilde
    planes: [Planes; 2],
    at: usize,
    double: bool,
}

unsafe fn size(a: &IMFMediaType, key: &windows::core::GUID) -> (u32, u32) {
    let v = a.GetUINT64(key).unwrap_or(0);
    ((v >> 32) as u32, v as u32)
}

/// Et heltall uten fortegn. Leses rett ut, så vi slipper å laste propsys.dll.
unsafe fn number(p: &PROPVARIANT) -> Option<u64> {
    const UNSIGNED: u16 = 21;
    let p = p as *const PROPVARIANT;
    (*(p as *const u16) == UNSIGNED).then(|| *(p as *const u64).add(1))
}

pub fn explain(e: &windows::core::Error) -> String {
    match e.code().0 as u32 {
        0x80070002 | 0x80070003 | 0xC00D001A => t!("Finner ikke filen", "Can't find the file").into(),
        0x80070005 => t!("Windows nekter tilgang til filen", "Windows won't allow access to the file").into(),
        0xC00D5212 | 0xC00D36B4 | 0xC00D36C4 | 0xC00D5211 | 0xC00D36B0 => t!("Windows mangler kodek for denne videoen", "Windows has no codec for this video").into(),
        0xC00D36B3 => t!("Filen har ikke noe videospor", "The file has no video track").into(),
        c => t!("Kan ikke spille av videoen (0x{c:08X})", "Can't play the video (0x{c:08X})",),
    }
}

impl Video {
    /// `start` er posisjonen i filen avspillingen skal fortsette fra.
    pub fn open(path: &str, gpu: Option<&Gpu>, start: i64) -> Result<Video> {
        let mf = mf()?;
        unsafe {
            let attrs: IMFAttributes = made(|p| (mf.attributes)(p, 4))?;
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let mut manager = None;
            if let Some(g) = gpu {
                let mut token = 0;
                let m: IMFDXGIDeviceManager = made(|p| (mf.manager)(&mut token, p))?;
                m.ResetDevice(&g.dev, token)?;
                attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &m)?;
                manager = Some(m);
            }
            let url = wide(path);
            let reader: IMFSourceReader = made(|p| (mf.reader)(PCWSTR(url.as_ptr()), attrs.as_raw(), p))?;
            // Kun bildet: lyd og undertekster dekodes aldri.
            reader.SetStreamSelection(ALL, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            let t: IMFMediaType = made(|p| (mf.media_type)(p))?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            reader.SetCurrentMediaType(VIDEO, None, &t)?;

            let (n, d) = size(&native, &MF_MT_FRAME_RATE);
            let fps = if n > 0 && d > 0 { (n as f32 / d as f32).clamp(1.0, 1000.0) } else { 30.0 };
            let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0) % 360;
            let mut v = Video {
                reader, _manager: manager, w: 0, h: 0, fps, hw: None, rotation, matrix: crate::color::IDENTITY,
                coded: (0, 0), frame_dur: (1e7 / fps) as i64, loop_off: 0, end: 0, got_any: false,
                length: 0, stop_at_end: false, ts: 0, base: 0, fresh: false,
                planes: [Planes::None, Planes::None], at: 0, double: false,
            };
            v.read_type(&native)?;
            const FILE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
            v.length = v.reader.GetPresentationAttribute(FILE, &MF_PD_DURATION).ok().and_then(|p| number(&p)).unwrap_or(0).min(i64::MAX as u64 / 4) as i64;
            if start > 0 && v.seek(start).is_err() {
                v.seek(0)?;
            }
            Ok(v)
        }
    }

    unsafe fn seek(&self, to: i64) -> Result<()> {
        self.reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &PROPVARIANT::from(to))
    }

    unsafe fn read_type(&mut self, native: &IMFMediaType) -> Result<()> {
        let t = self.reader.GetCurrentMediaType(VIDEO)?;
        self.coded = size(&t, &MF_MT_FRAME_SIZE);
        let (mut w, mut h) = self.coded;
        // Mange videoer lagres som 1920x1088 der bare 1080 linjer skal vises.
        let mut a = MFVideoArea::default();
        let buf = std::slice::from_raw_parts_mut(&mut a as *mut _ as *mut u8, std::mem::size_of::<MFVideoArea>());
        if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, buf, None).is_ok() && a.Area.cx > 0 && a.Area.cy > 0 {
            w = w.min(a.Area.cx as u32);
            h = h.min(a.Area.cy as u32);
        }
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        // Har Windows allerede rettet opp bildet, skal ikke vi gjøre det igjen.
        let (nw, nh) = size(native, &MF_MT_FRAME_SIZE);
        if nw != nh && self.coded.0.abs_diff(nh) < 16 && self.coded.1.abs_diff(nw) < 16 {
            self.rotation = 0;
        }
        let attr = |k| t.GetUINT32(k).or_else(|_| native.GetUINT32(k)).unwrap_or(0) as i32;
        let space = match MFVideoTransferMatrix(attr(&MF_MT_YUV_MATRIX)) {
            MFVideoTransferMatrix_BT709 => Yuv::Bt709,
            MFVideoTransferMatrix_BT601 => Yuv::Bt601,
            MFVideoTransferMatrix_BT2020_10 | MFVideoTransferMatrix_BT2020_12 => Yuv::Bt2020,
            _ if h >= 720 => Yuv::Bt709,
            _ => Yuv::Bt601,
        };
        let full = MFNominalRange(attr(&MF_MT_VIDEO_NOMINAL_RANGE)) == MFNominalRange_0_255;
        self.matrix = yuv_to_rgb(space, full);
        if (w, h) != (self.w, self.h) {
            self.planes = [Planes::None, Planes::None];
        }
        (self.w, self.h) = (w, h);
        Ok(())
    }

    fn views_at(&self, i: usize) -> Option<Views> {
        match &self.planes[i] {
            Planes::None => None,
            Planes::Gpu { views, .. } | Planes::Cpu { views, .. } => Some(views.clone()),
        }
    }

    pub fn views(&self) -> Option<Views> {
        self.views_at(self.at)
    }

    /// Bildet før `views`, når begge tas vare på.
    pub fn previous(&self) -> Option<Views> {
        self.double.then(|| self.views_at(1 - self.at)).flatten()
    }

    pub fn keep_previous(&mut self, on: bool) {
        self.double = on;
        self.planes[1 - self.at] = Planes::None;
    }

    /// Hvor i filen vi er, gitt et tidspunkt fra `next`.
    pub fn file_pos(&self, pts: i64) -> i64 {
        (pts - self.loop_off).max(0)
    }

    /// Varigheten til ett bilde (100 ns).
    pub fn frame(&self) -> i64 {
        self.frame_dur
    }

    /// Tidspunktet i filen der siste bilde slutter, slik det faktisk ble lest.
    pub fn read_to(&self) -> i64 {
        self.end - self.loop_off
    }

    /// Finner ut når det første bildet egentlig kommer, så tidspunktene stemmer med kilden.
    pub fn find_base(&mut self) -> Result<()> {
        self.rewind()?;
        self.base = 0;
        unsafe { self.sample(i64::MIN / 4)? };
        self.base = self.ts;
        Ok(())
    }

    /// Hopper til tidspunktet `at` i filen, med tidslinjen lagt likt.
    pub fn go_to(&mut self, at: i64) -> Result<()> {
        unsafe { self.seek(at + self.base)? };
        (self.loop_off, self.end, self.got_any, self.fresh) = (0, at, false, false);
        Ok(())
    }

    /// Begynner på nytt fra starten, med tidslinjen nullstilt.
    pub fn rewind(&mut self) -> Result<()> {
        unsafe { self.seek(0)? };
        (self.loop_off, self.end, self.got_any, self.fresh) = (0, 0, false, false);
        Ok(())
    }

    /// Flytter tidslinjen, så bildet som ligger klart, kommer på tidspunktet `at`.
    pub fn begin_at(&mut self, at: i64) {
        let off = at - self.ts;
        self.end += off - self.loop_off;
        self.loop_off = off;
    }

    /// Fortsetter fra starten etter `Step::End`.
    pub fn go_round(&mut self) -> Result<()> {
        (self.got_any, self.fresh) = (false, true);
        self.loop_off = self.end;
        unsafe { self.seek(0) }
    }

    /// Et grovt avtrykk av bildet som ligger klart: lysstyrken i 64 × 36 ruter.
    /// Bruker bare kall som ikke forstyrrer tegningen, så det kan gjøres fra en annen tråd.
    pub fn print(&self, gpu: &Gpu) -> Result<Vec<f32>> {
        const N: (usize, usize) = (64, 36);
        let (tex, format) = match &self.planes[self.at] {
            Planes::Gpu { tex, .. } => (tex, DXGI_FORMAT_NV12),
            Planes::Cpu { y, .. } => (y, DXGI_FORMAT_R8_UNORM),
            Planes::None => return Err(E_FAIL.into()),
        };
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            (d.Usage, d.BindFlags, d.CPUAccessFlags, d.Format) = (D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32, format);
            let mut copy = None;
            gpu.dev.CreateTexture2D(&d, None, Some(&mut copy))?;
            let copy = copy.ok_or(E_FAIL)?;
            gpu.ctx.CopyResource(&copy, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let (w, h, pitch) = (d.Width as usize, d.Height as usize, m.RowPitch as usize);
            // Lysstyrken ligger først i begge formatene.
            let y = std::slice::from_raw_parts(m.pData as *const u8, pitch * h);
            let mut out = Vec::with_capacity(N.0 * N.1);
            for j in 0..N.1 {
                for i in 0..N.0 {
                    let (cx, cy) = ((2 * i + 1) * w / (2 * N.0), (2 * j + 1) * h / (2 * N.1));
                    let mut sum = 0u32;
                    for dy in 0..6 {
                        for dx in 0..6 {
                            sum += y[(cy + dy).min(h - 1) * pitch + (cx + dx).min(w - 1)] as u32;
                        }
                    }
                    out.push(sum as f32 / 36.0);
                }
            }
            gpu.ctx.Unmap(&copy, 0);
            Ok(out)
        }
    }

    /// Leser fram til første bilde som skal vises etter `min`. None ved slutten, når den skal stoppe der.
    unsafe fn sample(&mut self, min: i64) -> Result<Option<(i64, IMFSample)>> {
        let mut empty_loops = 0;
        loop {
            let (mut flags, mut ts, mut s) = (0u32, 0i64, None);
            self.reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut s))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err(E_FAIL.into());
            }
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                let native = self.reader.GetNativeMediaType(VIDEO, 0)?;
                self.read_type(&native)?;
            }
            if let Some(s) = s {
                self.got_any = true;
                ts -= self.base;
                // Mange filer begynner litt etter null. Uten dette ville hver runde startet med en liten stans.
                if std::mem::take(&mut self.fresh) {
                    self.loop_off -= ts;
                }
                self.ts = ts;
                let pts = self.loop_off + ts;
                let dur = s.GetSampleDuration().ok().filter(|d| *d > 0).unwrap_or(self.frame_dur);
                self.end = pts + dur;
                // Et kvart bilde i margin, ellers kan avrunding hoppe over hvert andre.
                if pts + dur / 4 >= min {
                    return Ok(Some((pts, s)));
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                if self.stop_at_end {
                    return Ok(None);
                }
                empty_loops = if self.got_any { 0 } else { empty_loops + 1 };
                if empty_loops > 1 {
                    return Err(MF_E_INVALIDSTREAMNUMBER.into());
                }
                self.go_round()?;
            }
        }
    }

    pub fn next(&mut self, gpu: &Gpu, min: i64) -> Result<Step> {
        unsafe {
            let Some((pts, s)) = self.sample(min)? else { return Ok(Step::End) };
            if self.double {
                self.at = 1 - self.at;
            }
            let direct = s.GetBufferByIndex(0).and_then(|b| b.cast::<IMFDXGIBuffer>());
            match direct {
                Ok(b) => self.take_gpu(gpu, &b)?,
                Err(_) => self.take_cpu(gpu, &s)?,
            }
            if self.hw.is_none() {
                self.hw = Some(matches!(self.planes[self.at], Planes::Gpu { .. }));
                log!("video: {}x{} ({}x{} lagret), {:.2} fps, rotasjon {}, dekodes på {}",
                    self.w, self.h, self.coded.0, self.coded.1, self.fps, self.rotation,
                    if self.hw == Some(true) { "GPU" } else { "CPU" });
            }
            Ok(Step::Frame(pts))
        }
    }

    unsafe fn take_gpu(&mut self, gpu: &Gpu, b: &IMFDXGIBuffer) -> Result<()> {
        let mut raw = std::ptr::null_mut();
        b.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
        let src = ID3D11Texture2D::from_raw(raw);
        let index = b.GetSubresourceIndex()?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        src.GetDesc(&mut d);
        if d.Format != DXGI_FORMAT_NV12 {
            log!("uventet teksturformat fra dekoderen: {}", d.Format.0);
            return Err(E_NOTIMPL.into());
        }
        let (w, h) = ((self.w + 1) & !1, (self.h + 1) & !1);
        if !matches!(self.planes[self.at], Planes::Gpu { .. }) {
            let tex = gpu.texture(w, h, DXGI_FORMAT_NV12, None)?;
            let views = Views::Yuv(gpu.view(&tex, DXGI_FORMAT_R8_UNORM)?, gpu.view(&tex, DXGI_FORMAT_R8G8_UNORM)?);
            self.planes[self.at] = Planes::Gpu { tex, views };
        }
        if let Planes::Gpu { tex, .. } = &self.planes[self.at] {
            let area = D3D11_BOX { left: 0, top: 0, front: 0, right: w.min(d.Width), bottom: h.min(d.Height), back: 1 };
            gpu.ctx.CopySubresourceRegion(tex, 0, 0, 0, 0, &src, index, Some(&area));
        }
        Ok(())
    }

    /// Kaller `f(data, linjebredde, lagret høyde)` med NV12-piksler i minnet.
    unsafe fn with_bytes<R>(&self, s: &IMFSample, f: impl FnOnce(&[u8], usize, usize) -> R) -> Result<R> {
        let b = s.ConvertToContiguousBuffer()?;
        let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
        b.Lock(&mut p, None, Some(&mut len))?;
        let (cw, ch) = (self.coded.0 as usize, self.coded.1 as usize);
        let pitch = len as usize * 2 / 3 / ch.max(1);
        let r = if pitch >= cw && !p.is_null() {
            Ok(f(std::slice::from_raw_parts(p, len as usize), pitch, ch))
        } else {
            Err(windows::core::Error::from(E_FAIL))
        };
        let _ = b.Unlock();
        r
    }

    unsafe fn take_cpu(&mut self, gpu: &Gpu, s: &IMFSample) -> Result<()> {
        let (w, h) = (self.w, self.h);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        if !matches!(self.planes[self.at], Planes::Cpu { .. }) {
            let y = gpu.texture(w, h, DXGI_FORMAT_R8_UNORM, None)?;
            let uv = gpu.texture(cw, ch, DXGI_FORMAT_R8G8_UNORM, None)?;
            let views = Views::Yuv(gpu.view(&y, DXGI_FORMAT_R8_UNORM)?, gpu.view(&uv, DXGI_FORMAT_R8G8_UNORM)?);
            self.planes[self.at] = Planes::Cpu { y, uv, views };
        }
        let Planes::Cpu { y, uv, .. } = &self.planes[self.at] else { return Err(E_FAIL.into()) };
        self.with_bytes(s, |d, pitch, coded_h| {
            gpu.upload(y, 0, 0, w, h, d, pitch as u32, 1);
            gpu.upload(uv, 0, 0, cw, ch, &d[pitch * coded_h..], pitch as u32, 2);
        })
    }

    /// Ett lite BGRA-bilde til biblioteket, for filer Windows ikke har miniatyr av.
    pub fn thumbnail(path: &str, max_w: u32) -> Result<crate::still::Pixels> {
        let mut v = Video::open(path, None, 10_000_000)?;
        unsafe {
            let (_, s) = v.sample(0)?.ok_or(E_FAIL)?;
            let w = v.w.min(max_w);
            let h = (v.h as u64 * w as u64 / v.w as u64).max(1) as u32;
            v.with_bytes(&s, |d, pitch, coded_h| {
                let mut px = Vec::with_capacity((w * h * 4) as usize);
                for y in 0..h as usize {
                    let sy = y * v.h as usize / h as usize;
                    for x in 0..w as usize {
                        let sx = x * v.w as usize / w as usize;
                        let c = pitch * (coded_h + sy / 2) + (sx & !1);
                        let t = |i: usize| d.get(i).copied().unwrap_or(128) as f32 / 255.0;
                        let [r, g, b] = crate::color::apply(&v.matrix, [t(sy * pitch + sx), t(c), t(c + 1)]);
                        px.extend([(b * 255.0) as u8, (g * 255.0) as u8, (r * 255.0) as u8, 255]);
                    }
                }
                crate::still::Pixels { w, h, px }
            })
        }
    }
}
