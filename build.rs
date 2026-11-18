//! 將輸入指示器所需的識別圖示編入 DLL。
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
    println!("cargo:rerun-if-changed=assets/rust-ime.rc");
    println!("cargo:rerun-if-changed=assets/rust-ime.ico");
    println!("cargo:rerun-if-changed=assets/rust-ime.def");
    let rc = sdk_resource_compiler().expect("找不到 Windows SDK x64 rc.exe");
    let output = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("rust-ime.res");
    let status = Command::new(rc)
        .arg("/nologo")
        .arg(format!("/fo{}", output.display()))
        .arg("assets/rust-ime.rc")
        .status()
        .expect("無法執行 Windows SDK 資源編譯器");
    assert!(status.success(), "編譯輸入法圖示資源失敗");
    println!("cargo:rustc-link-arg-cdylib={}", output.display());
    // COM 入口只供動態載入，毋須產生匯入程式庫。
    println!("cargo:rustc-link-arg-cdylib=/NOIMPLIB");
    let exports = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("rust-ime.def");
    println!("cargo:rustc-link-arg-cdylib=/DEF:{}", exports.display());
}
