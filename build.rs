use std::path::Path;

fn main() {
    // Search common libturbojpeg install prefixes on macOS & Linux.
    let candidates = [
        "/opt/homebrew/lib",
        "/opt/homebrew/opt/jpeg-turbo/lib",
        "/usr/local/lib",
        "/usr/local/opt/jpeg-turbo/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib64",
    ];

    if let Ok(custom) = std::env::var("TURBOJPEG_LIB_DIR") {
        println!("cargo:rustc-link-search=native={custom}");
        println!("cargo:rustc-link-arg=-Wl,-rpath,{custom}");
    } else {
        for dir in candidates {
            let p = Path::new(dir);
            if p.join("libturbojpeg.dylib").exists() || p.join("libturbojpeg.so").exists() {
                println!("cargo:rustc-link-search=native={dir}");
                #[cfg(target_os = "macos")]
                println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
                break;
            }
        }
    }

    println!("cargo:rustc-link-lib=dylib=turbojpeg");
    println!("cargo:rerun-if-env-changed=TURBOJPEG_LIB_DIR");
}
