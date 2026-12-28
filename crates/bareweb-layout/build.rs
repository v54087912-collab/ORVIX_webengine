fn main() {
    println!("cargo:rustc-link-lib=z");

    if std::env::var("CARGO_FEATURE_VISUAL").is_err() {
        return;
    }

    println!("cargo:rerun-if-changed=c/visual.c");
    cc_compile();
    println!("cargo:rustc-link-lib=freetype");
    println!("cargo:rustc-link-lib=fontconfig");
    println!("cargo:rustc-link-lib=png");
    println!("cargo:rustc-link-lib=jpeg");
    if webp_available() {
        println!("cargo:rustc-cfg=have_webp");
        println!("cargo:rustc-link-lib=webp");
    }
}

fn webp_available() -> bool {
    println!("cargo:rerun-if-env-changed=BAREWEB_DISABLE_WEBP");
    if std::env::var("BAREWEB_DISABLE_WEBP").ok().as_deref() == Some("1") {
        return false;
    }
    let header_ok = [
        "/usr/include/webp/decode.h",
        "/usr/include/webp/decode.h",
        "/usr/local/include/webp/decode.h",
    ]
    .iter()
    .any(|p| std::path::Path::new(p).exists());
    if !header_ok {
        // Still try the compiler: some distros install headers under multiarch paths.
    }
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let out_dir = std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into());
    let probe = format!("{}/webp_probe.c", out_dir);
    let obj = format!("{}/webp_probe.o", out_dir);
    if std::fs::write(&probe, "#include <webp/decode.h>\nint main(void){return 0;}\n").is_err() {
        return false;
    }
    let compiled = std::process::Command::new(&cc)
        .args(["-c", &probe, "-o", &obj])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !compiled {
        return false;
    }
    // Confirm the linker can find libwebp without failing the real build.
    let bin = format!("{}/webp_probe", out_dir);
    std::process::Command::new(&cc)
        .args([&obj, "-o", &bin, "-lwebp"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn cc_compile() {
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let obj = format!("{}/visual.o", out_dir);
    let mut cmd = std::process::Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()));
    cmd.args([
        "-c",
        "c/visual.c",
        "-o",
        &obj,
        "-O2",
        "-fPIC",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-I/usr/include/freetype2",
    ]);
    if webp_available() {
        cmd.arg("-DBW_HAVE_WEBP");
    }
    if let Ok(extra) = std::env::var("CFLAGS") {
        for flag in extra.split_whitespace() {
            cmd.arg(flag);
        }
    }
    let status = cmd.status().expect("failed to invoke C compiler");
    if !status.success() {
        panic!("failed to compile c/visual.c for --features visual");
    }

    let lib = format!("{}/libbareweb_visual.a", out_dir);
    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".into());
    let status = std::process::Command::new(ar)
        .args(["crs", &lib, &obj])
        .status()
        .expect("failed to invoke ar");
    if !status.success() {
        panic!("failed to archive libbareweb_visual.a");
    }
    println!("cargo:rustc-link-search=native={}", out_dir);
    println!("cargo:rustc-link-lib=static=bareweb_visual");
}
