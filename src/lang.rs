//! Språk: norsk og engelsk. Begge tekstene står ved siden av hverandre der de brukes.

use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);

pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

pub fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

/// Velger tekst etter språket. Med flere argumenter virker den som `format!`.
#[macro_export]
macro_rules! t {
    ($no:literal, $en:literal) => {
        if $crate::lang::english() { $en } else { $no }
    };
    ($no:literal, $en:literal, $($a:tt)*) => {
        if $crate::lang::english() { format!($en, $($a)*) } else { format!($no, $($a)*) }
    };
}

/// Desimaltegnet på språket.
pub fn decimal(s: String) -> String {
    if english() { s } else { s.replace('.', ",") }
}

pub fn percent(v: f32) -> String {
    t!("{v:.0} %", "{v:.0}%",)
}

/// Er Windows på norsk? Ellers begynner vi på engelsk.
pub fn windows_is_norwegian() -> bool {
    type F = unsafe extern "system" fn() -> u16;
    const NORWEGIAN: u16 = 0x14;
    unsafe { crate::sys::proc::<F>("kernel32.dll", b"GetUserDefaultUILanguage\0").is_ok_and(|f| f() & 0x3FF == NORWEGIAN) }
}
