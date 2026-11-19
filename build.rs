//! 為輸入法 DLL 編譯圖示，為維護程式編譯 Windows 事件資源。
use std::path::{Path, PathBuf};
use std::process::Command;

fn sdk_resource_compiler() -> Option<PathBuf> {
    if let (Some(root), Some(version)) = (
        std::env::var_os("WindowsSdkDir"),
        std::env::var_os("WindowsSDKVersion"),
    ) {
        let candidate = Path::new(&root)
            .join("bin")
            .join(version)
            .join("x64")
            .join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let root = PathBuf::from(std::env::var_os("ProgramFiles(x86)")?).join("Windows Kits/10/bin");
    let mut versions: Vec<_> = std::fs::read_dir(root)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("x64/rc.exe").is_file())
        .collect();
    versions.sort();
    versions.pop().map(|path| path.join("x64/rc.exe"))
}

fn main() {
    println!("cargo:rerun-if-env-changed=OXIDE_IME_PUBLIC_CANGJIE");
    println!("cargo:rustc-check-cfg=cfg(packaged_cangjie)");
    if let Some(path) = std::env::var_os("OXIDE_IME_PUBLIC_CANGJIE") {
        println!("cargo:rerun-if-changed={}", Path::new(&path).display());
        println!("cargo:rustc-cfg=packaged_cangjie");
    }
    println!("cargo:rerun-if-changed=assets/oxide-ime.rc");
    println!("cargo:rerun-if-changed=assets/oxide-ime.ico");
    println!("cargo:rerun-if-changed=assets/oxide-ime.def");
    println!("cargo:rerun-if-changed=assets/oxide-ime-events.man");
    let rc = sdk_resource_compiler().expect("找不到 Windows SDK x64 rc.exe");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let output = out.join("oxide-ime.res");
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", output.display()))
        .arg("assets/oxide-ime.rc")
        .status()
        .expect("無法執行 Windows SDK 資源編譯器");
    assert!(status.success(), "編譯輸入法圖示資源失敗");
    println!("cargo:rustc-link-arg-cdylib={}", output.display());

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/oxide-ime-events.man");
    let status = Command::new(rc.with_file_name("mc.exe"))
        .current_dir(&out)
        .args(["-um", "-z", "oxide-ime-events"])
        .arg(manifest)
        .status()
        .expect("無法執行 Windows SDK 事件訊息編譯器");
    assert!(status.success(), "編譯事件資訊清單失敗");
    let output = out.join("oxide-ime-events.res");
    let status = Command::new(&rc)
        .current_dir(&out)
        .arg("/nologo")
        .arg(format!("/fo{}", output.display()))
        .arg("oxide-ime-events.rc")
        .status()
        .expect("無法執行 Windows SDK 資源編譯器");
    assert!(status.success(), "編譯事件訊息資源失敗");
    println!(
        "cargo:rustc-link-arg-bin=oxide-ime-maintenance={}",
        output.display()
    );
    // COM 入口只供動態載入，毋須產生匯入程式庫。
    println!("cargo:rustc-link-arg-cdylib=/NOIMPLIB");
    let exports = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("oxide-ime.def");
    println!("cargo:rustc-link-arg-cdylib=/DEF:{}", exports.display());
}
