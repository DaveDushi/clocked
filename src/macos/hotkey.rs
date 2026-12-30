//! Application-scoped Carbon event handler for the system-wide ⌃⌥P shortcut.
use std::ffi::c_void;
use std::ptr::{null_mut, NonNull};

type Handle = *mut c_void;
type Handler = unsafe extern "C" fn(Handle, Handle, Handle) -> i32;

#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct HotKeyId {
    signature: u32,
    id: u32,
}
#[repr(C)]
struct Kind {
    class: u32,
    kind: u32,
}

const PROJECTS: HotKeyId = HotKeyId {
    signature: u32::from_be_bytes(*b"Clkd"),
    id: 1,
};
const PRESSED: Kind = Kind {
    class: u32::from_be_bytes(*b"keyb"),
    kind: 5,
};
const CONTROL_OPTION: u32 = (1 << 12) | (1 << 11);
const KEY_P: u32 = 35;

#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn GetApplicationEventTarget() -> Handle;
    fn InstallEventHandler(
        target: Handle,
        handler: Handler,
        count: usize,
        kinds: *const Kind,
        data: Handle,
        out: *mut Handle,
    ) -> i32;
    fn RemoveEventHandler(handler: Handle) -> i32;
    fn RegisterEventHotKey(
        key: u32,
        mods: u32,
        id: HotKeyId,
        target: Handle,
        options: u32,
        out: *mut Handle,
    ) -> i32;
    fn UnregisterEventHotKey(key: Handle) -> i32;
    fn GetEventParameter(
        event: Handle,
        name: u32,
        kind: u32,
        actual: *mut u32,
        size: usize,
        used: *mut usize,
        value: *mut HotKeyId,
    ) -> i32;
}

unsafe extern "C" fn pressed(_: Handle, event: Handle, _: Handle) -> i32 {
    let mut id = HotKeyId {
        signature: 0,
        id: 0,
    };
    let status = GetEventParameter(
        event,
        u32::from_be_bytes(*b"----"),
        u32::from_be_bytes(*b"hkid"),
        null_mut(),
        size_of::<HotKeyId>(),
        null_mut(),
        &mut id,
    );
    if status != 0 || id != PROJECTS {
        return -9874;
    }
    super::panel::shortcut();
    0
}

pub struct Hotkey {
    handler: NonNull<c_void>,
    key: NonNull<c_void>,
}

impl Hotkey {
    pub fn register() -> Option<Self> {
        if crate::paths::isolated() {
            return None;
        }
        unsafe {
            let target = GetApplicationEventTarget();
            let mut handler = null_mut();
            if InstallEventHandler(target, pressed, 1, &PRESSED, null_mut(), &mut handler) != 0 {
                return None;
            }
            let handler = NonNull::new(handler)?;
            let mut key = null_mut();
            let status = RegisterEventHotKey(KEY_P, CONTROL_OPTION, PROJECTS, target, 0, &mut key);
            if status != 0 {
                crate::logln!("couldn't register ⌃⌥P: {status}");
                RemoveEventHandler(handler.as_ptr());
                return None;
            }
            Some(Self {
                handler,
                key: NonNull::new(key)?,
            })
        }
    }
}
impl Drop for Hotkey {
    fn drop(&mut self) {
        unsafe {
            UnregisterEventHotKey(self.key.as_ptr());
            RemoveEventHandler(self.handler.as_ptr());
        }
    }
}
