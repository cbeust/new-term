fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    embed_windows_icon();
}

#[cfg(windows)]
fn embed_windows_icon() {
    use std::env;
    use std::path::Path;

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
