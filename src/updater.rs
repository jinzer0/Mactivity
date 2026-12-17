use std::{ffi::CString, os::unix::ffi::OsStrExt};

pub(super) struct Updater(unsafe extern "C" fn());

impl Updater {
    pub(super) fn load() -> Option<Self> {
        let executable = std::env::current_exe().ok()?;
        let macos = executable.parent()?;
        let contents = macos.parent()?;
        if macos.file_name()? != "MacOS"
            || contents.file_name()? != "Contents"
            || contents.parent()?.extension()? != "app"
        {
            return None;
        }

        let bridge = contents.join("Frameworks/MactivityUpdater.dylib");
        if !bridge.is_file() {
            return None;
        }
        let path = CString::new(bridge.as_os_str().as_bytes()).ok()?;

        // The signed bundle contains the only loadable bridge. Keep it loaded for
        // the lifetime of AppKit's process-wide Sparkle controller.
        unsafe {
            let handle = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if handle.is_null() {
                let error = libc::dlerror();
                if !error.is_null() {
                    eprintln!(
                        "Mactivity 업데이트를 시작할 수 없습니다: {}",
                        std::ffi::CStr::from_ptr(error).to_string_lossy()
                    );
                }
                return None;
            }
            let start = libc::dlsym(handle, c"mactivity_updater_start".as_ptr());
            let check = libc::dlsym(handle, c"mactivity_updater_check".as_ptr());
            if start.is_null() || check.is_null() {
                eprintln!("Mactivity 업데이트 인터페이스를 찾을 수 없습니다.");
                return None;
            }
            let start =
                std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn() -> bool>(start);
            let check = std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn()>(check);
            start().then_some(Self(check))
        }
    }

    pub(super) fn check(&self) {
        // GPUI dispatches the native menu action on the main thread.
        unsafe { (self.0)() }
    }
}
