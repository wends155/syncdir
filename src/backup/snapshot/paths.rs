use super::{Spec, fs};
use crate::sync::path_safety::{is_reparse_or_symlink_meta, is_safe_relative_path};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

pub(super) const METADATA: &str = ".syncdir";

pub(super) fn component(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && !text.contains(['/', '\\', '\0'])
        && !text.chars().any(|ch| ch.is_ascii_control())
        && text.encode_utf16().count() <= 255
        && is_safe_relative_path(Path::new(text))
        && text.split_once('.').is_none_or(|(stem, _)| {
            // Win32 also ignores spaces between a device name and its extension.
            let trimmed = stem.trim_end_matches(' ');
            trimmed == stem || trimmed.is_empty() || is_safe_relative_path(Path::new(trimmed))
        })
}

pub(super) fn relative(text: &str) -> Result<PathBuf, String> {
    if text.is_empty()
        || text.encode_utf16().count() > 1024
        || text.split('/').any(|part| !component(part))
    {
        return Err(format!("blocked: unsafe relative path {text:?}"));
    }
    Ok(text.split('/').collect())
}

pub(super) fn published_relative(text: &str) -> Result<PathBuf, String> {
    if text
        .split('/')
        .any(|part| part.eq_ignore_ascii_case(METADATA) || part.eq_ignore_ascii_case("Archive"))
    {
        return Err("blocked: snapshot path uses a reserved directory".into());
    }
    relative(text)
}

pub(super) fn expand(spec: &Spec<'_>, at: &DateTime<Local>) -> Result<String, String> {
    let computer = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Computer".into());
    let source = spec.source.file_name().and_then(OsStr::to_str);
    let date_tokens = [
        ("year", "%Y"),
        ("YYYY", "%Y"),
        ("YY", "%y"),
        ("month_name", "%B"),
        ("month_short", "%b"),
        ("MM", "%m"),
        ("DD", "%d"),
        ("HH", "%H"),
        ("mm", "%M"),
        ("ss", "%S"),
        ("weekday", "%A"),
    ];

    let parts: Result<Vec<_>, _> = spec
        .pattern
        .split(['/', '\\'])
        .map(|part| {
            let mut expanded = String::new();
            let mut remainder = part;
            while let Some((literal, after)) = remainder.split_once('{') {
                if literal.contains('}') {
                    return Err("blocked: unmatched closing brace in folder_pattern".to_owned());
                }
                expanded.push_str(literal);
                let (token, rest) = after
                    .split_once('}')
                    .ok_or_else(|| "blocked: unclosed token in folder_pattern".to_owned())?;
                let value = match token {
                    "source_name" => source
                        .ok_or("blocked: source has no representable folder name")?
                        .to_owned(),
                    "job_name" => spec.job_name.to_owned(),
                    "computer_name" => computer.clone(),
                    _ => match date_tokens.iter().find(|(name, _)| *name == token) {
                        Some((_, format)) => at.format(format).to_string(),
                        None => {
                            return Err(format!(
                                "blocked: unknown folder_pattern token {{{token}}}"
                            ));
                        }
                    },
                };
                if !component(&value) {
                    return Err(format!(
                        "blocked: folder_pattern token {{{token}}} is not a safe component"
                    ));
                }
                expanded.push_str(&value);
                remainder = rest;
            }
            if remainder.contains('}') {
                return Err("blocked: unmatched closing brace in folder_pattern".to_owned());
            }
            expanded.push_str(remainder);
            Ok(expanded)
        })
        .collect();
    let expanded = parts?.join("/");
    published_relative(&expanded)?;
    Ok(expanded)
}

pub(super) fn metadata(path: &Path) -> io::Result<Metadata> {
    let data = fs::symlink_metadata(path)?;
    if is_reparse_or_symlink_meta(&data) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("reparse point at {}", path.display()),
        ));
    }
    Ok(data)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(in crate::backup) struct Identity {
    volume: u64,
    file: [u8; 16],
}

pub(in crate::backup) struct Directory {
    _pin: File,
    pub(in crate::backup) identity: Identity,
}

pub(in crate::backup) fn directory(path: &Path) -> io::Result<Directory> {
    #[cfg(test)]
    super::test_hooks::check(super::test_hooks::Event::DirectoryOpen(path))?;
    if !metadata(path)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "expected a directory",
        ));
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // BACKUP_SEMANTICS permits directory opens. OPEN_REPARSE_POINT
        // prevents following a reparse point that races the metadata check.
        options.share_mode(3).custom_flags(0x0220_0000);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    if !opened.is_dir() || is_reparse_or_symlink_meta(&opened) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "directory changed during open",
        ));
    }
    Ok(Directory {
        identity: identity(&file, &opened)?,
        _pin: file,
    })
}

pub(in crate::backup) fn ancestors(path: &Path) -> io::Result<Vec<Directory>> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not absolute",
        ));
    }
    let parents: Vec<_> = path.ancestors().filter(|p| p.is_absolute()).collect();
    parents.into_iter().rev().map(directory).collect()
}

pub(super) fn read_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3).custom_flags(0x0020_0000);
    }
    let file = options.open(path)?;
    let data = file.metadata()?;
    if !data.is_file() || is_reparse_or_symlink_meta(&data) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular non-reparse file",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn identity(file: &File, _: &Metadata) -> io::Result<Identity> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    struct FileId {
        volume: u64,
        file: [u8; 16],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            file: *mut c_void,
            class: i32,
            info: *mut FileId,
            size: u32,
        ) -> i32;
    }

    let mut data = FileId {
        volume: 0,
        file: [0; 16],
    };
    // SAFETY: The handle is borrowed for the call and data is writable FILE_ID_INFO storage.
    if unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            18,
            &mut data,
            size_of::<FileId>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if data.file == [0; 16] {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "storage returned an empty file identity",
        ));
    }
    Ok(Identity {
        volume: data.volume,
        file: data.file,
    })
}

#[cfg(unix)]
fn identity(_: &File, data: &Metadata) -> io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let mut file = [0; 16];
    file[..8].copy_from_slice(&data.ino().to_le_bytes());
    Ok(Identity {
        volume: data.dev(),
        file,
    })
}

#[cfg(windows)]
pub(super) fn require_ordinary_streams(path: &Path) -> io::Result<()> {
    use std::ffi::c_void;
    #[repr(C)]
    struct StreamData {
        size: i64,
        name: [u16; 296],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FindFirstStreamW(
            path: *const u16,
            level: i32,
            data: *mut StreamData,
            flags: u32,
        ) -> *mut c_void;
        fn FindNextStreamW(handle: *mut c_void, data: *mut StreamData) -> i32;
        fn FindClose(handle: *mut c_void) -> i32;
    }
    struct Search(*mut c_void);
    impl Drop for Search {
        fn drop(&mut self) {
            // SAFETY: Search owns a successful FindFirstStreamW handle.
            unsafe { FindClose(self.0) };
        }
    }
    let wide = windows_path(path);
    let mut data = StreamData {
        size: 0,
        name: [0; 296],
    };
    // SAFETY: wide is NUL terminated and data is writable WIN32_FIND_STREAM_DATA.
    let handle = unsafe { FindFirstStreamW(wide.as_ptr(), 0, &mut data, 0) };
    if handle == (-1_isize as *mut c_void) {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(38) {
            Ok(())
        } else {
            Err(error)
        };
    }
    let search = Search(handle);
    let ordinary: Vec<u16> = "::$DATA".encode_utf16().collect();
    loop {
        let end = data
            .name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(data.name.len());
        if data.name[..end] != ordinary {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("named stream on {}", path.display()),
            ));
        }
        // SAFETY: search owns the live enumeration handle and data remains writable.
        if unsafe { FindNextStreamW(search.0, &mut data) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(38) {
                Ok(())
            } else {
                Err(error)
            };
        }
    }
}

#[cfg(windows)]
fn windows_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut units: Vec<_> = path
        .as_os_str()
        .encode_wide()
        .map(|unit| if unit == 47 { 92 } else { unit })
        .collect();
    if !units.starts_with(&[92, 92, 63, 92]) {
        let mut extended = vec![92, 92, 63, 92]; // Verbatim path prefix.
        if units.starts_with(&[92, 92]) {
            extended.extend([85, 78, 67, 92]); // UNC prefix.
            extended.extend_from_slice(&units[2..]);
        } else {
            extended.extend_from_slice(&units);
        }
        units = extended;
    }
    units.push(0);
    units
}

#[cfg(not(windows))]
pub(super) fn require_ordinary_streams(_: &Path) -> io::Result<()> {
    Ok(())
}

pub(super) fn create_or_open_directory(path: &Path) -> io::Result<Directory> {
    match fs::create_dir(path) {
        Ok(()) => directory(path),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => directory(path),
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
pub(super) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    let from = windows_path(from);
    let to = windows_path(to);
    // SAFETY: Both pointers refer to terminated UTF-16 paths kept alive through
    // the call. WRITE_THROUGH alone does not allow replacement or cross-volume copy.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 8) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(super) fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    use std::ffi::{CString, c_char};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn renameat2(
            from_dir: i32,
            from: *const c_char,
            to_dir: i32,
            to: *const c_char,
            flags: u32,
        ) -> i32;
    }
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both C strings remain live and AT_FDCWD resolves absolute paths.
    if unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn rename_exclusive(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "no exclusive rename backend",
    ))
}
