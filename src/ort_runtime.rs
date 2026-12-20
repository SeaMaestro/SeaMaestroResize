use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

const ONNX_DLL: &[u8] = include_bytes!(env!("SEAMAESTRO_ORT_DLL"));
const DML_DLL: &[u8] = include_bytes!(env!("SEAMAESTRO_DML_DLL"));
const SHARED_DLL: &[u8] = include_bytes!(env!("SEAMAESTRO_ORT_SHARED_DLL"));

const ONNX_NAME: &str = "onnxruntime.dll";
const DML_NAME: &str = "DirectML.dll";
const SHARED_NAME: &str = "onnxruntime_providers_shared.dll";

const LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR: u32 = 0x0000_0100;
const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
const LOAD_LIBRARY_SEARCH_DEFAULT_DIRS: u32 = 0x0000_1000;
const LOAD_LIBRARY_SEARCH_USER_DIRS: u32 = 0x0000_0400;

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(file: *const u16, file_handle: *mut core::ffi::c_void, flags: u32) -> *mut core::ffi::c_void;
    fn FreeLibrary(module: *mut core::ffi::c_void) -> i32;
    fn GetProcAddress(module: *mut core::ffi::c_void, name: *const core::ffi::c_char) -> *mut core::ffi::c_void;
    fn AddDllDirectory(path: *const u16) -> *mut core::ffi::c_void;
    fn SetDefaultDllDirectories(flags: u32) -> i32;
}

fn wide(path: &Path) -> Vec<u16> {
    OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn files() -> [(&'static str, &'static [u8]); 3] {
    [
        (ONNX_NAME, ONNX_DLL),
        (DML_NAME, DML_DLL),
        (SHARED_NAME, SHARED_DLL),
    ]
}

fn fingerprint(bytes: &[u8]) -> (u32, usize) {
    (crc32fast::hash(bytes), bytes.len())
}

fn matches_exactly(on_disk: &[u8], embedded: &[u8]) -> bool {
    on_disk == embedded
}

fn base_dir() -> Result<PathBuf> {
    if let Ok(dir) = std::env::var("SEAMAESTRO_RUNTIME_DIR") {
        if !dir.trim().is_empty() {
            return Ok(PathBuf::from(dir));
        }
    }
    let local = std::env::var("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("SeaMaestro"))
}

pub(crate) fn dir_key() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let mut key = String::new();
        for (_, bytes) in files() {
            let (crc, len) = fingerprint(bytes);
            key.push_str(&format!("{:08x}{:08x}", crc, len));
        }
        key
    })
}

pub(crate) fn runtime_dir() -> Result<PathBuf> {
    let dir = base_dir()?.join("ort").join(dir_key());
    let probe = crate::fs_path(&dir.join(SHARED_NAME));
    Ok(probe.parent().unwrap_or(&dir).to_path_buf())
}

fn present_verified(dir: &Path) -> bool {
    files()
        .iter()
        .all(|(name, bytes)| on_disk_matches(&dir.join(name), bytes))
}

fn on_disk_matches(path: &Path, bytes: &[u8]) -> bool {
    fs::read(path)
        .map(|on_disk| matches_exactly(&on_disk, bytes))
        .unwrap_or(false)
}

fn matches_embedded(dir: &Path) -> bool {
    files()
        .iter()
        .all(|(name, bytes)| on_disk_matches(&dir.join(name), bytes))
}

fn write_verified(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let target = dir.join(name);
    let temp = dir.join(format!("{}.tmp.{}", name, fastrand::u64(..)));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .with_context(|| format!("cannot create {}", temp.display()))?;
    file.write_all(bytes).with_context(|| format!("cannot write {}", temp.display()))?;
    drop(file);
    let written = fs::read(&temp).with_context(|| format!("cannot read back {}", temp.display()))?;
    if !matches_exactly(&written, bytes) {
        let _ = fs::remove_file(&temp);
        bail!(
            "runtime file {} did not survive the write ({} bytes on disk, {} embedded)",
            name,
            written.len(),
            bytes.len()
        );
    }
    match fs::rename(&temp, &target) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            if on_disk_matches(&target, bytes) {
                Ok(())
            } else {
                Err(err).with_context(|| format!("cannot move {} into place", target.display()))
            }
        }
    }
}

fn extract_all(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    if matches_embedded(dir) {
        return Ok(());
    }
    eprintln!(
        "{}",
        crate::msg()
            .note_unpacking_runtime
            .replacen("{}", &dir.display().to_string(), 1)
    );
    for (name, bytes) in files() {
        write_verified(dir, name, bytes)?;
    }
    Ok(())
}

/// A directory under our runtime root is ours only when its name is the hex key built by `dir_key`.
/// The key length is passed in because `dir_key` hashes the embedded runtime (tens of megabytes) and
/// must never be recomputed once per directory entry. Anything else there is somebody else's and is
/// not removed.
fn is_key_dir_name(name: &str, key_len: usize) -> bool {
    name.len() == key_len && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn cleanup_other_versions(dir: &Path, keep: &str) {
    let overridden = std::env::var("SEAMAESTRO_RUNTIME_DIR").is_ok_and(|v| !v.trim().is_empty());
    if overridden {
        return;
    }
    let key_len = dir_key().len();
    if let Some(root) = dir.parent() {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if path.is_dir() && name != keep && is_key_dir_name(&name, key_len) {
                    let _ = fs::remove_dir_all(&path);
                }
            }
        }
    }
}

const MARKER_NAME: &str = ".verified";

fn force_verify() -> bool {
    std::env::var("SEAMAESTRO_RUNTIME_VERIFY")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false)
}

/// Marker content: the key plus length and mtime (ns) of every unpacked file. It is written only after
/// a full byte-for-byte verification, so a matching marker lets later runs skip reading tens of MB.
fn marker_content(dir: &Path) -> Option<String> {
    let mut out = format!("{}\n", dir_key());
    for (name, bytes) in files() {
        let meta = fs::metadata(dir.join(name)).ok()?;
        if meta.len() != bytes.len() as u64 {
            return None;
        }
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        out.push_str(&format!("{} {} {}\n", name, meta.len(), mtime));
    }
    Some(out)
}

fn marker_ok(dir: &Path) -> bool {
    match (marker_content(dir), fs::read_to_string(dir.join(MARKER_NAME))) {
        (Some(expected), Ok(found)) => expected == found,
        _ => false,
    }
}

fn write_marker(dir: &Path) {
    if let Some(content) = marker_content(dir) {
        let _ = fs::write(dir.join(MARKER_NAME), content);
    }
}

extern "system" {
    fn CreateMutexW(attrs: *mut core::ffi::c_void, initial_owner: i32, name: *const u16) -> *mut core::ffi::c_void;
    fn WaitForSingleObject(handle: *mut core::ffi::c_void, millis: u32) -> u32;
    fn ReleaseMutex(handle: *mut core::ffi::c_void) -> i32;
    fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
}

/// Named kernel mutex serialising extraction between concurrent processes (released on drop).
struct ExtractLock(*mut core::ffi::c_void);

impl ExtractLock {
    fn acquire(key: &str) -> Option<Self> {
        let name: Vec<u16> = format!("Local\\SeaMaestroOrt_{key}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
        if handle.is_null() {
            return None;
        }
        // WAIT_OBJECT_0 (0) or WAIT_ABANDONED (0x80) both mean we own it now.
        let r = unsafe { WaitForSingleObject(handle, 120_000) };
        if r == 0 || r == 0x80 {
            Some(Self(handle))
        } else {
            unsafe { CloseHandle(handle) };
            None
        }
    }
}

impl Drop for ExtractLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}

pub(crate) fn ensure_runtime() -> Result<PathBuf> {
    let dir = runtime_dir()?;
    let force = force_verify();
    if !force && marker_ok(&dir) {
        return Ok(dir.join(ONNX_NAME));
    }

    // Slow path: serialise with other processes, then re-check under the lock.
    let _lock = ExtractLock::acquire(dir_key());
    if !force && marker_ok(&dir) {
        return Ok(dir.join(ONNX_NAME));
    }
    let mut fresh = false;
    if !present_verified(&dir) {
        extract_all(&dir)?;
        fresh = true;
        if !matches_embedded(&dir) {
            bail!(
                "{}",
                crate::msg()
                    .err_runtime_mismatch
                    .replacen("{}", &dir.display().to_string(), 1)
            );
        }
    }
    write_marker(&dir);
    if fresh {
        cleanup_other_versions(&dir, dir_key());
    }
    Ok(dir.join(ONNX_NAME))
}

// Dependency order matters. Load only these four exact files by absolute path.
// The private directory is never put on PATH or the DLL search path.
const CRT: [(&str, &[u8]); 4] = [
    ("vcruntime140.dll", include_bytes!(concat!(env!("SEAMAESTRO_CRT_DIR"), "/vcruntime140.dll"))),
    ("vcruntime140_1.dll", include_bytes!(concat!(env!("SEAMAESTRO_CRT_DIR"), "/vcruntime140_1.dll"))),
    ("msvcp140.dll", include_bytes!(concat!(env!("SEAMAESTRO_CRT_DIR"), "/msvcp140.dll"))),
    ("msvcp140_1.dll", include_bytes!(concat!(env!("SEAMAESTRO_CRT_DIR"), "/msvcp140_1.dll"))),
];

fn ensure_crt(root: &Path) -> Result<PathBuf> {
    let mut hash = crc32fast::Hasher::new();
    for (_, data) in CRT {
        hash.update(data);
    }
    let key = format!("vc-{:08x}", hash.finalize());
    let dir = root.join(&key);
    let _lock = ExtractLock::acquire(&key);
    fs::create_dir_all(&dir)?;
    for (name, data) in CRT {
        if !on_disk_matches(&dir.join(name), data) {
            write_verified(&dir, name, data)?;
        }
    }
    Ok(dir)
}

pub(crate) struct Module(*mut core::ffi::c_void);

impl Drop for Module {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

fn load(path: &Path, flags: u32) -> std::io::Result<Module> {
    let path = wide(path);
    let handle = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), flags) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(Module(handle))
}

fn load_bundled(onnx: &Path, dir: &Path) -> Result<Module> {
    // Test the actual imports, including required exports, before extracting any CRT.
    // The pinned ORT delay-loads DirectML, so this does not select a GPU provider.
    match load(onnx, LOAD_LIBRARY_SEARCH_SYSTEM32) {
        Ok(module) => return Ok(module),
        // Missing dependency, ordinal, entry point or wrong architecture.
        Err(e) if matches!(e.raw_os_error(), Some(126 | 127 | 182 | 193)) && onnx.is_file() => {}
        Err(e) => return Err(e.into()),
    }
    let local = ensure_crt(dir).context("Microsoft Visual C++ x64")?;
    let mut deps = Vec::new();
    for (name, _) in CRT {
        deps.push(load(&local.join(name), LOAD_LIBRARY_SEARCH_SYSTEM32).context(name)?);
    }
    // The successful import holds its own references after the temporary handles drop.
    Ok(load(onnx, LOAD_LIBRARY_SEARCH_SYSTEM32)?)
}

// ort 2.0.0-rc.12 constructs a load error using the very API it is still
// initializing. Check the library before entering that OnceLock and keep
// the handle alive until ort::init_from takes its own reference.
fn check_api(module: &Module) -> Result<()> {
    let symbol = unsafe { GetProcAddress(module.0, c"OrtGetApiBase".as_ptr()) };
    anyhow::ensure!(!symbol.is_null(), "OrtGetApiBase");
    // SAFETY: this is the ONNX Runtime C entry point, with the module held above.
    let get_base: unsafe extern "system" fn() -> *const ort::sys::OrtApiBase =
        unsafe { std::mem::transmute(symbol) };
    let base = unsafe { get_base().as_ref() }.context("OrtGetApiBase")?;
    anyhow::ensure!(!unsafe { (base.GetApi)(ort::MINOR_VERSION) }.is_null(),
        "ONNX Runtime API {}", ort::MINOR_VERSION);
    Ok(())
}

pub(crate) fn prepare(onnx: &Path, bundled: bool) -> Result<Module> {
    let dir = onnx.parent().context("runtime path has no parent directory")?;
    let dir = std::path::absolute(dir)?;
    let flags = if bundled { LOAD_LIBRARY_SEARCH_SYSTEM32 } else {
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32
    };
    let module = if bundled {
        load_bundled(onnx, &dir)?
    } else {
        load(onnx, flags)?
    };
    check_api(&module)?;
    let dir_w = wide(&dir);
    let mut dml_loaded = false;
    unsafe {
        let defaults_ok = SetDefaultDllDirectories(
            LOAD_LIBRARY_SEARCH_DEFAULT_DIRS | LOAD_LIBRARY_SEARCH_USER_DIRS,
        ) != 0;
        let added = !AddDllDirectory(dir_w.as_ptr()).is_null();
        if !defaults_ok || !added {
            eprintln!(
                "{}",
                crate::msg()
                    .note_dll_search_path
                    .replacen("{}", &dir.display().to_string(), 1)
            );
        }
        for name in [SHARED_NAME, DML_NAME] {
            let path = dir.join(name);
            if !path.is_file() {
                continue;
            }
            let path_w = wide(&path);
            let handle = LoadLibraryExW(
                path_w.as_ptr(),
                std::ptr::null_mut(),
                flags,
            );
            if handle.is_null() {
                eprintln!(
                    "{}",
                    crate::msg()
                        .warn_preload_failed
                        .replacen("{}", &path.display().to_string(), 1)
                );
            } else if name == DML_NAME {
                dml_loaded = true;
            }
        }
    }
    if !dml_loaded {
        eprintln!(
            "{}",
            crate::msg()
                .note_dml_not_preloaded
                .replacen("{}", &dir.display().to_string(), 1)
        );
    }
    Ok(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn private_crt_reuses_intact_files_and_repairs_only_damaged_ones() {
        let tmp = std::env::temp_dir().join(format!("sm_vc_{:016x}", fastrand::u64(..)));
        let dir = ensure_crt(&tmp).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), CRT.len());
        let untouched = dir.join(CRT[0].0);
        let before = fs::metadata(&untouched).unwrap().modified().unwrap();
        let mut corrupt = CRT[1].1.to_vec();
        corrupt[0] ^= 1;
        fs::write(dir.join(CRT[1].0), corrupt).unwrap();
        fs::remove_file(dir.join(CRT[2].0)).unwrap();
        assert_eq!(ensure_crt(&tmp).unwrap(), dir);
        for (name, data) in CRT {
            assert!(on_disk_matches(&dir.join(name), data));
        }
        assert_eq!(fs::metadata(untouched).unwrap().modified().unwrap(), before);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn invalid_external_runtime_fails_before_ort_init_without_writing_to_its_directory() {
        let tmp = std::env::temp_dir().join(format!("sm_ext_{:016x}", fastrand::u64(..)));
        fs::create_dir(&tmp).unwrap();
        let path = tmp.join(ONNX_NAME);
        fs::write(&path, b"not a library").unwrap();
        assert!(prepare(&path, false).is_err());
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 1);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn actual_engine_imports_determine_whether_to_unpack_crt() {
        let tmp = std::env::temp_dir().join(format!("sm_ort_vc_{:016x}", fastrand::u64(..)));
        fs::create_dir(&tmp).unwrap();
        let onnx = tmp.join(ONNX_NAME);
        fs::write(&onnx, ONNX_DLL).unwrap();
        let system_ok = load(&onnx, LOAD_LIBRARY_SEARCH_SYSTEM32).is_ok();
        let module = load_bundled(&onnx, &tmp).unwrap();
        check_api(&module).unwrap();
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), if system_ok { 1 } else { 2 });
        drop(module);
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn runtime_files_are_compared_byte_for_byte() {
        let embedded = vec![7u8; 4096];
        let mut altered = embedded.clone();
        altered[2048] = 8;
        assert!(matches_exactly(&embedded, &embedded));
        assert!(!matches_exactly(&altered, &embedded), "same length, different byte accepted");
        assert!(!matches_exactly(&embedded[..4095], &embedded), "truncated file accepted");
    }

    #[test]
    fn runtime_is_extracted_then_reused() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = std::env::temp_dir().join(format!("sm_ort_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        std::env::set_var("SEAMAESTRO_RUNTIME_DIR", &tmp);

        let onnx = ensure_runtime().expect("extract runtime");
        assert!(onnx.is_file(), "onnxruntime.dll was not unpacked");
        assert_eq!(fs::metadata(&onnx).unwrap().len(), ONNX_DLL.len() as u64);
        assert!(
            matches_embedded(onnx.parent().unwrap()),
            "unpacked files differ from the embedded ones"
        );

        let again = ensure_runtime().expect("reuse runtime");
        assert_eq!(onnx, again);

        std::env::remove_var("SEAMAESTRO_RUNTIME_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn truncated_file_is_detected_and_repaired() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = std::env::temp_dir().join(format!("sm_ort_repair_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        std::env::set_var("SEAMAESTRO_RUNTIME_DIR", &tmp);

        let onnx = ensure_runtime().expect("extract runtime");
        fs::write(&onnx, &ONNX_DLL[..ONNX_DLL.len() - 1]).unwrap();
        assert!(!on_disk_matches(&onnx, ONNX_DLL), "a truncated file must be rejected");

        let repaired = ensure_runtime().expect("repair runtime");
        assert_eq!(repaired, onnx);
        assert!(on_disk_matches(&repaired, ONNX_DLL), "the truncated file must be rewritten");

        std::env::remove_var("SEAMAESTRO_RUNTIME_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn marker_cache_skips_full_read_and_detects_damage() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let tmp = std::env::temp_dir().join(format!("sm_ort_marker_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        std::env::set_var("SEAMAESTRO_RUNTIME_DIR", &tmp);
        std::env::remove_var("SEAMAESTRO_RUNTIME_VERIFY");

        let onnx = ensure_runtime().expect("extract runtime");
        let dir = onnx.parent().unwrap().to_path_buf();
        assert!(dir.join(MARKER_NAME).is_file(), "marker must be written");
        assert!(marker_ok(&dir));

        // Same-length corruption keeps size but changes mtime/content: marker still matches only if
        // size+mtime are intact, so a rewrite (new mtime) must invalidate it and trigger repair.
        let mut bad = ONNX_DLL.to_vec();
        bad[0] ^= 0xff;
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&onnx, &bad).unwrap();
        assert!(!marker_ok(&dir), "changed mtime must invalidate the marker");
        ensure_runtime().expect("repair");
        assert!(on_disk_matches(&onnx, ONNX_DLL));
        assert!(marker_ok(&dir));

        // VERIFY=1 does a full compare even when the marker is valid.
        std::env::set_var("SEAMAESTRO_RUNTIME_VERIFY", "1");
        assert!(force_verify());
        ensure_runtime().expect("verify");
        std::env::remove_var("SEAMAESTRO_RUNTIME_VERIFY");

        std::env::remove_var("SEAMAESTRO_RUNTIME_DIR");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn only_our_own_key_directories_are_cleaned_up() {
        let k = dir_key().len();
        assert_eq!(k, 48);
        assert!(is_key_dir_name(dir_key(), k), "our own key must be recognised");
        assert!(!is_key_dir_name("Documents", k), "a user directory is never ours");
        assert!(!is_key_dir_name("2f0eb0d0aa3c", k), "a shorter hex name is not ours");
        assert!(!is_key_dir_name(&"z".repeat(k), k), "a non-hex name is not ours");
        assert!(!is_key_dir_name("", k));
    }

    // On Windows `set_readonly(false)` is the only way back from the read-only bit set above, and the
    // Unix-oriented lint behind this (a file becoming world writable) cannot apply to this module.
    #[allow(clippy::permissions_set_readonly_false)]
    #[test]
    fn existing_verified_file_survives_a_lost_rename() {
        let tmp = std::env::temp_dir().join(format!("sm_ort_lock_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let target = tmp.join(ONNX_NAME);
        fs::write(&target, ONNX_DLL).unwrap();
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&target, perms).unwrap();

        write_verified(&tmp, ONNX_NAME, ONNX_DLL)
            .expect("a verified file that cannot be replaced must be accepted");

        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&target, perms).unwrap();
        assert!(on_disk_matches(&target, ONNX_DLL));

        let _ = fs::remove_dir_all(&tmp);
    }
}
