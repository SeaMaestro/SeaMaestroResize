//! Resolve untrusted SVG names below the directory selected by the caller.
use std::fs::File;
use std::path::{Component, Path};

fn relative(href: &str) -> Option<&Path> {
    let path = Path::new(href);
    if href.contains(['\\', ':', '\0']) || href.ends_with('/') {
        return None;
    }
    for part in path.components() {
        match part {
            Component::Normal(s) if !s.to_str()?.ends_with([' ', '.']) => {}
            Component::CurDir => {}
            _ => return None,
        }
    }
    path.file_name()?;
    Some(path)
}

pub(super) fn open(base: &Path, href: &str) -> Option<File> {
    let path = relative(href)?;
    let base = if base.as_os_str().is_empty() {
        Path::new(".")
    } else {
        base
    };
    let mut dir = rooted::directory(base)?;
    // The OS sees exactly one name per open, relative to the verified
    // directory handle. Renaming a parent cannot redirect a later open.
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        if let Component::Normal(name) = part {
            dir = rooted::child(&dir, name, parts.peek().is_none())?;
        }
    }
    dir.metadata().ok()?.is_file().then_some(dir)
}

#[cfg(windows)]
mod rooted {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Prefix;
    use std::ptr::{null, null_mut};
    use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
    use windows_sys::Wdk::Storage::FileSystem::{
        NtCreateFile, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
        FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    };
    use windows_sys::Win32::Foundation::{OBJ_CASE_INSENSITIVE, UNICODE_STRING};
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

    const DIR_ACCESS: u32 = FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

    fn checked(file: File) -> Option<File> {
        if file.metadata().ok()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
            // SAFETY: the file owns the handle and the output matches FileAttributeTagInfo.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileAttributeTagInfo,
                    (&mut info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                    size_of_val(&info) as u32,
                )
            };
            // IsReparseTagNameSurrogate includes symlinks and junctions, but
            // excludes ordinary Cloud Files placeholders.
            if ok == 0 || info.ReparseTag & 0x2000_0000 != 0 {
                return None;
            }
        }
        Some(file)
    }

    pub(super) fn directory(base: &Path) -> Option<File> {
        let path = std::path::absolute(base).ok()?;
        let Component::Prefix(prefix) = path.components().next()? else {
            return None;
        };
        if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
            return None;
        }
        checked(
            File::options()
                .access_mode(DIR_ACCESS)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(path)
                .ok()?,
        )
    }

    pub(super) fn child(parent: &File, name: &OsStr, last: bool) -> Option<File> {
        let mut wide: Vec<_> = name.encode_wide().collect();
        let length = u16::try_from(wide.len().checked_mul(2)?).ok()?;
        let component = UNICODE_STRING {
            Buffer: wide.as_mut_ptr(),
            Length: length,
            MaximumLength: length,
        };
        let attr = OBJECT_ATTRIBUTES {
            Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
            RootDirectory: parent.as_raw_handle(),
            ObjectName: &component,
            Attributes: OBJ_CASE_INSENSITIVE,
            ..Default::default()
        };
        let mut handle = null_mut();
        let mut ios = IO_STATUS_BLOCK::default();
        let (access, kind) = if last {
            (FILE_GENERIC_READ, FILE_NON_DIRECTORY_FILE)
        } else {
            (DIR_ACCESS, FILE_DIRECTORY_FILE)
        };
        // SAFETY: synchronous FILE_OPEN only. All buffers and the borrowed
        // parent remain live. On success ownership transfers to File once.
        unsafe {
            let status = NtCreateFile(
                &mut handle,
                access,
                &attr,
                &mut ios,
                null(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                FILE_OPEN,
                FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT | kind,
                null(),
                0,
            );
            if status < 0 || handle.is_null() {
                return None;
            }
            checked(File::from_raw_handle(handle))
        }
    }
}

#[cfg(unix)]
mod rooted {
    use super::*;
    use std::ffi::{CString, OsStr};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    pub(super) fn directory(base: &Path) -> Option<File> {
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(base)
            .ok()
    }

    pub(super) fn child(parent: &File, name: &OsStr, last: bool) -> Option<File> {
        let name = CString::new(name.as_bytes()).ok()?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | if last {
                libc::O_NONBLOCK
            } else {
                libc::O_DIRECTORY
            };
        // SAFETY: borrowed directory and NUL-terminated component live through openat.
        unsafe {
            let fd = libc::openat(parent.as_raw_fd(), name.as_ptr(), flags);
            (fd >= 0).then(|| File::from_raw_fd(fd))
        }
    }
}

#[test]
fn audit4_svg_names_are_relative_before_io() {
    for bad in [
        "",
        ".",
        "..",
        "./../x",
        "a/../b",
        "/root",
        "C:x",
        "d:/a",
        "x:y",
        "//host/share",
        "a\\b",
        "b\0c",
        "https://host/a",
        ".. /x",
    ] {
        assert!(relative(bad).is_none(), "{bad:?}");
    }
    assert!(relative("./assets/лист 1.png").is_some());
}
