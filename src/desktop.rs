use super::*;

#[cfg(windows)]
type Accept = unsafe extern "C" fn(*mut std::ffi::c_void, *const u16, usize);

#[cfg(windows)]
extern "C" {
    fn sm_downloads(paths: *mut std::ffi::c_void, accept: Accept) -> i32;
    fn sm_pick(mode: i32, title: *const u16, paths: *mut std::ffi::c_void, accept: Accept) -> i32;
    fn sm_paste_files(paths: *mut std::ffi::c_void, accept: Accept) -> i32;
    fn sm_packaged() -> i32;
    fn sm_redirected_input() -> i32;
}

#[cfg(windows)]
unsafe extern "C" fn accept(paths: *mut std::ffi::c_void, name: *const u16, len: usize) {
    use std::os::windows::ffi::OsStringExt;
    // The shell owns the string and calls synchronously on the caller's thread.
    let units = unsafe { std::slice::from_raw_parts(name, len) };
    unsafe { &mut *paths.cast::<Vec<PathBuf>>() }.push(std::ffi::OsString::from_wide(units).into());
}

pub(super) fn redirected_input() -> bool {
    #[cfg(windows)]
    unsafe {
        sm_redirected_input() != 0
    }
    #[cfg(not(windows))]
    {
        !std::io::stdin().is_terminal()
    }
}

pub(super) fn removable_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let mut paths = Vec::<PathBuf>::new();
        let hr = unsafe { sm_downloads(std::ptr::addr_of_mut!(paths).cast(), accept) };
        let dir = paths
            .pop()
            .filter(|p| p.is_absolute())
            .with_context(|| format!("Downloads / SeaMaestro · HRESULT {hr:08X}"))?;
        Ok(dir.join("SeaMaestro"))
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("Windows · Downloads")
    }
}

pub(super) fn packaged() -> bool {
    #[cfg(windows)]
    unsafe {
        sm_packaged() != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
pub(super) enum Picker {
    Files,
    Folders,
    Destination(&'static str),
}

#[cfg(windows)]
pub(super) fn pick(picker: Picker) -> Result<Vec<PathBuf>> {
    // A previous decoder may already have initialized the main thread as MTA.
    std::thread::Builder::new()
        .spawn(move || {
            let mut paths = Vec::<PathBuf>::new();
            let (mode, title) = match picker {
                Picker::Files => (0, None),
                Picker::Folders => (1, None),
                Picker::Destination(text) => {
                    (2, Some(text.encode_utf16().chain([0]).collect::<Vec<_>>()))
                }
            };
            let hr = unsafe {
                sm_pick(
                    mode,
                    title.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                    std::ptr::addr_of_mut!(paths).cast(),
                    accept,
                )
            };
            anyhow::ensure!(hr >= 0, "IFileOpenDialog · HRESULT {hr:08X}");
            Ok(paths)
        })?
        .join()
        .map_err(|_| anyhow::anyhow!("IFileOpenDialog"))?
}

#[cfg(windows)]
pub(super) fn pasted_files() -> Result<Vec<PathBuf>> {
    let mut paths = Vec::<PathBuf>::new();
    let hr = unsafe { sm_paste_files(std::ptr::addr_of_mut!(paths).cast(), accept) };
    anyhow::ensure!(hr >= 0, "Ctrl+C · HRESULT {hr:08X}");
    Ok(paths)
}

#[cfg(windows)]
pub(super) fn disk_space(folder: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            free: *mut u64,
            total: *mut u64,
            all_free: *mut u64,
        ) -> i32;
    }
    let dir = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let name: Vec<u16> = fs_path(dir).as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}
