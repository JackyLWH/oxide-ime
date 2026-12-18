use std::fs::{self, FileTimes};
use std::io::Write;
use std::path::PathBuf;

use windows_sys::Win32::System::Registry::{KEY_READ, KEY_SET_VALUE};

use super::*;
use crate::win32::registry::HKCU;

const TEST_FONT: Font = Font {
    file: "test-font.ttf",
    value: "Oxide IME Fixture (TrueType)",
};
const FONT_BYTES: &[u8] = b"Verified font contents";

struct Fixture {
    dir: PathBuf,
    key: String,
    registry: Key,
    receipts: Key,
}

impl Fixture {
    fn new() -> Self {
        let dir = crate::tests::fixture_dir("font-uninstall");
        let key = format!(r"Software\{}", dir.file_name().unwrap().to_str().unwrap());
        let subkey = |name| {
            Key::create(HKCU, &format!(r"{key}\{name}"), 0, KEY_READ | KEY_SET_VALUE)
                .unwrap()
                .0
        };
        let registry = subkey("FontRegistry");
        let receipts = subkey("InstallationRecords");
        registry
            .set_string(Some(TEST_FONT.value), TEST_FONT.file)
            .unwrap();
        fs::write(dir.join(TEST_FONT.file), FONT_BYTES).unwrap();
        Self {
            dir,
            key,
            registry,
            receipts,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(TEST_FONT.file)
    }

    fn record(&self) {
        let file = File::open(self.path()).unwrap();
        let receipt = fingerprint(&file, OsStr::new(TEST_FONT.file), None).unwrap();
        self.receipts
            .set_string(Some(TEST_FONT.file), receipt)
            .unwrap();
    }

    fn remove(&self) -> Result<bool, String> {
        remove_matching(TEST_FONT, &self.dir, &self.registry, &self.receipts)
    }

    fn assert_preserved(&self, registered_as: &str) {
        assert!(self.path().exists());
        assert_eq!(
            self.registry
                .string(Some(TEST_FONT.value))
                .unwrap()
                .as_deref(),
            Some(OsStr::new(registered_as))
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        Key::remove_tree(HKCU, &self.key, 0).unwrap();
        crate::tests::remove_fixture(&self.dir);
    }
}

#[test]
fn removes_only_the_original_recorded_file_and_registration() {
    let f = Fixture::new();
    f.record();
    f.registry
        .set_string(Some("Unrelated font"), "other.ttf")
        .unwrap();
    assert!(f.remove().unwrap());
    assert!(!f.path().exists());
    assert!(f.registry.string(Some(TEST_FONT.value)).unwrap().is_none());
    assert!(f.registry.string(Some("Unrelated font")).unwrap().is_some());
}

#[test]
fn keeps_identical_fonts_without_a_valid_installation_record() {
    let f = Fixture::new();
    assert!(!f.remove().unwrap());
    f.assert_preserved(TEST_FONT.file);
    f.receipts
        .set_string(Some(TEST_FONT.file), "無效的紀錄")
        .unwrap();
    assert!(!f.remove().unwrap());
    f.assert_preserved(TEST_FONT.file);
}

#[test]
fn keeps_a_replacement_even_when_the_bytes_and_write_time_match() {
    let f = Fixture::new();
    f.record();
    let original = f.dir.join("original.ttf");
    fs::rename(f.path(), &original).unwrap();
    fs::copy(&original, f.path()).unwrap();
    assert!(!f.remove().unwrap());
    f.assert_preserved(TEST_FONT.file);
    assert_eq!(fs::read(f.path()).unwrap(), FONT_BYTES);
}

#[test]
fn keeps_an_in_place_change_even_when_the_write_time_is_restored() {
    let f = Fixture::new();
    f.record();
    let modified = f.path().metadata().unwrap().modified().unwrap();
    let mut file = File::options()
        .write(true)
        .truncate(true)
        .open(f.path())
        .unwrap();
    file.write_all(b"A different set of font bytes").unwrap();
    file.set_times(FileTimes::new().set_modified(modified))
        .unwrap();
    drop(file);
    assert!(!f.remove().unwrap());
    f.assert_preserved(TEST_FONT.file);
}

#[test]
fn keeps_a_font_when_the_registration_points_to_another_file() {
    let f = Fixture::new();
    f.record();
    f.registry
        .set_string(Some(TEST_FONT.value), "manually-installed.ttf")
        .unwrap();
    assert!(!f.remove().unwrap());
    f.assert_preserved("manually-installed.ttf");
}

#[test]
fn keeps_a_font_file_with_another_registration() {
    let f = Fixture::new();
    f.record();
    f.registry
        .set_string(Some("Self-installed font"), f.path())
        .unwrap();
    assert!(!f.remove().unwrap());
    f.assert_preserved(TEST_FONT.file);
}

#[test]
fn publishing_a_new_font_never_replaces_an_existing_file() {
    let f = Fixture::new();
    assert!(publish_font(&f.path(), b"A new download").is_err());
    assert_eq!(fs::read(f.path()).unwrap(), FONT_BYTES);
}

#[test]
fn leaves_the_registration_intact_when_the_font_cannot_be_removed() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    let f = Fixture::new();
    f.record();
    let file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(f.path())
        .unwrap();
    assert!(f.remove().is_err());
    f.assert_preserved(TEST_FONT.file);
    drop(file);
    assert!(f.remove().unwrap());
}

#[test]
#[ignore = "使用 OXIDE_TEST_FONT 指定原始字體，以 Windows GDI 載入並移除隔離副本"]
fn installs_records_and_removes_a_real_font() {
    let source = PathBuf::from(std::env::var_os("OXIDE_TEST_FONT").unwrap());
    let contents = fs::read(&source).unwrap();
    let hash = update::digest(&contents).unwrap();
    let f = Fixture::new();
    fs::remove_file(f.path()).unwrap();
    f.registry.remove_value(TEST_FONT.value).unwrap();

    struct Unload(Vec<u16>);
    impl Drop for Unload {
        fn drop(&mut self) {
            // SAFETY: 測試加入嘅字型路徑保持至解除登記返回。
            unsafe { RemoveFontResourceW(self.0.as_ptr()) };
        }
    }
    let _unload = Unload(wide_os(f.path().as_os_str()));
    install_file(TEST_FONT, &source, &hash, &f.dir, &f.registry, &f.receipts).unwrap();
    f.assert_preserved(TEST_FONT.file);
    let proof = f.receipts.string(Some(TEST_FONT.file)).unwrap().unwrap();

    install_file(TEST_FONT, &source, &hash, &f.dir, &f.registry, &f.receipts).unwrap();
    assert_eq!(
        f.receipts.string(Some(TEST_FONT.file)).unwrap().unwrap(),
        proof
    );
    assert!(f.remove().unwrap());
    assert!(!f.path().exists());
}
