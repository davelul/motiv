//! Direct3D 11: enhet, shadere og vindusflater.

use crate::color::Mat;
use crate::log;
use crate::sys::{data_dir, proc};
use std::ffi::c_void;
use windows::core::{Interface, Result, HRESULT};
use windows::Win32::Foundation::{E_FAIL, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

#[repr(C)]
pub struct Constants {
    pub uvm: [f32; 4],
    pub uvo: [f32; 4],
    pub m: Mat,
}

#[derive(Clone)]
pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    pub video: bool,
    /// Ingen ekte GPU; Windows tegner med prosessoren
    pub weak: bool,
    fac: IDXGIFactory2,
    vs: ID3D11VertexShader,
    /// yuv, rgb
    ps: [ID3D11PixelShader; 2],
    layer: ID3D11PixelShader,
    over: ID3D11BlendState,
    cb: ID3D11Buffer,
    pub linear: ID3D11SamplerState,
    point: ID3D11SamplerState,
}

/// Teksturene et bilde består av: én RGB, eller lysstyrke + farge for video.
#[derive(Clone)]
pub enum Views {
    Rgb(ID3D11ShaderResourceView),
    Yuv(ID3D11ShaderResourceView, ID3D11ShaderResourceView),
}

/// Det som trengs for å tegne et utregnet bilde mellom to ekte.
pub struct Between<'a> {
    pub next: &'a Views,
    pub motion: &'a ID3D11ShaderResourceView,
    pub misfit: &'a ID3D11ShaderResourceView,
    /// yuv, rgb
    pub ps: &'a [ID3D11PixelShader; 2],
}

fn compile(src: &[u8], entries: &[&'static [u8]]) -> Result<Vec<Vec<u8>>> {
    type Compile = unsafe extern "system" fn(
        *const c_void, usize, *const u8, *const c_void, *mut c_void, *const u8, *const u8, u32, u32,
        *mut *mut c_void, *mut *mut c_void,
    ) -> HRESULT;
    let f: Compile = unsafe { proc("d3dcompiler_47.dll", b"D3DCompile\0")? };
    let one = |entry: &&[u8]| -> Result<Vec<u8>> {
        unsafe {
            let (mut code, mut errs) = (std::ptr::null_mut(), std::ptr::null_mut());
            const OPTIMIZATION_LEVEL3: u32 = 1 << 15;
            let target: &[u8] = if entry.starts_with(b"vs") { b"vs_4_0\0" } else { b"ps_4_0\0" };
            let hr = f(
                src.as_ptr() as _, src.len(), std::ptr::null(), std::ptr::null(), std::ptr::null_mut(),
                entry.as_ptr(), target.as_ptr(), OPTIMIZATION_LEVEL3, 0, &mut code, &mut errs,
            );
            if !errs.is_null() {
                let e = ID3DBlob::from_raw(errs);
                let text = std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize());
                log!("shader: {}", String::from_utf8_lossy(text));
            }
            hr.ok()?;
            let c = ID3DBlob::from_raw(code);
            Ok(std::slice::from_raw_parts(c.GetBufferPointer() as *const u8, c.GetBufferSize()).to_vec())
        }
    };
    entries.iter().map(one).collect()
}

fn fnv(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf29ce484222325, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Shaderne kompileres én gang og leses deretter fra disk, så oppstart slipper
/// kompilatoren. Hvert navn i `entries` må slutte med en null.
pub fn shaders(file: &str, src: &[u8], entries: &[&'static [u8]]) -> Result<Vec<Vec<u8>>> {
    let path = data_dir().join(file);
    let key = fnv(src) ^ fnv(&entries.concat());
    let load = || -> Option<Vec<Vec<u8>>> {
        let d = std::fs::read(&path).ok()?;
        let n = |i: usize| Some(u64::from_le_bytes(d.get(i * 8..i * 8 + 8)?.try_into().ok()?));
        let mut rest = d.get(16 + entries.len() * 8..)?;
        if n(0)? != key || n(1)? != fnv(rest) {
            return None;
        }
        let mut out = Vec::new();
        for i in 0..entries.len() {
            let (a, b) = rest.split_at_checked(n(2 + i)? as usize)?;
            out.push(a.to_vec());
            rest = b;
        }
        Some(out)
    };
    if let Some(s) = load() {
        return Ok(s);
    }
    let s = compile(src, entries)?;
    let body = s.concat();
    let mut data = Vec::new();
    for n in [key, fnv(&body)].into_iter().chain(s.iter().map(|c| c.len() as u64)) {
        data.extend(n.to_le_bytes());
    }
    data.extend(body);
    let _ = std::fs::write(&path, data);
    Ok(s)
}

pub fn vertex(dev: &ID3D11Device, code: &[u8]) -> Result<ID3D11VertexShader> {
    let mut s = None;
    unsafe { dev.CreateVertexShader(code, None, Some(&mut s))? };
    s.ok_or(E_FAIL.into())
}

pub fn pixel(dev: &ID3D11Device, code: &[u8]) -> Result<ID3D11PixelShader> {
    let mut s = None;
    unsafe { dev.CreatePixelShader(code, None, Some(&mut s))? };
    s.ok_or(E_FAIL.into())
}

pub fn constants(dev: &ID3D11Device, size: usize) -> Result<ID3D11Buffer> {
    let d = D3D11_BUFFER_DESC {
        ByteWidth: size as u32,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        ..Default::default()
    };
    let mut b = None;
    unsafe { dev.CreateBuffer(&d, None, Some(&mut b))? };
    b.ok_or(E_FAIL.into())
}

/// Skjermkortet skjermene står i. Har maskinen to, for eksempel ett i prosessoren, kan Windows
/// ellers velge feil, og da må hvert bilde kopieres mellom dem.
unsafe fn with_screens() -> Option<IDXGIAdapter1> {
    type Create = unsafe extern "system" fn(*const windows::core::GUID, *mut *mut std::ffi::c_void) -> windows::core::HRESULT;
    let create: Create = crate::sys::proc("dxgi.dll", b"CreateDXGIFactory1\0").ok()?;
    let fac: IDXGIFactory1 = crate::sys::out(|i, p| create(i, p)).ok()?;
    let mut best: Option<(usize, IDXGIAdapter1)> = None;
    for a in (0..8).map_while(|i| fac.EnumAdapters1(i).ok()) {
        let screens = (0..16).map_while(|i| a.EnumOutputs(i).ok()).filter(|o| o.GetDesc().is_ok_and(|d| d.AttachedToDesktop.as_bool())).count();
        if let Ok(d) = a.GetDesc1() {
            log!("skjermkort: {}, {screens} skjermer", crate::sys::from_wide(&d.Description));
        }
        // Står det likt, vinner det Windows setter først.
        if best.as_ref().is_none_or(|b| screens > b.0) {
            best = Some((screens, a));
        }
    }
    best.filter(|b| b.0 > 0).map(|b| b.1)
}

/// Navnet på skjermkortet som tegner
pub static NAME: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

impl Gpu {
    pub fn new() -> Result<Gpu> {
        unsafe {
            let own = with_screens();
            let tries = [
                (D3D_DRIVER_TYPE_UNKNOWN, true),
                (D3D_DRIVER_TYPE_HARDWARE, true),
                (D3D_DRIVER_TYPE_HARDWARE, false),
                (D3D_DRIVER_TYPE_WARP, false),
            ];
            let mut made = None;
            let mut last = windows::core::Error::from(E_FAIL);
            for (kind, video) in tries {
                // Et bestemt skjermkort skal ha typen «ukjent».
                let adapter: Option<IDXGIAdapter> = if kind == D3D_DRIVER_TYPE_UNKNOWN { own.as_ref().and_then(|a| a.cast().ok()) } else { None };
                if kind == D3D_DRIVER_TYPE_UNKNOWN && adapter.is_none() {
                    continue;
                }
                let (mut dev, mut ctx) = (None, None);
                let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
                if video {
                    flags |= D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
                }
                let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
                match D3D11CreateDevice(
                    adapter.as_ref(), kind, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION,
                    Some(&mut dev), None, Some(&mut ctx),
                ) {
                    Ok(()) => {
                        made = dev.zip(ctx).map(|(d, c)| (d, c, video, kind == D3D_DRIVER_TYPE_WARP));
                        break;
                    }
                    Err(e) => last = e,
                }
            }
            let (dev, ctx, video, weak) = made.ok_or(last)?;
            // Dekoderen bruker enheten fra egne tråder.
            if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
                let _ = mt.SetMultithreadProtected(true);
            }
            let dxgi: IDXGIDevice1 = dev.cast()?;
            // Alt annet på maskinen, særlig spill, skal gå foran oss i GPU-køen.
            let _ = dxgi.SetGPUThreadPriority(-7);
            let _ = dxgi.SetMaximumFrameLatency(1);
            let adapter = dxgi.GetAdapter()?;
            if let Ok(d) = adapter.GetDesc() {
                let name = crate::sys::from_wide(&d.Description);
                log!("gpu: {name} (video: {video})");
                *NAME.lock().unwrap() = name;
            }
            let fac: IDXGIFactory2 = adapter.GetParent()?;

            let code = shaders("shader.cache", include_bytes!("shader.hlsl"), &[b"vs\0", b"yuv\0", b"rgb\0", b"layer\0"])?;
            let vs = vertex(&dev, &code[0])?;
            let ps = [pixel(&dev, &code[1])?, pixel(&dev, &code[2])?];
            let layer = pixel(&dev, &code[3])?;
            let cb = constants(&dev, std::mem::size_of::<Constants>())?;
            // Legger et bilde oppå et annet. Fargene er allerede ganget med dekningen.
            let mut b = D3D11_BLEND_DESC::default();
            b.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            let mut over = None;
            dev.CreateBlendState(&b, Some(&mut over))?;
            let over = over.ok_or(E_FAIL)?;

            let sampler = |filter| -> Result<ID3D11SamplerState> {
                let mut s = None;
                let d = D3D11_SAMPLER_DESC {
                    Filter: filter,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                };
                dev.CreateSamplerState(&d, Some(&mut s))?;
                s.ok_or(E_FAIL.into())
            };
            let linear = sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?;
            let point = sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?;
            Ok(Gpu { fac, video, weak, linear, point, vs, ps, layer, over, cb, dev, ctx })
        }
    }

    pub fn swapchain(&self, hwnd: HWND, w: u32, h: u32, legacy: bool) -> Result<IDXGISwapChain1> {
        let mut d = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        unsafe {
            let make = |d: &DXGI_SWAP_CHAIN_DESC1| self.fac.CreateSwapChainForHwnd(&self.dev, hwnd, d, None, None);
            let sc = if legacy { Err(E_FAIL.into()) } else { make(&d) };
            let sc = match sc {
                Ok(s) => s,
                Err(e) => {
                    if !legacy {
                        log!("flip-modell feilet ({e}), bruker blt");
                    }
                    d.SwapEffect = DXGI_SWAP_EFFECT_DISCARD;
                    d.BufferCount = 1;
                    d.AlphaMode = DXGI_ALPHA_MODE_UNSPECIFIED;
                    make(&d)?
                }
            };
            let _ = self.fac.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            Ok(sc)
        }
    }

    pub fn target(&self, sc: &IDXGISwapChain1) -> Result<ID3D11RenderTargetView> {
        unsafe {
            let tex: ID3D11Texture2D = sc.GetBuffer(0)?;
            let mut rtv = None;
            self.dev.CreateRenderTargetView(&tex, None, Some(&mut rtv))?;
            rtv.ok_or(E_FAIL.into())
        }
    }

    pub fn texture(&self, w: u32, h: u32, format: DXGI_FORMAT, data: Option<(&[u8], u32)>) -> Result<ID3D11Texture2D> {
        self.texture_for(w, h, format, data, D3D11_BIND_SHADER_RESOURCE)
    }

    pub fn texture_for(&self, w: u32, h: u32, format: DXGI_FORMAT, data: Option<(&[u8], u32)>, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            ..Default::default()
        };
        let init = data.map(|(b, pitch)| {
            assert!(b.len() >= pitch as usize * h as usize);
            D3D11_SUBRESOURCE_DATA { pSysMem: b.as_ptr() as _, SysMemPitch: pitch, SysMemSlicePitch: 0 }
        });
        let mut t = None;
        unsafe { self.dev.CreateTexture2D(&d, init.as_ref().map(|i| i as *const _), Some(&mut t))? };
        t.ok_or(E_FAIL.into())
    }

    pub fn view(&self, tex: &ID3D11Texture2D, format: DXGI_FORMAT) -> Result<ID3D11ShaderResourceView> {
        let d = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1 },
            },
        };
        let mut v = None;
        unsafe { self.dev.CreateShaderResourceView(tex, Some(&d), Some(&mut v))? };
        v.ok_or(E_FAIL.into())
    }

    /// Kopierer piksler til (deler av) en tekstur.
    pub fn upload(&self, tex: &ID3D11Texture2D, x: u32, y: u32, w: u32, h: u32, data: &[u8], pitch: u32, bpp: u32) {
        if w == 0 || h == 0 {
            return;
        }
        assert!(data.len() >= pitch as usize * (h as usize - 1) + (w * bpp) as usize);
        let b = D3D11_BOX { left: x, top: y, front: 0, right: x + w, bottom: y + h, back: 1 };
        unsafe { self.ctx.UpdateSubresource(tex, 0, Some(&b), data.as_ptr() as _, pitch, 0) };
    }

    pub fn draw(&self, rtv: &ID3D11RenderTargetView, clear: bool, vp: [f32; 4], views: &Views, between: Option<&Between>, c: &Constants, crisp: bool) {
        unsafe {
            let x = &self.ctx;
            if clear {
                x.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
            }
            x.UpdateSubresource(&self.cb, 0, None, c as *const _ as _, 0, 0);
            x.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            x.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: vp[0], TopLeftY: vp[1], Width: vp[2], Height: vp[3], MinDepth: 0.0, MaxDepth: 1.0,
            }]));
            x.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            x.VSSetShader(&self.vs, None);
            let cb = [Some(self.cb.clone())];
            x.VSSetConstantBuffers(0, Some(&cb));
            x.PSSetConstantBuffers(0, Some(&cb));
            let main = if crisp { &self.point } else { &self.linear };
            x.PSSetSamplers(0, Some(&[Some(main.clone()), Some(self.linear.clone())]));
            let mut srv = [const { None }; 6];
            let mut put = |v: &Views, at: usize| match v {
                Views::Rgb(a) => {
                    srv[at] = Some(a.clone());
                    1
                }
                Views::Yuv(a, b) => {
                    (srv[at], srv[at + 1]) = (Some(a.clone()), Some(b.clone()));
                    0
                }
            };
            let mut ps = &self.ps[put(views, 0)];
            if let Some(n) = between {
                ps = &n.ps[put(n.next, 2)];
                (srv[4], srv[5]) = (Some(n.motion.clone()), Some(n.misfit.clone()));
            }
            x.PSSetShader(ps, None);
            x.PSSetShaderResources(0, Some(&srv));
            if c.uvo[3] > 0.0 {
                x.OMSetBlendState(&self.over, None, u32::MAX);
            }
            x.Draw(3, 0);
            x.OMSetBlendState(None, None, u32::MAX);
            // Teksturene må slippes før neste bilde kopieres inn i dem.
            x.PSSetShaderResources(0, Some(&[const { None }; 6]));
            x.OMSetRenderTargets(None, None);
        }
    }

    /// Legger `views` over hele flaten, med sin egen gjennomsiktighet.
    pub fn overlay(&self, rtv: &ID3D11RenderTargetView, (w, h): (u32, u32), view: &ID3D11ShaderResourceView) {
        let c = Constants { uvm: [1.0, 0.0, 0.0, 1.0], uvo: [0.0; 4], m: crate::color::IDENTITY };
        unsafe {
            let x = &self.ctx;
            x.UpdateSubresource(&self.cb, 0, None, &c as *const _ as _, 0, 0);
            x.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            x.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: w as f32, Height: h as f32, MinDepth: 0.0, MaxDepth: 1.0 }]));
            x.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            x.VSSetShader(&self.vs, None);
            let cb = [Some(self.cb.clone())];
            x.VSSetConstantBuffers(0, Some(&cb));
            x.PSSetConstantBuffers(0, Some(&cb));
            x.PSSetSamplers(0, Some(&[Some(self.linear.clone())]));
            x.PSSetShader(&self.layer, None);
            x.PSSetShaderResources(0, Some(&[Some(view.clone())]));
            x.OMSetBlendState(&self.over, None, u32::MAX);
            x.Draw(3, 0);
            x.OMSetBlendState(None, None, u32::MAX);
            x.PSSetShaderResources(0, Some(&[None]));
            x.OMSetRenderTargets(None, None);
        }
    }

    /// Gir driveren tilbake minne den holder på «i tilfelle».
    pub fn trim(&self) {
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
            if let Ok(d) = self.dev.cast::<IDXGIDevice3>() {
                d.Trim();
            }
        }
    }
}

pub fn device_lost(e: &windows::core::Error) -> bool {
    [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DEVICE_HUNG].contains(&e.code())
}
