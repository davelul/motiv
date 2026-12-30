//! Miniatyrer i egen tråd. Windows' ferdige brukes når de finnes.

use crate::engine::is_video;
use crate::still::{load, Pixels};
use crate::sys::wide;
use crate::video::Video;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub type Results = Arc<Mutex<Vec<(String, Option<Pixels>)>>>;

pub struct Thumbs {
    ask: Sender<String>,
    pub done: Results,
}

unsafe fn shell(path: &str) -> Result<Pixels> {
    let p = wide(path);
    let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(p.as_ptr()), None)?;
    let bmp = f.GetImage(SIZE { cx: 640, cy: 640 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)?;
    let mut b = BITMAP::default();
    GetObjectW(bmp.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as _));
    let (w, h) = (b.bmWidth.max(0) as u32, b.bmHeight.unsigned_abs());
    let mut px = vec![0u8; w as usize * h as usize * 4];
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let dc = CreateCompatibleDC(None);
    let n = GetDIBits(dc, bmp, 0, h, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(bmp.into());
    // Helt tomt bilde betyr at skallet ikke hadde noe likevel.
    if n == 0 || w == 0 || px.iter().all(|b| *b == 0) {
        return Err(E_FAIL.into());
    }
    Ok(Pixels { w, h, px })
}

impl Thumbs {
    pub fn start(notify: HWND, msg: u32) -> Thumbs {
        let (ask, rx) = channel::<String>();
        let done: Results = Default::default();
        let (d, n) = (done.clone(), notify.0 as isize);
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            // Stopper av seg selv når vinduet lukkes og `ask` forsvinner.
            for path in rx {
                let own = crate::scenes::find(&path).and_then(|m| crate::still::decode(m.picture, (480, 270)).ok());
                let made = own.or_else(|| shell(&path).ok()).or_else(|| {
                    if is_video(&path) { Video::thumbnail(&path, 640) } else { load(&path, (640, 360)) }.ok()
                });
                d.lock().unwrap().push((path, made));
                let _ = PostMessageW(Some(HWND(n as _)), msg, WPARAM(0), LPARAM(0));
            }
            CoUninitialize();
        });
        Thumbs { ask, done }
    }

    pub fn want(&self, path: &str) {
        let _ = self.ask.send(path.to_string());
    }
}
