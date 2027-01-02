use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    // 资源（图标 + 清单）用统一存放的 MinGW windres 编译成 COFF 对象，再交给链接器。
    // 工具链位于项目同级的 Tools 目录（由 tools/env.ps1 通过 KEYPULSE_TOOLS 传入），不依赖系统安装的 MinGW。
    let tools_dir = env::var_os("KEYPULSE_TOOLS")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("..").join("Tools"));
    let windres = tools_dir.join("MinGW").join("bin").join("windres.exe");
    if !windres.is_file() {
        panic!("windres not found: {}", windres.display());
    }
    let rc = manifest_dir.join("KeyPulse.rc");
    let obj = out_dir.join("keypulse_res.o");

    println!("cargo:rerun-if-changed=KeyPulse.rc");
    println!("cargo:rerun-if-changed=KeyPulse.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-env-changed=KEYPULSE_TOOLS");

    let status = Command::new(&windres)
        .args(["-i", rc.to_str().unwrap(), "-O", "coff", "-o", obj.to_str().unwrap(), "--target=pe-x86-64"])
        .current_dir(&manifest_dir)
        .status()
        .unwrap_or_else(|e| panic!("failed to run windres {}: {e}", windres.display()));
    assert!(status.success(), "windres failed with {status}");

    println!("cargo:rustc-link-arg={}", obj.display());
}