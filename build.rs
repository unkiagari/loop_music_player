use std::{env, path::PathBuf, process::Command};

fn main() {
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap();
    if os == "macos" {
        println!("cargo:rerun-if-changed=src/macos.m");
        cc::Build::new()
            .file("src/macos.m")
            .flag("-fobjc-arc")
            .compile("player_mac");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }
    if os != "windows" {
        return;
    }
    println!("cargo:rerun-if-changed=assets/agari.ico");
    println!("cargo:rerun-if-changed=assets/icon.rc");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let (mut compiler, resource) = if env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc" {
        let file = out.join("icon.res");
        let mut rc = Command::new("rc.exe");
        rc.args(["/nologo", "/fo"]).arg(&file).arg("assets/icon.rc");
        (rc, file)
    } else {
        let file = out.join("icon.o");
        let mut rc = Command::new("windres");
        rc.args(["-i", "assets/icon.rc", "-O", "coff", "-o"])
            .arg(&file);
        (rc, file)
    };
    assert!(compiler
        .status()
        .expect("Windows resource compiler required")
        .success());
    println!("cargo:rustc-link-arg={}", resource.display());
}
