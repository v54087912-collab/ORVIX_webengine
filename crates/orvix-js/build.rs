use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let vendor_dir = manifest_dir.join("../../vendor/quickjs-ng");
    let shim_c = manifest_dir.join("c/shim.c");
    let bootstrap_compiler_c = manifest_dir.join("c/compile_bootstrap.c");
    let bootstrap_js = manifest_dir.join("src/bootstrap.js");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_else(|_| "linux".to_string());
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target = env::var("TARGET").unwrap_or_default();
    let host = env::var("HOST").unwrap_or_default();
    let is_cross = !target.is_empty() && !host.is_empty() && target != host;
    let is_windows = target_os == "windows";
    let is_android = target_os == "android";

    let cc = env::var("CC")
        .or_else(|_| env::var(format!("CC_{}", target.replace('-', "_"))))
        .unwrap_or_else(|_| "cc".to_string());
    let ar = env::var("AR")
        .or_else(|_| env::var(format!("AR_{}", target.replace('-', "_"))))
        .unwrap_or_else(|_| "ar".to_string());
    let host_cc = env::var("HOST_CC").unwrap_or_else(|_| "cc".to_string());
    let host_ar = env::var("HOST_AR").unwrap_or_else(|_| "ar".to_string());
    let target_is_msvc = is_msvc_compiler(&cc) || (is_windows && target_env == "msvc" && !is_gnu_compiler(&cc));
    let host_is_msvc = is_msvc_compiler(&host_cc);

    let qjs_sources = ["quickjs.c", "libregexp.c", "libunicode.c", "dtoa.c"];

    println!("cargo:rerun-if-changed={}", shim_c.display());
    println!("cargo:rerun-if-changed={}", bootstrap_compiler_c.display());
    println!("cargo:rerun-if-changed={}", bootstrap_js.display());
    println!(
        "cargo:rerun-if-changed={}",
        vendor_dir.join("quickjs.h").display()
    );

    let mut objects: Vec<PathBuf> = Vec::with_capacity(qjs_sources.len() + 1);

    for name in &qjs_sources {
        let src = vendor_dir.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        let obj = out_dir.join(format!("{}.o", name.trim_end_matches(".c")));
        compile_c(&cc, &src, &obj, &vendor_dir, true, target_is_msvc, is_windows);
        objects.push(obj);
    }

    let shim_obj = out_dir.join("orvix_qjs_shim.o");
    compile_c(&cc, &shim_c, &shim_obj, &vendor_dir, false, target_is_msvc, is_windows);
    objects.push(shim_obj);

    let archive = out_dir.join("liborvix_qjs.a");
    if archive.exists() {
        let _ = std::fs::remove_file(&archive);
    }

    create_archive(&ar, &archive, &objects, target_is_msvc);

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=orvix_qjs");
    if !target_is_msvc {
        println!("cargo:rustc-link-lib=m");
    }
    if !is_windows && !is_android {
        println!("cargo:rustc-link-lib=pthread");
    }

    // Build `compile_bootstrap` for the build HOST when cross-compiling (e.g. Android/Windows).
    let (helper_cc, helper_archive, helper_is_msvc) = if is_cross {
        let mut host_objects = Vec::with_capacity(qjs_sources.len());
        for name in &qjs_sources {
            let src = vendor_dir.join(name);
            let obj = out_dir.join(format!("host_{}.o", name.trim_end_matches(".c")));
            compile_c(&host_cc, &src, &obj, &vendor_dir, true, host_is_msvc, cfg!(windows));
            host_objects.push(obj);
        }
        let host_arch = out_dir.join("liborvix_qjs_host.a");
        if host_arch.exists() {
            let _ = std::fs::remove_file(&host_arch);
        }
        create_archive(&host_ar, &host_arch, &host_objects, host_is_msvc);
        (host_cc.as_str(), host_arch, host_is_msvc)
    } else {
        (cc.as_str(), archive.clone(), target_is_msvc)
    };

    let helper_name = if cfg!(windows) {
        "compile_bootstrap.exe"
    } else {
        "compile_bootstrap"
    };
    let helper = out_dir.join(helper_name);
    let mut helper_cmd = Command::new(helper_cc);
    helper_cmd.arg("-O2");
    if !helper_is_msvc {
        helper_cmd.arg("-D_GNU_SOURCE");
    }
    helper_cmd
        .arg("-I")
        .arg(&vendor_dir)
        .arg(&bootstrap_compiler_c)
        .arg(&helper_archive);
    if !helper_is_msvc {
        helper_cmd.arg("-lm");
    }
    if cfg!(all(unix, not(target_os = "android"))) {
        helper_cmd.arg("-lpthread");
    }
    helper_cmd.arg("-o").arg(&helper);
    let helper_out = helper_cmd.output().expect("failed to compile bootstrap helper");
    if !helper_out.status.success() {
        panic!(
            "compile_bootstrap helper failed:\n{}",
            String::from_utf8_lossy(&helper_out.stderr)
        );
    }
    let bc_path = out_dir.join("bootstrap.bc");
    let status = Command::new(&helper)
        .arg(&bootstrap_js)
        .arg(&bc_path)
        .status()
        .expect("failed to run compile_bootstrap");
    assert!(status.success(), "failed to compile bootstrap.js to bytecode");
}

fn is_gnu_compiler(cc: &str) -> bool {
    let base = Path::new(cc)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cc)
        .to_ascii_lowercase();
    base.contains("gcc") || base.contains("clang") || base == "cc" || base == "cc.exe"
}

fn is_msvc_compiler(cc: &str) -> bool {
    let base = Path::new(cc)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(cc)
        .to_ascii_lowercase();
    base == "cl" || base == "cl.exe"
}

fn create_archive(ar: &str, archive: &Path, objects: &[PathBuf], is_msvc: bool) {
    let mut ar_cmd = Command::new(ar);
    if is_msvc && ar.to_ascii_lowercase().contains("lib") {
        ar_cmd.arg(format!("/OUT:{}", archive.display()));
    } else {
        ar_cmd.arg("rcs").arg(archive);
    }
    for obj in objects {
        ar_cmd.arg(obj);
    }
    let status = ar_cmd.status().expect("failed to invoke ar");
    assert!(status.success(), "ar failed to create {}", archive.display());
}

fn is_up_to_date(src: &Path, obj: &Path) -> bool {
    let (Ok(sm), Ok(om)) = (std::fs::metadata(src), std::fs::metadata(obj)) else {
        return false;
    };
    let (Ok(st), Ok(ot)) = (sm.modified(), om.modified()) else {
        return false;
    };
    ot >= st
}

fn compile_c(
    cc: &str,
    src: &Path,
    obj: &Path,
    include_dir: &Path,
    suppress_warnings: bool,
    is_msvc: bool,
    is_windows_target: bool,
) {
    if suppress_warnings && is_up_to_date(src, obj) {
        return;
    }
    let mut cmd = Command::new(cc);
    if is_msvc {
        cmd.arg("/O2")
            .arg("/I")
            .arg(include_dir)
            .arg("/c")
            .arg(src)
            .arg(format!("/Fo:{}", obj.display()));
        if suppress_warnings {
            cmd.arg("/w");
        }
    } else {
        cmd.arg("-O2");
        if !is_windows_target {
            cmd.arg("-fPIC");
        }
        cmd.arg("-D_GNU_SOURCE")
            .arg("-I")
            .arg(include_dir)
            .arg("-c")
            .arg(src)
            .arg("-o")
            .arg(obj);
        if suppress_warnings {
            cmd.arg("-w");
        } else {
            cmd.arg("-Wall").arg("-Wextra").arg("-Werror");
        }
    }
    let output = cmd.output().expect("failed to invoke C compiler");
    if !output.status.success() {
        panic!(
            "C compilation failed for {}:\nstdout:\n{}\nstderr:\n{}",
            src.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
