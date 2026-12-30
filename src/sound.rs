//! Menylyder: korte, dempede toner som av en liten marimba. De lages her når de trengs
//! første gang, og spilles fra en egen tråd så et klikk aldri må vente på lydkortet.

use crate::sys::proc;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Sound {
    /// Bytte av side. Tonen følger plassen i menyen.
    Turn(u8),
    /// Et valg
    Pick,
    On,
    Off,
    /// En ny bakgrunn: rammene åpner seg
    Open,
    /// Noe ble fjernet
    Gone,
}

const RATE: u32 = 44100;

/// (tonehøyde i Hz, start i sekunder, hvor fort den dør ut, styrke)
fn notes(s: Sound) -> Vec<(f32, f32, f32, f32)> {
    // Pentatont, så alt klinger sammen uansett rekkefølge
    const SCALE: [f32; 6] = [392.0, 440.0, 523.25, 587.33, 659.25, 783.99];
    match s {
        Sound::Turn(i) => vec![(SCALE[i as usize % 6], 0.0, 0.055, 0.8)],
        Sound::Pick => vec![(587.33, 0.0, 0.028, 0.6)],
        Sound::On => vec![(523.25, 0.0, 0.035, 0.55), (783.99, 0.055, 0.050, 0.65)],
        Sound::Off => vec![(659.25, 0.0, 0.035, 0.50), (440.0, 0.055, 0.050, 0.60)],
        Sound::Open => vec![(392.0, 0.0, 0.080, 0.50), (523.25, 0.040, 0.085, 0.50), (659.25, 0.080, 0.110, 0.55)],
        Sound::Gone => vec![(329.63, 0.0, 0.045, 0.65), (246.94, 0.060, 0.075, 0.75)],
    }
}

/// Lager en WAV-fil i minnet. `level` er høyeste utslag, 0 til 1.
pub fn wav(s: Sound, level: f32) -> Vec<u8> {
    let notes = notes(s);
    let secs = notes.iter().map(|n| n.1 + n.2 * 7.0).fold(0.0, f32::max);
    let n = (secs * RATE as f32) as usize;
    let mut out = vec![0.0f32; n];
    for (hz, at, fade, amp) in notes {
        let from = (at * RATE as f32) as usize;
        for (i, o) in out[from..].iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            // Fire millisekunder myk start, ellers knepper det.
            let rise = (t / 0.004).min(1.0);
            let rise = rise * rise * (3.0 - 2.0 * rise);
            let w = std::f32::consts::TAU * hz * t;
            let tone = w.sin() * (-t / fade).exp() + 0.16 * (w * 3.93).sin() * (-t / (fade * 0.22)).exp();
            *o += tone * amp * rise;
        }
    }
    let top = out.iter().fold(1e-6f32, |a, v| a.max(v.abs()));
    let tail = (RATE / 100) as usize;
    let mut d = Vec::with_capacity(44 + n * 2);
    let size = (n * 2) as u32;
    d.extend(b"RIFF");
    d.extend((36 + size).to_le_bytes());
    d.extend(b"WAVEfmt ");
    d.extend(16u32.to_le_bytes());
    d.extend([1, 0, 1, 0]);
    d.extend(RATE.to_le_bytes());
    d.extend((RATE * 2).to_le_bytes());
    d.extend([2, 0, 16, 0]);
    d.extend(b"data");
    d.extend(size.to_le_bytes());
    for (i, v) in out.iter().enumerate() {
        let end = ((n - i) as f32 / tail as f32).min(1.0);
        d.extend(((v / top * level * end * 32767.0) as i16).to_le_bytes());
    }
    d
}

pub struct Speaker(Sender<(Sound, u32)>);

impl Speaker {
    pub fn start() -> Speaker {
        let (send, get) = channel::<(Sound, u32)>();
        std::thread::spawn(move || {
            type Play = unsafe extern "system" fn(*const u8, usize, u32) -> i32;
            const FROM_MEMORY: u32 = 4;
            const ASYNC: u32 = 1;
            const NO_DEFAULT: u32 = 2;
            let mut made: HashMap<(Sound, u32), &'static [u8]> = HashMap::new();
            let Ok(play) = (unsafe { proc::<Play>("winmm.dll", b"PlaySoundW\0") }) else { return };
            while let Ok((s, volume)) = get.recv() {
                // Windows leser fra minnet mens lyden spiller, så den må få ligge.
                let w = *made.entry((s, volume)).or_insert_with(|| Vec::leak(wav(s, if volume > 1 { 0.16 } else { 0.06 })));
                unsafe { play(w.as_ptr(), 0, FROM_MEMORY | ASYNC | NO_DEFAULT) };
            }
        });
        Speaker(send)
    }

    /// `volume`: 0 av, 1 lav, 2 vanlig
    pub fn play(&self, s: Sound, volume: u32) {
        if volume > 0 {
            let _ = self.0.send((s, volume));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_short_soft_and_start_and_end_in_silence() {
        for s in [Sound::Turn(0), Sound::Turn(5), Sound::Pick, Sound::On, Sound::Off, Sound::Open, Sound::Gone] {
            let w = wav(s, 0.06);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(u32::from_le_bytes(w[4..8].try_into().unwrap()) as usize, w.len() - 8);
            assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize, w.len() - 44);
            let v: Vec<i16> = w[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let top = v.iter().map(|x| x.unsigned_abs()).max().unwrap();
            assert!((1900..=1970).contains(&top), "{s:?}: {top}");
            assert!(v[0].abs() < 5 && v[v.len() - 1].abs() < 5);
            // Ingen sprang som høres ut som knepp
            let jump = v.windows(2).map(|p| (p[1] as i32 - p[0] as i32).abs()).max().unwrap();
            assert!(jump < 500, "{s:?}: sprang {jump}");
            assert!((v.len() as f32) < RATE as f32 * 0.9, "{s:?} er for lang");
        }
    }
}
