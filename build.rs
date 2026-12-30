use std::path::Path;

fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let is_windows = target_os == "windows";

    // Search common libturbojpeg install prefixes on macOS, Linux, and Windows.
    let candidates: &[&str] = if is_windows {
        &[
            r"C:\libjpeg-turbo64\lib",
            r"C:\Program Files\libjpeg-turbo64\lib",
            r"C:\vcpkg\installed\x64-windows\lib",
        ]
    } else {
        &[
            "/opt/homebrew/lib",
            "/opt/homebrew/opt/jpeg-turbo/lib",
            "/usr/local/lib",
            "/usr/local/opt/jpeg-turbo/lib",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
            "/usr/lib64",
        ]
    };

    if let Ok(custom) = std::env::var("TURBOJPEG_LIB_DIR") {
        println!("cargo:rustc-link-search=native={custom}");
        if !is_windows {
            println!("cargo:rustc-link-arg=-Wl,-rpath,{custom}");
        }
    } else {
        for dir in candidates {
            let p = Path::new(dir);
            let found = if is_windows {
                p.join("turbojpeg.lib").exists() || p.join("turbojpeg-static.lib").exists()
            } else {
                p.join("libturbojpeg.dylib").exists() || p.join("libturbojpeg.so").exists()
            };
            if found {
                println!("cargo:rustc-link-search=native={dir}");
                if target_os == "macos" {
                    println!("cargo:rustc-link-arg=-Wl,-rpath,{dir}");
                }
                break;
            }
        }
    }

    println!("cargo:rustc-link-lib=dylib=turbojpeg");
    println!("cargo:rerun-if-env-changed=TURBOJPEG_LIB_DIR");
}
