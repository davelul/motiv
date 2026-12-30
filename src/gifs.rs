//! GIF: første runde dekodes bilde for bilde. Får hele animasjonen plass i
//! bufferen, ligger den på skjermkortet etterpå og bruker nesten ingen CPU.

use crate::t;
use crate::gpu::{Gpu, Views};
use crate::video::Step;
use gif::{ColorOutput, DecodeOptions, Decoder, DisposalMethod};
use std::fs::File;
use std::io::BufReader;
use windows::Win32::Graphics::Direct3D11::{ID3D11ShaderResourceView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

type Area = (usize, usize, usize, usize);

/// Setter sammen GIF-bilder til hele lerreter. Ren CPU-logikk.
pub struct Canvas {
    dec: Decoder<BufReader<File>>,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    saved: Vec<u8>,
    last: Option<(DisposalMethod, Area)>,
}

impl Canvas {
    pub fn open(path: &str) -> Result<Canvas, String> {
        let f = File::open(path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => t!("Finner ikke filen", "Can't find the file").to_string(),
            _ => t!("Kan ikke lese filen ({e})", "Can't read the file ({e})",),
        })?;
        let mut o = DecodeOptions::new();
        o.set_color_output(ColorOutput::RGBA);
        let dec = o.read_info(BufReader::with_capacity(1 << 16, f)).map_err(|_| t!("Filen er ikke en gyldig GIF", "The file is not a valid GIF").to_string())?;
        let (w, h) = (dec.width() as usize, dec.height() as usize);
        if w == 0 || h == 0 {
            return Err(t!("GIF-en er tom", "The GIF is empty").into());
        }
        Ok(Canvas { dec, w, h, px: vec![0; w * h * 4], saved: Vec::new(), last: None })
    }

    /// Neste bilde i 100 ns-enheter, eller None ved slutten.
    pub fn next(&mut self) -> Option<i64> {
        if let Some((how, (x, y, w, h))) = self.last.take() {
            match how {
                DisposalMethod::Background => {
                    for r in y..y + h {
                        let a = (r * self.w + x) * 4;
                        self.px[a..a + w * 4].fill(0);
                    }
                }
                DisposalMethod::Previous if self.saved.len() == self.px.len() => self.px.copy_from_slice(&self.saved),
                _ => {}
            }
        }
        // En skadet hale behandles som slutten på animasjonen.
        let f = self.dec.read_next_frame().ok().flatten()?;
        let (fx, fy, fw, fh) = (f.left as usize, f.top as usize, f.width as usize, f.height as usize);
        if f.dispose == DisposalMethod::Previous {
            self.saved.clear();
            self.saved.extend_from_slice(&self.px);
        }
        let cw = fw.min(self.w.saturating_sub(fx));
        let ch = fh.min(self.h.saturating_sub(fy));
        for r in 0..ch {
            let src = &f.buffer[r * fw * 4..(r * fw + cw) * 4];
            let a = ((fy + r) * self.w + fx) * 4;
            let dst = &mut self.px[a..a + cw * 4];
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                if s[3] != 0 {
                    d.copy_from_slice(s);
                }
            }
        }
        self.last = Some((f.dispose, if cw > 0 && ch > 0 { (fx, fy, cw, ch) } else { (0, 0, 0, 0) }));
        // Samme regel som nettleserne: 0 og 1 hundredel betyr «vanlig fart».
        let cs = if f.delay <= 1 { 10 } else { f.delay as i64 };
        Some(cs * 100_000)
    }
}

pub struct Gif {
    path: String,
    canvas: Option<Canvas>,
    pub w: u32,
    pub h: u32,
    pub frames: usize,
    pub seconds: f32,
    /// Brukes når GIF-en er for stor for bufferen. To når også forrige bilde trengs.
    tex: [Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>; 2],
    at: usize,
    double: bool,
    cache: Vec<(ID3D11ShaderResourceView, i64)>,
    caching: bool,
    budget: usize,
    looped: bool,
    index: usize,
    /// Når neste bilde begynner
    clock: i64,
    current: Option<ID3D11ShaderResourceView>,
    before: Option<ID3D11ShaderResourceView>,
}

impl Gif {
    pub fn open(path: &str, budget_mb: u32) -> Result<Gif, String> {
        let c = Canvas::open(path)?;
        let (w, h) = (c.w as u32, c.h as u32);
        if w > 16384 || h > 16384 {
            return Err(t!("GIF-en er for stor", "The GIF is too large").into());
        }
        Ok(Gif {
            path: path.into(), w, h, canvas: Some(c), frames: 0, seconds: 0.0, tex: [None, None], at: 0, double: false, cache: Vec::new(),
            caching: true, budget: budget_mb as usize * 1024 * 1024, looped: false, index: 0, clock: 0, current: None, before: None,
        })
    }

    pub fn cached(&self) -> bool {
        self.looped && self.caching
    }

    pub fn streaming(&self) -> bool {
        !self.caching
    }

    pub fn views(&self) -> Option<Views> {
        self.current.clone().map(Views::Rgb)
    }

    pub fn previous(&self) -> Option<Views> {
        self.before.clone().filter(|_| self.double).map(Views::Rgb)
    }

    pub fn keep_previous(&mut self, on: bool) {
        self.double = on;
        self.before = None;
        self.tex[1 - self.at] = None;
    }

    /// Bilder per sekund i snitt, når hele GIF-en er lest én gang.
    pub fn fps(&self) -> Option<f32> {
        (self.looped && self.seconds > 0.0).then(|| self.frames as f32 / self.seconds)
    }

    fn show(&mut self, v: ID3D11ShaderResourceView) {
        self.before = self.current.replace(v);
    }

    pub fn next(&mut self, gpu: &Gpu, min: i64) -> Result<Step, String> {
        let fail = |e: windows::core::Error| t!("Skjermkortfeil: {}", "Graphics card error: {}", e.message());
        loop {
            if self.cached() {
                if self.cache.len() == 1 {
                    return Ok(Step::Static);
                }
                let (v, dur) = &self.cache[self.index];
                let (start, end) = (self.clock, self.clock + dur);
                let v = v.clone();
                self.index = (self.index + 1) % self.cache.len();
                self.clock = end;
                if end <= min {
                    continue;
                }
                self.show(v);
                return Ok(Step::Frame(start));
            }
            let c = match &mut self.canvas {
                Some(c) => c,
                None => self.canvas.insert(Canvas::open(&self.path)?),
            };
            let Some(dur) = c.next() else {
                if self.frames == 0 {
                    return Err(t!("GIF-en har ingen bilder", "The GIF has no pictures").into());
                }
                self.looped = true;
                self.canvas = None;
                if self.caching {
                    self.tex = [None, None];
                } else if self.frames == 1 {
                    return Ok(Step::Static);
                }
                continue;
            };
            if !self.looped {
                self.frames += 1;
                self.seconds += dur as f32 / 1e7;
            }
            let (start, end) = (self.clock, self.clock + dur);
            self.clock = end;
            let pitch = self.w * 4;
            if self.caching {
                if (self.cache.len() + 1) * c.px.len() <= self.budget {
                    let t = gpu.texture(self.w, self.h, DXGI_FORMAT_R8G8B8A8_UNORM, Some((&c.px, pitch))).map_err(fail)?;
                    let v = gpu.view(&t, DXGI_FORMAT_R8G8B8A8_UNORM).map_err(fail)?;
                    self.cache.push((v.clone(), dur));
                    if end > min {
                        self.show(v);
                        return Ok(Step::Frame(start));
                    }
                    continue;
                }
                // For stor: strøm fra disk i stedet, med én tekstur.
                self.caching = false;
                self.cache = Vec::new();
            }
            if end <= min {
                continue;
            }
            if self.double {
                self.at = 1 - self.at;
            }
            if self.tex[self.at].is_none() {
                let t = gpu.texture(self.w, self.h, DXGI_FORMAT_R8G8B8A8_UNORM, None).map_err(fail)?;
                let v = gpu.view(&t, DXGI_FORMAT_R8G8B8A8_UNORM).map_err(fail)?;
                self.tex[self.at] = Some((t, v));
            }
            let (t, v) = self.tex[self.at].as_ref().unwrap();
            gpu.upload(t, 0, 0, self.w, self.h, &c.px, pitch, 4);
            let v = v.clone();
            self.show(v);
            return Ok(Step::Frame(start));
        }
    }
}
