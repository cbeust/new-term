use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Zig version required by `libghostty-vt-sys` (pinned Ghostty `build.zig.zon`).
const ZIG_VERSION: &str = "0.15.2";

struct ZigRelease {
    archive_name: &'static str,
    extracted_dir: &'static str,
    sha256: &'static str,
    is_zip: bool,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=PATH");
    println!("cargo:rerun-if-env-changed=CARGO_HOME");

    #[cfg(windows)]
    embed_windows_icon();

    embed_ghostty_vt_dll();

    if is_zig_on_path() {
        return;
    }

    let release = host_zig_release().unwrap_or_else(|| {
        panic!(
            "automatic Zig installation is not supported for host {}-{}",
            env::consts::OS,
            env::consts::ARCH
        )
    });

    let cargo_home = cargo_home_dir();
    let install_dir = cargo_home.join("zig").join(ZIG_VERSION);
    let bin_dir = cargo_home.join("bin");
    let zig_exe_name = if cfg!(windows) { "zig.exe" } else { "zig" };
    let zig_exe = install_dir.join(zig_exe_name);

    if !zig_exe.exists() {
        download_and_extract_zig(release, &install_dir);
    }

    assert!(
        zig_exe.exists(),
        "Zig binary not found after extraction at {}",
        zig_exe.display()
    );

    install_into_bin(&zig_exe, &bin_dir);

    if !is_zig_on_path() {
        println!(
            "cargo:warning=Installed Zig {ZIG_VERSION} to {}, but `{}` is not on PATH; add {} to your PATH.",
            zig_exe.display(),
            bin_dir.display(),
            bin_dir.display()
        );
    }
}

#[cfg(windows)]
fn embed_windows_icon() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon_path = Path::new("assets/icon.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    if !icon_path.exists() {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    if let Err(err) = res.compile() {
        println!("cargo:warning=failed to embed Windows application icon: {err}");
    }
}

fn embed_ghostty_vt_dll() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let include_var = env::var_os("DEP_GHOSTTY_VT_INCLUDE").unwrap_or_else(|| {
        panic!("DEP_GHOSTTY_VT_INCLUDE must be set by libghostty-vt-sys on Windows MSVC builds")
    });

    let dll_src = env::split_paths(&include_var)
        .filter_map(|inc| inc.parent().map(|prefix| prefix.join("bin").join("ghostty-vt.dll")))
        .find(|p| p.is_file())
        .unwrap_or_else(|| {
            panic!(
                "could not locate ghostty-vt.dll relative to DEP_GHOSTTY_VT_INCLUDE={}",
                include_var.to_string_lossy()
            )
        });

    println!("cargo:rerun-if-changed={}", dll_src.display());

    let bytes = fs::read(&dll_src)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", dll_src.display()));
    let hash_hex = format!("{:016x}", fnv1a_64(&bytes));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let dll_dst = out_dir.join("ghostty-vt.dll");
    let up_to_date = fs::read(&dll_dst).is_ok_and(|existing| existing == bytes);
    if !up_to_date {
        fs::write(&dll_dst, &bytes)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", dll_dst.display()));
    }

    println!("cargo:rustc-env=GHOSTTY_VT_DLL_HASH={hash_hex}");
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:ghostty-vt.dll");
    println!("cargo:rustc-link-lib=delayimp");
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn is_zig_on_path() -> bool {
    Command::new("zig")
        .arg("version")
        .output()
        .is_ok_and(|out| out.status.success())
}

fn host_zig_release() -> Option<ZigRelease> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Some(ZigRelease {
            archive_name: "zig-x86_64-windows-0.15.2.zip",
            extracted_dir: "zig-x86_64-windows-0.15.2",
            sha256: "3a0ed1e8799a2f8ce2a6e6290a9ff22e6906f8227865911fb7ddedc3cc14cb0c",
            is_zip: true,
        }),
        ("windows", "aarch64") => Some(ZigRelease {
            archive_name: "zig-aarch64-windows-0.15.2.zip",
            extracted_dir: "zig-aarch64-windows-0.15.2",
            sha256: "b926465f8872bf983422257cd9ec248bb2b270996fbe8d57872cca13b56fc370",
            is_zip: true,
        }),
        ("windows", "x86") => Some(ZigRelease {
            archive_name: "zig-x86-windows-0.15.2.zip",
            extracted_dir: "zig-x86-windows-0.15.2",
            sha256: "7a6dfc00f4cc09ec46d3e10eb06f42538e92b6285e34debea7462edaf371da98",
            is_zip: true,
        }),
        ("macos", "aarch64") => Some(ZigRelease {
            archive_name: "zig-aarch64-macos-0.15.2.tar.xz",
            extracted_dir: "zig-aarch64-macos-0.15.2",
            sha256: "3cc2bab367e185cdfb27501c4b30b1b0653c28d9f73df8dc91488e66ece5fa6b",
            is_zip: false,
        }),
        ("macos", "x86_64") => Some(ZigRelease {
            archive_name: "zig-x86_64-macos-0.15.2.tar.xz",
            extracted_dir: "zig-x86_64-macos-0.15.2",
            sha256: "375b6909fc1495d16fc2c7db9538f707456bfc3373b14ee83fdd3e22b3d43f7f",
            is_zip: false,
        }),
        ("linux", "x86_64") => Some(ZigRelease {
            archive_name: "zig-x86_64-linux-0.15.2.tar.xz",
            extracted_dir: "zig-x86_64-linux-0.15.2",
            sha256: "02aa270f183da276e5b5920b1dac44a63f1a49e55050ebde3aecc9eb82f93239",
            is_zip: false,
        }),
        ("linux", "aarch64") => Some(ZigRelease {
            archive_name: "zig-aarch64-linux-0.15.2.tar.xz",
            extracted_dir: "zig-aarch64-linux-0.15.2",
            sha256: "958ed7d1e00d0ea76590d27666efbf7a932281b3d7ba0c6b01b0ff26498f667f",
            is_zip: false,
        }),
        _ => None,
    }
}

fn cargo_home_dir() -> PathBuf {
    if let Some(dir) = env::var_os("CARGO_HOME")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }

    let home = if cfg!(windows) {
        env::var_os("USERPROFILE").expect("USERPROFILE or CARGO_HOME must be set")
    } else {
        env::var_os("HOME").expect("HOME or CARGO_HOME must be set")
    };
    PathBuf::from(home).join(".cargo")
}

fn download_and_extract_zig(release: ZigRelease, install_dir: &Path) {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let work_dir = out_dir.join("zig-download");
    fs::create_dir_all(&work_dir).expect("failed to create temporary download directory");

    let archive_path = work_dir.join(release.archive_name);
    let url = format!("https://ziglang.org/download/{ZIG_VERSION}/{}", release.archive_name);

    let need_download = match fs::metadata(&archive_path) {
        Ok(_) => sha256_file(&archive_path) != release.sha256,
        Err(_) => true,
    };

    if need_download {
        eprintln!("Downloading Zig {ZIG_VERSION} from {url} ...");
        download_file(&url, &archive_path);

        let actual_hash = sha256_file(&archive_path);
        assert_eq!(
            actual_hash, release.sha256,
            "SHA-256 mismatch for {}: expected {}, got {}",
            release.archive_name, release.sha256, actual_hash
        );
    }

    let parent = install_dir
        .parent()
        .expect("install_dir must have a parent");
    fs::create_dir_all(parent).expect("failed to create Zig parent directory");

    let staging_dir = parent.join(format!("{ZIG_VERSION}.tmp-{}", std::process::id()));
    if staging_dir.exists() {
        let _ = fs::remove_dir_all(&staging_dir);
    }
    fs::create_dir_all(&staging_dir).expect("failed to create Zig staging directory");

    eprintln!("Extracting {} ...", release.archive_name);
    extract_archive(&archive_path, &staging_dir, release.is_zip);

    let extracted_root = staging_dir.join(release.extracted_dir);
    assert!(
        extracted_root.exists(),
        "expected extracted directory at {}",
        extracted_root.display()
    );

    if install_dir.exists() {
        let _ = fs::remove_dir_all(install_dir);
    }

    if let Err(err) = fs::rename(&extracted_root, install_dir) {
        // Another parallel build may have completed installation first.
        if !install_dir.exists() {
            panic!(
                "failed to move extracted Zig from {} to {}: {err}",
                extracted_root.display(),
                install_dir.display()
            );
        }
    }

    let _ = fs::remove_dir_all(&staging_dir);
}

fn download_file(url: &str, dest: &Path) {
    let curl_result = Command::new("curl")
        .arg("-fsSL")
        .arg("--retry")
        .arg("3")
        .arg("-o")
        .arg(dest)
        .arg(url)
        .status();

    match curl_result {
        Ok(status) if status.success() => return,
        Ok(status) if !cfg!(windows) => {
            panic!("curl failed to download {url} with status {status}");
        }
        Err(err) if !cfg!(windows) => {
            panic!("failed to execute curl to download {url}: {err}");
        }
        _ => {}
    }

    // Windows fallback: PowerShell Invoke-WebRequest.
    let script = format!(
        "$ProgressPreference = 'SilentlyContinue'; Invoke-WebRequest -UseBasicParsing -Uri '{}' -OutFile '{}'",
        escape_ps_single_quoted(url),
        escape_ps_single_quoted(&dest.to_string_lossy()),
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .expect("failed to execute PowerShell to download Zig");
    assert!(
        status.success(),
        "PowerShell Invoke-WebRequest failed to download {url} with status {status}"
    );
}

fn extract_archive(archive: &Path, dest_dir: &Path, is_zip: bool) {
    let mut tar = Command::new("tar");
    if is_zip {
        tar.arg("-xf");
    } else {
        tar.arg("-xJf");
    }
    tar.arg(archive).arg("-C").arg(dest_dir);

    match tar.status() {
        Ok(status) if status.success() => return,
        Ok(status) if !(cfg!(windows) && is_zip) => {
            panic!("tar failed to extract {} with status {status}", archive.display());
        }
        Err(err) if !(cfg!(windows) && is_zip) => {
            panic!("failed to execute tar to extract {}: {err}", archive.display());
        }
        _ => {}
    }

    // Windows fallback: PowerShell Expand-Archive for .zip files.
    let script = format!(
        "$ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force -Path '{}' -DestinationPath '{}'",
        escape_ps_single_quoted(&archive.to_string_lossy()),
        escape_ps_single_quoted(&dest_dir.to_string_lossy()),
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .status()
        .expect("failed to execute PowerShell to extract Zig");
    assert!(
        status.success(),
        "PowerShell Expand-Archive failed with status {status}"
    );
}

fn escape_ps_single_quoted(s: &str) -> String {
    s.replace('\'', "''")
}

#[cfg(unix)]
fn install_into_bin(zig_exe: &Path, bin_dir: &Path) {
    use std::os::unix::fs::symlink;

    fs::create_dir_all(bin_dir).expect("failed to create cargo bin directory");
    let link_path = bin_dir.join("zig");
    let tmp_link = bin_dir.join(format!(".zig.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp_link);

    symlink(zig_exe, &tmp_link).unwrap_or_else(|err| {
        panic!(
            "failed to create symlink {} -> {}: {err}",
            tmp_link.display(),
            zig_exe.display()
        )
    });
    fs::rename(&tmp_link, &link_path).unwrap_or_else(|err| {
        let _ = fs::remove_file(&tmp_link);
        panic!(
            "failed to install symlink at {}: {err}",
            link_path.display()
        );
    });
}

#[cfg(windows)]
fn install_into_bin(zig_exe: &Path, bin_dir: &Path) {
    fs::create_dir_all(bin_dir).expect("failed to create cargo bin directory");

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set"));
    let shim_src = out_dir.join("zig_shim.rs");
    let zig_exe_str = zig_exe
        .to_str()
        .expect("Zig executable path must be valid UTF-8");
    let shim_code = format!(
        r#"fn main() {{
    let status = std::process::Command::new({zig_exe_str:?})
        .args(std::env::args_os().skip(1))
        .status()
        .expect("failed to execute zig");
    std::process::exit(status.code().unwrap_or(1));
}}
"#
    );
    fs::write(&shim_src, shim_code).expect("failed to write zig shim source");

    let tmp_exe = bin_dir.join(format!("zig.tmp-{}.exe", std::process::id()));
    let final_exe = bin_dir.join("zig.exe");
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());

    let status = Command::new(rustc)
        .arg("-O")
        .arg("-C")
        .arg("debuginfo=0")
        .arg(&shim_src)
        .arg("-o")
        .arg(&tmp_exe)
        .status()
        .expect("failed to execute rustc to build zig.exe shim");
    assert!(status.success(), "rustc failed to build zig.exe shim");

    if final_exe.exists() {
        let _ = fs::remove_file(&final_exe);
    }
    fs::rename(&tmp_exe, &final_exe).unwrap_or_else(|err| {
        let _ = fs::remove_file(&tmp_exe);
        panic!(
            "failed to install zig.exe shim at {}: {err}",
            final_exe.display()
        );
    });
}

/// Pure-Rust SHA-256 (FIPS 180-4) so `build.rs` needs no external crates.
fn sha256_file(path: &Path) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let compress = |state: &mut [u32; 8], block: &[u8; 64]| {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    };

    let mut file = fs::File::open(path)
        .unwrap_or_else(|err| panic!("failed to open {} for hashing: {err}", path.display()));
    let mut buf = [0u8; 64 * 1024];
    let mut block = [0u8; 64];
    let mut block_len = 0usize;
    let mut total_bytes = 0u64;

    loop {
        let n = file.read(&mut buf).expect("failed to read file for hashing");
        if n == 0 {
            break;
        }
        total_bytes += n as u64;
        let mut offset = 0;
        while offset < n {
            let take = (64 - block_len).min(n - offset);
            block[block_len..block_len + take].copy_from_slice(&buf[offset..offset + take]);
            block_len += take;
            offset += take;
            if block_len == 64 {
                compress(&mut state, &block);
                block_len = 0;
            }
        }
    }

    // Pad with 0x80, zeros, and 64-bit big-endian bit length.
    block[block_len] = 0x80;
    block_len += 1;
    if block_len > 56 {
        block[block_len..64].fill(0);
        compress(&mut state, &block);
        block_len = 0;
    }
    block[block_len..56].fill(0);
    block[56..64].copy_from_slice(&(total_bytes * 8).to_be_bytes());
    compress(&mut state, &block);

    let mut hex = String::with_capacity(64);
    for word in state {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{word:08x}");
    }
    hex
}
