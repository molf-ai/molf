//! A Mac app started from Finder, the Dock or at login gets no `LANG`: the
//! daemon it starts would hand every shell the C locale, where `ls` prints
//! a Cyrillic file name as question marks. Terminal.app, iTerm2 and Ghostty
//! derive it from the system's region; so does this, before any thread
//! exists to read the environment while it changes.

use std::ffi::CString;

use objc2_foundation::NSLocale;

const FALLBACK: &str = "en_US.UTF-8";

pub fn ensure() {
    if std::env::var_os("LANG").is_some_and(|lang| !lang.is_empty()) {
        return;
    }
    let lang = from_region().filter(|name| exists(name)).unwrap_or_else(|| FALLBACK.to_string());
    // SAFETY: the first thing `main` does, while the process has one thread.
    unsafe { std::env::set_var("LANG", lang) };
}

/// `ru_RU.UTF-8` from the region set in System Settings; `@` options such as
/// the calendar are not part of a POSIX locale name.
fn from_region() -> Option<String> {
    let identifier = NSLocale::currentLocale().localeIdentifier().to_string();
    let base = identifier.split('@').next()?;
    (!base.is_empty()).then(|| format!("{base}.UTF-8"))
}

/// Whether libc has this locale: `en_RU` is a region a person can pick and
/// no locale macOS ships.
fn exists(name: &str) -> bool {
    let Ok(name) = CString::new(name) else { return false };
    // SAFETY: `newlocale` reads the name and returns a locale we free at once.
    unsafe {
        let locale = libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        libc::freelocale(locale);
        true
    }
}
