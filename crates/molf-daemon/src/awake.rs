use std::sync::Mutex;

#[derive(Default)]
pub struct Awake(Mutex<Option<u32>>);

impl Awake {
    pub fn hold(&self, wanted: bool) {
        let mut held = self.0.lock().unwrap();
        match (wanted, *held) {
            (true, None) => *held = assert_awake(),
            (false, Some(id)) => {
                release(id);
                *held = None;
            }
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
mod power {
    use std::ffi::{CString, c_char, c_void};

    type CFStringRef = *const c_void;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> CFStringRef;
        fn CFRelease(object: *const c_void);
    }

    #[link(name = "IOKit", kind = "framework")]
    unsafe extern "C" {
        fn IOPMAssertionCreateWithName(kind: CFStringRef, level: u32, name: CFStringRef, id: *mut u32) -> i32;
        fn IOPMAssertionRelease(id: u32) -> i32;
    }

    const UTF8: u32 = 0x0800_0100;
    const LEVEL_ON: u32 = 255;

    fn cf(text: &str) -> CFStringRef {
        let text = CString::new(text).unwrap_or_default();
        unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) }
    }

    pub fn create() -> Option<u32> {
        let (kind, name) = (cf("PreventUserIdleSystemSleep"), cf("molf keeps the sessions a phone may reach"));
        let mut id = 0;
        let result = unsafe { IOPMAssertionCreateWithName(kind, LEVEL_ON, name, &mut id) };
        unsafe {
            CFRelease(kind);
            CFRelease(name);
        }
        (result == 0).then_some(id)
    }

    pub fn release(id: u32) {
        unsafe { IOPMAssertionRelease(id) };
    }
}

#[cfg(target_os = "macos")]
fn assert_awake() -> Option<u32> {
    let id = power::create();
    tracing::info!(held = id.is_some(), "keeping the Mac awake for a phone");
    id
}

#[cfg(target_os = "macos")]
fn release(id: u32) {
    tracing::info!("the Mac may sleep again");
    power::release(id);
}

#[cfg(not(target_os = "macos"))]
fn assert_awake() -> Option<u32> {
    None
}

#[cfg(not(target_os = "macos"))]
fn release(_: u32) {}
