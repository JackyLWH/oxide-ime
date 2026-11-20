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

fn version_resource(rc: &Path, out: &Path) -> PathBuf {
    let release = std::env::var("RUST_IME_RELEASE")
        .unwrap_or_else(|_| include_str!("release-version.txt").trim().to_owned());
    let mut version: Vec<u16> = release
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse().expect("無效的發行版本"))
        .collect();
    assert!((2..=3).contains(&version.len()), "無效的發行版本");
    version.resize(4, 0);
    let [major, minor, patch, build] = version[..] else {
        unreachable!()
    };
    let source = out.join("oxide-ime-version.rc");
    std::fs::write(
        &source,
        format!(
            r#"
1 VERSIONINFO
 FILEVERSION {major},{minor},{patch},{build}
 PRODUCTVERSION {major},{minor},{patch},{build}
 FILEOS 0x40004
 FILETYPE 0
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileDescription", "Oxide IME"
   VALUE "ProductName", "Oxide IME"
   VALUE "FileVersion", "{major}.{minor}.{patch}.{build}"
   VALUE "ProductVersion", "{release}"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x0409, 0x04b0
 END
END
"#
        ),
    )
    .expect("無法寫入版本資源");
    let output = out.join("oxide-ime-version.res");
    let status = Command::new(rc)
        .arg("/nologo")
        .arg(format!("/fo{}", output.display()))
        .arg(source)
        .status()
        .expect("無法編譯版本資源");
    assert!(status.success(), "編譯版本資源失敗");
    output
}

fn main() {
    println!("cargo:rerun-if-changed=assets/oxide-ime.rc");
    println!("cargo:rerun-if-changed=assets/oxide-ime.ico");
    println!("cargo:rerun-if-changed=assets/oxide-ime.def");
    println!("cargo:rerun-if-changed=assets/oxide-ime-events.man");
    println!("cargo:rerun-if-changed=release-version.txt");
    println!("cargo:rerun-if-env-changed=RUST_IME_RELEASE");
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
    let version = version_resource(&rc, &out);
    println!("cargo:rustc-link-arg-cdylib={}", version.display());
    for app in ["oxide-ime-broker", "oxide-ime-maintenance"] {
        println!("cargo:rustc-link-arg-bin={app}={}", version.display());
    }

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
