use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // 资源（图标 + 清单）用随项目打包的 windres 编译成 COFF 对象，再交给链接器。
    // 所有工具都位于 KeyPulse 目录内，不依赖系统安装的 MinGW。
    let windres = manifest_dir.join("toolchain/mingw64/bin/windres.exe");
    let rc = manifest_dir.join("KeyPulse.rc");
    let obj = out_dir.join("keypulse_res.o");

    println!("cargo:rerun-if-changed=KeyPulse.rc");
    println!("cargo:rerun-if-changed=KeyPulse.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let status = Command::new(&windres)
        .args(["-i", rc.to_str().unwrap(), "-O", "coff", "-o", obj.to_str().unwrap(), "--target=pe-x86-64"])
        .current_dir(&manifest_dir)
        .status()
        .expect("failed to run windres (expected at toolchain/mingw64/bin/windres.exe)");
    assert!(status.success(), "windres failed with {status}");

    println!("cargo:rustc-link-arg={}", obj.display());
}