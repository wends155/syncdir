//! Private Win32 startup operations. Standard handles obtained from the process
//! are borrowed. They may belong to the caller's files, pipes or console.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OutputStream {
    Stdout,
    Stderr,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsoleAttachment {
    Attached,
    AlreadyAttached,
    Unavailable,
}

pub(super) fn preserve_cli_streams<H: Copy + PartialEq>(
    mut get: impl FnMut(OutputStream) -> Option<H>,
    attach: impl FnOnce() -> ConsoleAttachment,
    open_output: impl FnOnce() -> Option<H>,
    mut set: impl FnMut(OutputStream, H),
) {
    let streams = [OutputStream::Stdout, OutputStream::Stderr];
    let previous = streams.map(&mut get);
    if previous.iter().all(Option::is_some) {
        return;
    }

    if attach() != ConsoleAttachment::Unavailable {
        // STARTF_USESTDHANDLES can leave a missing slot after attachment.
        let missing = streams.map(|stream| get(stream).is_none());
        if missing.contains(&true)
            && let Some(handle) = open_output()
        {
            for (stream, _) in streams
                .into_iter()
                .zip(missing)
                .filter(|&(_, missing)| missing)
            {
                set(stream, handle);
            }
        }
    }
    for (stream, original) in streams.into_iter().zip(previous) {
        if let Some(handle) = original
            && get(stream) != original
        {
            set(stream, handle);
        }
    }
}

#[cfg(windows)]
mod native {
    use super::{ConsoleAttachment, OutputStream, preserve_cli_streams};
    use crate::NoticeKind;
    use std::ffi::{OsStr, c_void};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;

    type Handle = *mut c_void;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_ALREADY_EXISTS: u32 = 183;
    const INVALID_HANDLE_VALUE: Handle = -1_isize as Handle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(stream: u32) -> Handle;
        fn SetStdHandle(stream: u32, handle: Handle) -> i32;
        fn GetFileType(handle: Handle) -> u32;
        fn AttachConsole(process_id: u32) -> i32;
        fn GetLastError() -> u32;
        fn SetLastError(error: u32);
        fn CreateMutexW(attributes: *const c_void, initial_owner: i32, name: *const u16) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: Handle, text: *const u16, title: *const u16, flags: u32) -> i32;
    }

    impl OutputStream {
        fn id(self) -> u32 {
            match self {
                Self::Stdout => (-11_i32) as u32,
                Self::Stderr => (-12_i32) as u32,
            }
        }
    }

    fn standard_handle(stream: OutputStream) -> Option<Handle> {
        // SAFETY: These calls only inspect process-owned handle slots. GetFileType
        // can return zero for a valid handle with no known type if no error is set.
        unsafe {
            let handle = GetStdHandle(stream.id());
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                return None;
            }
            SetLastError(0);
            (GetFileType(handle) != 0 || GetLastError() == 0).then_some(handle)
        }
    }

    fn set_standard_handle(stream: OutputStream, handle: Handle) {
        // SAFETY: The handle was validated by standard_handle or is borrowed
        // from an open File. SetStdHandle does not take ownership of it.
        unsafe { SetStdHandle(stream.id(), handle) };
    }

    pub(crate) fn prepare_cli_output() -> Option<File> {
        let mut console = None;
        preserve_cli_streams(
            standard_handle,
            || {
                // SAFETY: ATTACH_PARENT_PROCESS is the documented parent sentinel.
                if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) } != 0 {
                    ConsoleAttachment::Attached
                } else if io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED) {
                    ConsoleAttachment::AlreadyAttached
                } else {
                    ConsoleAttachment::Unavailable
                }
            },
            || {
                // GetConsoleMode needs read access. Rust uses it to distinguish
                // the console's Unicode output path from byte-oriented streams.
                console = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open("CONOUT$")
                    .ok();
                // The CLI keeps this handle alive until it flushes both streams.
                console.as_ref().map(AsRawHandle::as_raw_handle)
            },
            set_standard_handle,
        );
        console
    }

    pub(crate) struct SingleInstanceGuard(Handle);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            // SAFETY: This guard owns the non-null handle returned by CreateMutexW.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub(crate) fn acquire_single_instance_mutex() -> io::Result<Option<SingleInstanceGuard>> {
        let name = wide("Local\\syncdir_single_instance");
        // SAFETY: name is a valid terminated UTF-16 string. No mutex ownership
        // is requested. The named object's existence serves as the instance guard.
        unsafe {
            let handle = CreateMutexW(ptr::null(), 0, name.as_ptr());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let existed = GetLastError() == ERROR_ALREADY_EXISTS;
            let guard = SingleInstanceGuard(handle);
            Ok((!existed).then_some(guard))
        }
    }

    fn wide(value: &str) -> Vec<u16> {
        OsStr::new(value).encode_wide().chain(Some(0)).collect()
    }

    pub(crate) fn notify(kind: NoticeKind, message: &str) {
        let title = wide("syncdir");
        let text = wide(message);
        let icon = match kind {
            NoticeKind::Info => 0x40,  // MB_ICONINFORMATION
            NoticeKind::Error => 0x10, // MB_ICONERROR
        };
        // SAFETY: The title and text are terminated UTF-16 buffers kept alive
        // for the synchronous call. The dialog has no owner window.
        unsafe { MessageBoxW(ptr::null_mut(), text.as_ptr(), title.as_ptr(), icon) };
    }
}

#[cfg(windows)]
pub(crate) use native::{acquire_single_instance_mutex, notify, prepare_cli_output};
