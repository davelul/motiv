//! Starter ffmpeg og yt-dlp uten konsollvindu, og sørger for at de aldri blir liggende
//! igjen når Motiv er borte.

use crate::{log, sys};
use std::ffi::OsStr;
use std::io::{BufRead, BufReader};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::*;

/// `gentle`: lavere prioritet, så arbeidet ikke går ut over det du ellers gjør.
pub fn command(exe: impl AsRef<OsStr>, gentle: bool) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    const NO_WINDOW: u32 = 0x0800_0000;
    const BELOW_NORMAL: u32 = 0x0000_4000;
    c.creation_flags(NO_WINDOW | if gentle { BELOW_NORMAL } else { 0 });
    c
}

/// Windows avslutter alt i jobben når den lukkes: også det programmet selv har startet, og også
/// når Motiv krasjer.
struct Job(HANDLE);

impl Job {
    fn new() -> Option<Job> {
        unsafe {
            let j = Job(CreateJobObjectW(None, None).ok()?);
            let mut i = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(j.0, JobObjectExtendedLimitInformation, &i as *const _ as _, std::mem::size_of_val(&i) as u32).ok()?;
            Some(j)
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Kid(Child, Option<Job>);

impl Kid {
    fn end(&mut self) {
        let _ = self.0.kill();
        self.1 = None;
    }
}

impl Drop for Kid {
    fn drop(&mut self) {
        self.end();
        let _ = self.0.wait();
    }
}

pub struct Outcome {
    pub ok: bool,
    pub errors: String,
    /// Ga vi opp fordi den sto stille?
    pub stuck: bool,
}

/// Kjører til den er ferdig. `step` får hver linje den skriver, og None ellers flere ganger i
/// sekundet; svarer den false, gir vi opp. Gir None når `stop` ble satt.
pub fn run(mut c: Command, stop: &AtomicBool, mut step: impl FnMut(Option<&str>) -> bool) -> std::io::Result<Option<Outcome>> {
    let began = Instant::now();
    let mut kid = Kid(c.spawn()?, Job::new());
    let handle = HANDLE(kid.0.as_raw_handle() as _);
    // Uten dette kan Windows regne et program uten vindu som noe som ikke haster.
    unsafe { sys::throttle(handle, false) };
    if let Some(j) = &kid.1 {
        let _ = unsafe { AssignProcessToJobObject(j.0, handle) };
    }
    let err = kid.0.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let (mut r, mut b) = (BufReader::new(err), vec![]);
        let mut all: Vec<(f32, String)> = vec![];
        while r.read_until(b'\n', &mut b).is_ok_and(|n| n > 0) {
            if all.len() < 400 {
                all.push((began.elapsed().as_secs_f32(), String::from_utf8_lossy(&b).trim_end().to_string()));
            }
            b.clear();
        }
        all
    });
    let out = kid.0.stdout.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(out);
        let mut b = vec![];
        while r.read_until(b'\n', &mut b).is_ok_and(|n| n > 0) {
            if tx.send(String::from_utf8_lossy(&b).into_owned()).is_err() {
                return;
            }
            b.clear();
        }
    });
    let mut stuck = false;
    loop {
        let going = match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(l) => step(Some(l.trim())),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => step(None),
        };
        if stop.load(Relaxed) {
            return Ok(None);
        }
        if !going {
            stuck = true;
            kid.end();
            break;
        }
    }
    let ok = kid.0.wait().is_ok_and(|s| s.success()) && !stuck;
    // Har den startet andre programmer som lever videre, kan røret stå åpent. Da venter vi ikke.
    let end = Instant::now() + Duration::from_secs(2);
    while !errors.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    let lines = if errors.is_finished() { errors.join().unwrap_or_default() } else { vec![] };
    // Adressene er lange og personlige; de hører ikke hjemme i loggen.
    let fit = |l: &&(f32, String)| !l.1.contains("googlevideo") && !l.1.starts_with("[debug]") && !l.1.starts_with("  ");
    let slow = began.elapsed().as_secs() >= 8;
    for (at, l) in lines.iter().filter(fit).filter(|l| slow || !l.1.starts_with('[')).take(24) {
        log!("  [{at:.1} s] {}", l.chars().take(300).collect::<String>());
    }
    let errors: Vec<&str> = lines.iter().map(|l| l.1.as_str()).filter(|l| !l.starts_with("[debug]")).collect();
    Ok(Some(Outcome { ok, errors: errors.join("\n").trim().to_string(), stuck }))
}
