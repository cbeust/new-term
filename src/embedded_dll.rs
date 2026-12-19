use std::ffi::c_void;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use anyhow::Context;

const GHOSTTY_VT_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ghostty-vt.dll"));
const GHOSTTY_VT_DLL_HASH: &str = env!("GHOSTTY_VT_DLL_HASH");

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetDllDirectoryW(lp_path_name: *const u16) -> i32;
    fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
}

fn extract_dll_to(base_dir: &Path, hash: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    let dir = base_dir.join("NewTerm").join("lib").join(hash);
    let target_file = dir.join("ghostty-vt.dll");
    let expected_len = bytes.len() as u64;

    if let Ok(meta) = fs::metadata(&target_file)
        && meta.is_file()
        && meta.len() == expected_len
    {
        return Ok(target_file);
    }

    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create DLL cache dir {}", dir.display()))?;

    let tmp_file = dir.join(format!("ghostty-vt.dll.{}.tmp", std::process::id()));
    fs::write(&tmp_file, bytes)
        .with_context(|| format!("failed to write temporary DLL {}", tmp_file.display()))?;

    if let Err(rename_err) = fs::rename(&tmp_file, &target_file) {
        if let Ok(meta) = fs::metadata(&target_file)
            && meta.is_file()
            && meta.len() == expected_len
        {
            let _ = fs::remove_file(&tmp_file);
            return Ok(target_file);
        }
        let _ = fs::remove_file(&tmp_file);
        return Err(rename_err).with_context(|| {
            format!(
                "failed to move {} into {}",
                tmp_file.display(),
                target_file.display()
            )
        });
    }

    Ok(target_file)
}

fn to_wide_null(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Extract the embedded `ghostty-vt.dll` to a content-addressed cache directory
/// and register/load it before any delay-loaded `libghostty_vt` call executes.
pub fn ensure_loaded() -> anyhow::Result<()> {
    let base_dir = dirs::cache_dir()
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(std::env::temp_dir);
    let dll_path = extract_dll_to(&base_dir, GHOSTTY_VT_DLL_HASH, GHOSTTY_VT_DLL)?;
    let dll_dir = dll_path
        .parent()
        .context("extracted ghostty-vt.dll path has no parent directory")?;

    let dir_wide = to_wide_null(dll_dir);
    let dll_wide = to_wide_null(&dll_path);

    // SAFETY: Both pointers reference valid NUL-terminated UTF-16 buffers that
    // live for the entire duration of each Win32 call.
    unsafe {
        if SetDllDirectoryW(dir_wide.as_ptr()) == 0 {
            let err = std::io::Error::last_os_error();
            return Err(anyhow::anyhow!(
                "SetDllDirectoryW({}) failed: {err}",
                dll_dir.display()
            ));
        }
        if LoadLibraryW(dll_wide.as_ptr()).is_null() {
            let err = std::io::Error::last_os_error();
            return Err(anyhow::anyhow!(
                "LoadLibraryW({}) failed: {err}",
                dll_path.display()
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_dll_writes_and_reuses_cached_copy() {
        let base = std::env::temp_dir().join(format!(
            "new-term-dll-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let payload = b"fake-dll-payload";
        let path1 = extract_dll_to(&base, "deadbeef01234567", payload).unwrap();
        assert_eq!(fs::read(&path1).unwrap(), payload);

        let mtime1 = fs::metadata(&path1).unwrap().modified().unwrap();
        let path2 = extract_dll_to(&base, "deadbeef01234567", payload).unwrap();
        assert_eq!(path1, path2);
        let mtime2 = fs::metadata(&path2).unwrap().modified().unwrap();
        assert_eq!(mtime1, mtime2);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn ensure_loaded_extracts_and_loads_ghostty_dll() {
        ensure_loaded().expect("embedded ghostty-vt.dll should extract and load");
    }
}
