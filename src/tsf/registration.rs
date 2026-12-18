//! 透過 Windows COM、TSF 與登錄 API 註冊；失敗時回復新建的項目。
mod user_languages;
pub(crate) use user_languages::USER_LANGUAGES;

use crate::win32::{
    registry::{Key, HKCU, HKLM},
    wide, wide_os,
};
use std::{ffi::OsStr, mem::MaybeUninit, ptr};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, GetLastError},
    System::{
        LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        Registry::{RegDeleteKeyExW, RegDeleteTreeW, KEY_WOW64_32KEY},
    },
};

use super::ffi::{self, CategoryMgrVtbl, ComPtr, HResult, ProfileMgrVtbl, Raw, ThreadManagerVtbl};
use super::{CLSID, PROFILE};
use crate::project_files;

pub(crate) const CLASS_KEY: &str = r"SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}";
pub(crate) const TIP_KEY: &str =
    r"SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}";
pub(crate) const SERVER_KEY: &str =
    r"SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32";
const LANGUAGE_VALUE: &str = "InputLanguage";
pub(crate) const CLSID_TEXT: &str = "{4BD0700E-5DD1-4310-A9D2-F3D579D54730}";
pub(crate) const PROFILE_TEXT: &str = "{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}";
const INPUT_PROCESSOR: u32 = 1;
const DESCRIPTION: &str = crate::PRODUCT_NAME;
const KEY_WRITE_VIEW: u32 = 0x20006
    | if cfg!(target_arch = "x86") {
        0x200
    } else {
        0x100
    };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum InputLanguage {
    HongKong = 0x0c04,
    Taiwan = 0x0404,
}

impl InputLanguage {
    pub(crate) const ALL: [Self; 2] = [Self::HongKong, Self::Taiwan];

    pub(crate) fn parse(value: &OsStr) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|language| value == language.code())
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::HongKong => "hk",
            Self::Taiwan => "tw",
        }
    }

    pub(crate) fn profile_key(self) -> String {
        let langid = self as u16;
        format!(r"{TIP_KEY}\LanguageProfile\0x{langid:08x}\{PROFILE_TEXT}")
    }

    fn input_tip(self) -> String {
        format!("0x{}", self.tip_value())
    }

    fn tip_value(self) -> String {
        let langid = self as u16;
        format!("{langid:04X}:{CLSID_TEXT}{PROFILE_TEXT}")
    }

    fn other(self) -> Self {
        match self {
            Self::HongKong => Self::Taiwan,
            Self::Taiwan => Self::HongKong,
        }
    }
}

fn win32_error(code: i32) -> HResult {
    if code <= 0 {
        code
    } else {
        (0x80070000u32 | code as u32) as i32
    }
}

fn create_key(
    parent: crate::win32::registry::Parent<'_>,
    path: &str,
) -> Result<(Key, u32), HResult> {
    Key::create(parent, path, 0, KEY_WRITE_VIEW).map_err(win32_error)
}

struct ComApartment(bool);
impl ComApartment {
    // SAFETY: 在當前執行緒初始化 COM，守衛不可轉移到另一執行緒析構。
    unsafe fn enter() -> Result<Self, HResult> {
        let hr = ffi::CoInitializeEx(ptr::null_mut(), 2); // STA；regsvr32 可能已初始化 COM。
        if hr == ffi::RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else if hr < 0 {
            Err(hr)
        } else {
            Ok(Self(true))
        }
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 只配對同執行緒成功嘅 CoInitializeEx。
            unsafe {
                ffi::CoUninitialize();
            }
        }
    }
}

// SAFETY: 要求 COM 已初始化，指定 CLSID 同 IID 對應設定檔管理器。
unsafe fn profiles() -> Result<ComPtr, HResult> {
    ffi::create_instance(
        &ffi::CLSID_TF_InputProcessorProfiles,
        &ffi::IID_ITfInputProcessorProfileMgr,
    )
}

pub(crate) fn active_language() -> Option<InputLanguage> {
    // SAFETY: 保留 COM 管理器至讀取完成，僅喺 S_OK 後讀取已填寫嘅設定檔。
    unsafe {
        let _apartment = ComApartment::enter().ok()?;
        let manager = profiles().ok()?;
        let manager = manager.as_raw();
        let mut active = MaybeUninit::<ffi::InputProcessorProfile>::uninit();
        let hr = (ffi::vtable::<ProfileMgrVtbl>(manager).get_active_profile)(
            manager,
            &ffi::GUID_TFCAT_TIP_KEYBOARD,
            active.as_mut_ptr(),
        );
        if hr != ffi::S_OK {
            return None;
        }
        // SAFETY: GetActiveProfile 返回 S_OK，已完整填寫設定檔。
        let active = active.assume_init();
        if active.clsid != CLSID || active.profile != PROFILE {
            return None;
        }
        InputLanguage::ALL
            .into_iter()
            .find(|&language| language as u16 == active.langid)
    }
}

pub(crate) fn profile_is_active() -> bool {
    active_language().is_some()
}

pub(crate) fn installed_language() -> Result<InputLanguage, HResult> {
    let key = Key::open(HKLM, CLASS_KEY, 0x0101).map_err(win32_error)?;
    match key.string(Some(LANGUAGE_VALUE)).map_err(win32_error)? {
        Some(value) => InputLanguage::parse(&value).ok_or(ffi::E_INVALIDARG),
        None => Ok(InputLanguage::Taiwan),
    }
}

fn machine_registered(language: InputLanguage) -> Result<bool, HResult> {
    Key::open_optional(HKLM, &language.profile_key(), 0x0101)
        .map(|key| key.is_some())
        .map_err(win32_error)
}

fn user_enabled(language: InputLanguage) -> Result<bool, HResult> {
    // GetProfile 可能仍回傳本程序的舊快取。只讀取 Windows 剛寫入的用戶狀態。
    Key::open_optional(HKCU, &language.profile_key(), 0x0101)
        .map(|key| key.is_some_and(|key| key.dword("Enable").unwrap_or_default() != 0))
        .map_err(win32_error)
}

pub(crate) fn enable_profile_for_user(language: InputLanguage) -> Result<(), HResult> {
    const DISABLE_LAYOUT: u32 = 0x80;
    // SAFETY: 只載入 System32 嘅 input.dll，InstallLayoutOrTip 使用系統 ABI，呼叫期間保留模組同寬字串。
    unsafe {
        let _apartment = ComApartment::enter()?;
        if !machine_registered(language)? {
            return Err(ffi::E_FAIL);
        }
        let new_was_enabled = user_enabled(language)?;
        let previous = language.other();
        let previous_enabled = machine_registered(previous)? && user_enabled(previous)?;
        let library = LoadLibraryExW(
            wide("input.dll").as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if library.is_null() {
            return Err(win32_error(GetLastError() as i32));
        }
        let result = match GetProcAddress(library, c"InstallLayoutOrTip".as_ptr().cast()) {
            Some(function) => {
                // SAFETY: 系統匯出嘅 InstallLayoutOrTip 簽名為 BOOL WINAPI(PCWSTR, DWORD)。
                let install: unsafe extern "system" fn(*const u16, u32) -> i32 =
                    std::mem::transmute(function);
                let update = |tip: &str, flags| {
                    (install(wide(tip).as_ptr(), flags) != 0)
                        .then_some(())
                        .ok_or(ffi::E_FAIL)
                };
                // 先啟用新設定檔，再移除目前用戶所選的另一個 Oxide 項目。
                (|| {
                    let hong_kong = (language == InputLanguage::HongKong)
                        .then(user_languages::HongKongPreferences::prepare)
                        .transpose()?;
                    let selected_tip = language.input_tip();
                    let previous_tip = previous.input_tip();
                    let install_list = hong_kong.as_ref().map_or_else(
                        || selected_tip.clone(),
                        |preferences| preferences.install_list(),
                    );
                    let verify = |language, expected| {
                        user_enabled(language).and_then(|enabled| {
                            if enabled == expected {
                                Ok(())
                            } else {
                                Err(ffi::E_FAIL)
                            }
                        })
                    };
                    let mut disabled_previous = false;
                    let result = (|| {
                        update(&install_list, 0)?;
                        verify(language, true)?;
                        if let Some(preferences) = &hong_kong {
                            preferences.verify()?;
                        }
                        if previous_enabled {
                            disabled_previous = true;
                            update(&previous_tip, DISABLE_LAYOUT)?;
                            verify(previous, false)?;
                        }
                        if let Some(preferences) = &hong_kong {
                            preferences.remove_other_mappings()?;
                        }
                        Ok(())
                    })();
                    if result.is_err() {
                        if !new_was_enabled {
                            let _ = update(&selected_tip, DISABLE_LAYOUT);
                        }
                        if let Some(preferences) = &hong_kong {
                            preferences.restore();
                        }
                        if disabled_previous {
                            let _ = update(&previous_tip, 0);
                        }
                    }
                    result
                })()
            }
            None => Err(win32_error(GetLastError() as i32)),
        };
        FreeLibrary(library);
        result
    }
}

pub(crate) fn change_profile(activate: bool, language: InputLanguage) -> Result<(), HResult> {
    const FOR_SESSION: u32 = 0x2000_0000;
    const ENABLE_PROFILE: u32 = 1;
    const IGNORE_INPUT_LANGUAGE: u32 = 4;
    const FREE_UNUSED_LIBRARIES: u32 = 1;
    // SAFETY: COM 工作階段涵蓋執行緒管理器及設定檔操作，介面使用對應 IID 嘅 vtable。
    unsafe {
        let _apartment = ComApartment::enter()?;
        let thread = ffi::create_instance(&ffi::CLSID_TF_ThreadMgr, &ffi::IID_ITfThreadMgr)?;
        let thread_vtbl = ffi::vtable::<ThreadManagerVtbl>(thread.as_raw());
        let mut client = 0;
        // 背景程序也必須先啟用自己的 TSF 執行緒，才能切換桌面的輸入法。
        let hr = (thread_vtbl.activate)(thread.as_raw(), &mut client);
        if hr < 0 {
            return Err(hr);
        }
        let manager = match profiles() {
            Ok(manager) => manager,
            Err(hr) => {
                (thread_vtbl.deactivate)(thread.as_raw());
                return Err(hr);
            }
        };
        let raw = manager.as_raw();
        let vtbl = ffi::vtable::<ProfileMgrVtbl>(raw);
        let result = if activate {
            let hr = (vtbl.activate_profile)(
                raw,
                INPUT_PROCESSOR,
                language as u16,
                &CLSID,
                &PROFILE,
                ptr::null_mut(),
                FOR_SESSION | ENABLE_PROFILE | IGNORE_INPUT_LANGUAGE,
            );
            crate::diagnostics::result("profile", "restart_activate", hr);
            hr
        } else {
            let hr = (vtbl.deactivate_profile)(
                raw,
                INPUT_PROCESSOR,
                language as u16,
                &CLSID,
                &PROFILE,
                ptr::null_mut(),
                FOR_SESSION,
            );
            crate::diagnostics::result("profile", "restart_deactivate", hr);
            // 讓 TSF 放開已停用的服務。由另一個程序重新啟用，讓 COM 重建介面。
            let released = (vtbl.release_processor)(raw, &CLSID, FREE_UNUSED_LIBRARIES);
            crate::diagnostics::result("profile", "restart_release", released);
            if hr < 0 {
                hr
            } else {
                released
            }
        };
        (thread_vtbl.deactivate)(thread.as_raw());
        if result != ffi::S_OK {
            Err(result)
        } else {
            Ok(())
        }
    }
}
// SAFETY: 呼叫時 COM 已初始化，以類別管理器 IID 接管成功輸出。
unsafe fn categories() -> Result<ComPtr, HResult> {
    ffi::create_instance(&ffi::CLSID_TF_CategoryMgr, &ffi::IID_ITfCategoryMgr)
}

// SAFETY: 所引用嘅 GUID 由 Windows 匯入庫提供，具備靜態生命週期。
unsafe fn profile_categories() -> [&'static ffi::Guid; 5] {
    [
        &ffi::GUID_TFCAT_TIP_KEYBOARD,
        &ffi::GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
        &ffi::GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
        &ffi::GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
        &ffi::GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    ]
}

// x86 與 x64 共用 TSF 設定檔，只需在 32 位元 COM 登錄檢視註冊各自的 DLL。
// SAFETY: 路徑來自目前 DLL，以本架構登錄檢視寫入，失敗時只回滾新建項目。
unsafe fn register_class_only(path: &str) -> Result<(), HResult> {
    let (class, class_disposition) = create_key(HKLM, CLASS_KEY)?;
    let mut server_created = false;
    let result = (|| {
        if class_disposition == 1 {
            class.set_string(None, DESCRIPTION).map_err(win32_error)?;
        }
        let (server, disposition) = create_key(class.parent(), "InprocServer32")?;
        if disposition != 1 {
            return Err(win32_error(183));
        }
        server_created = true;
        server.set_string(None, path).map_err(win32_error)?;
        server
            .set_string(Some("ThreadingModel"), "Apartment")
            .map_err(win32_error)
    })();
    if result.is_err() {
        drop(class);
        if class_disposition == 1 {
            let _ = RegDeleteTreeW(HKLM.as_raw(), wide(CLASS_KEY).as_ptr());
        } else if server_created {
            let server = wide(&format!(r"{CLASS_KEY}\InprocServer32"));
            let _ = RegDeleteKeyExW(HKLM.as_raw(), server.as_ptr(), KEY_WOW64_32KEY, 0);
        }
    }
    result
}

// SAFETY: manager 須為設定檔管理器介面，圖標路徑及設定檔 GUID 保留至登記完成。
unsafe fn register_profile(
    manager: Raw,
    language: InputLanguage,
    path: &OsStr,
) -> Result<(), HResult> {
    let desc = wide(DESCRIPTION);
    let icon = wide_os(path);
    let hr = (ffi::vtable::<ProfileMgrVtbl>(manager).register_profile)(
        manager,
        &CLSID,
        language as u16,
        &PROFILE,
        desc.as_ptr(),
        (desc.len() - 1) as u32,
        icon.as_ptr(),
        (icon.len() - 1) as u32,
        0,
        ptr::null_mut(),
        0,
        0, // 由安裝程式以原使用者身分啟用所選語言。
        0,
    );
    if hr == ffi::S_OK {
        Ok(())
    } else {
        Err(hr)
    }
}

// SAFETY: manager 須為已初始化 COM 執行緒持有嘅設定檔管理器。
unsafe fn unregister_profile(manager: Raw, language: InputLanguage) -> Result<(), HResult> {
    let hr = (ffi::vtable::<ProfileMgrVtbl>(manager).unregister_profile)(
        manager,
        &CLSID,
        language as u16,
        &PROFILE,
        0,
    );
    if hr == ffi::S_OK {
        Ok(())
    } else {
        Err(hr)
    }
}

/// 覆蓋安裝可補登記新的語言設定檔，既有的 COM 與其他設定檔仍有效。
pub(crate) fn register_language(language: InputLanguage, path: &OsStr) -> Result<(), HResult> {
    // SAFETY: 工作階段涵蓋管理器引用同登錄呼叫，路徑保持至返回。
    unsafe {
        let _apartment = ComApartment::enter()?;
        let manager = profiles()?;
        register_profile(manager.as_raw(), language, path)
    }
}

pub(crate) fn unregister_language(language: InputLanguage) -> Result<(), HResult> {
    // SAFETY: 管理器喺 COM 工作階段內建立，解除登記完成後先釋放。
    unsafe {
        let _apartment = ComApartment::enter()?;
        if !machine_registered(language)? {
            return Ok(());
        }
        let manager = profiles()?;
        unregister_profile(manager.as_raw(), language)
    }
}

// SAFETY: 初始化 COM 後先使用類別同設定檔管理器，介面先於工作階段釋放。
unsafe fn register_inner(path: &str) -> Result<(), HResult> {
    let _apartment = ComApartment::enter()?;
    let profile_mgr = profiles()?;
    let category_mgr = categories()?;

    let (class, disposition) = create_key(HKLM, CLASS_KEY)?;
    if disposition != 1 {
        // 不覆蓋已安裝的版本；先解除註冊才能重新安裝。
        return Err(win32_error(183));
    }
    let mut profiles_registered = Vec::new();
    let mut categories_registered = Vec::new();
    let result = (|| {
        class.set_string(None, DESCRIPTION).map_err(win32_error)?;
        class
            .set_string(Some(LANGUAGE_VALUE), InputLanguage::HongKong.code())
            .map_err(win32_error)?;
        let (server, _) = create_key(class.parent(), "InprocServer32")?;
        server.set_string(None, path).map_err(win32_error)?;
        server
            .set_string(Some("ThreadingModel"), "Apartment")
            .map_err(win32_error)?;

        for language in InputLanguage::ALL {
            register_profile(profile_mgr.as_raw(), language, OsStr::new(path))?;
            profiles_registered.push(language);
        }

        for category in profile_categories() {
            let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.as_raw()).register_category)(
                category_mgr.as_raw(),
                &CLSID,
                category,
                &CLSID,
            );
            if hr < 0 {
                return Err(hr);
            }
            categories_registered.push(category);
        }
        Ok(())
    })();

    if result.is_err() {
        for category in categories_registered.into_iter().rev() {
            let _ = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.as_raw()).unregister_category)(
                category_mgr.as_raw(),
                &CLSID,
                category,
                &CLSID,
            );
        }
        for language in profiles_registered.into_iter().rev() {
            let _ = unregister_profile(profile_mgr.as_raw(), language);
        }
        drop(class);
        let _ = RegDeleteTreeW(HKLM.as_raw(), wide(CLASS_KEY).as_ptr());
    }
    result
}

// SAFETY: 只喺系統登錄入口使用，DLL 保持載入至讀取模組路徑及完成登錄。
pub unsafe fn register() -> HResult {
    match project_files::dll_path().and_then(|path| {
        if cfg!(target_arch = "x86") {
            register_class_only(&path)
        } else {
            register_inner(&path)
        }
    }) {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

// SAFETY: 由目前載入嘅 DLL 解除對應架構登記，清理期間模組仍然有效。
pub unsafe fn unregister() -> HResult {
    match unregister_owned_view(cfg!(target_arch = "x86")) {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

/// 維護程式只有在確認此登錄檢視指向本安裝後才呼叫。
// SAFETY: 須核對檢視屬於目前安裝，64 位元流程會喺原執行緒成對管理 COM。
pub(crate) unsafe fn unregister_owned_view(x86: bool) -> Result<(), HResult> {
    if x86 {
        remove_com_server(HKLM, CLASS_KEY, 0x0200)
    } else {
        unregister_inner()
    }
}

fn remove_com_server(
    parent: crate::win32::registry::Parent<'_>,
    class: &str,
    view: u32,
) -> Result<(), HResult> {
    Key::remove_tree(parent, class, view).map_err(win32_error)
}

// SAFETY: 清理期間保持管理器同類別 GUID 有效，先釋放介面後結束 COM。
unsafe fn unregister_inner() -> Result<(), HResult> {
    let _apartment = ComApartment::enter()?;
    for language in InputLanguage::ALL {
        if machine_registered(language)? {
            let manager = profiles()?;
            unregister_profile(manager.as_raw(), language)?;
        }
    }

    let manager = categories()?;
    let manager = manager.as_raw();
    let existing = registered_categories(manager)?;
    for category in profile_categories().into_iter().rev() {
        if existing.contains(category) {
            let hr = (ffi::vtable::<CategoryMgrVtbl>(manager).unregister_category)(
                manager, &CLSID, category, &CLSID,
            );
            if hr < 0 {
                return Err(hr);
            }
        }
    }
    remove_com_server(HKLM, CLASS_KEY, 0x0100)
}

#[repr(C)]
// SAFETY: 按 IEnumGUID 嘅 IUnknown、Next 次序宣告；每次只要求一個 GUID，另傳已讀數量。
struct EnumGuidVtbl {
    base: ffi::UnknownVtbl,
    next: unsafe extern "system" fn(Raw, u32, *mut ffi::Guid, *mut u32) -> HResult,
}

// SAFETY: manager 須係 ITfCategoryMgr，列舉指標同 GUID 輸出保持至讀取返回。
unsafe fn registered_categories(manager: Raw) -> Result<Vec<ffi::Guid>, HResult> {
    let mut enumerator = ptr::null_mut();
    let hr = (ffi::vtable::<CategoryMgrVtbl>(manager).enum_categories_in_item)(
        manager,
        &CLSID,
        &mut enumerator,
    );
    let enumerator = ComPtr::from_out(hr, enumerator)?;
    let enumerator = enumerator.as_raw();
    let mut categories = Vec::new();
    loop {
        let (mut guid, mut count) = (ffi::Guid::new(0, 0, 0, [0; 8]), 0);
        let hr =
            (ffi::vtable::<EnumGuidVtbl>(enumerator).next)(enumerator, 1, &mut guid, &mut count);
        if hr < 0 {
            return Err(hr);
        }
        if count == 0 {
            return Ok(categories);
        }
        categories.push(guid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_unregistration_is_independent_of_a_missing_dll_and_retryable() {
        use crate::win32::registry::HKCU;
        let class = format!(r"Software\OxideIME-Test-{}", std::process::id());
        let server = format!(r"{class}\InprocServer32");
        let (key, _) = Key::create(HKCU, &server, 0, 0x0202).unwrap();
        key.set_string(None, r"C:\missing\oxide_ime_v3.0_x86.dll")
            .unwrap();
        drop(key);
        remove_com_server(HKCU, &class, 0x0200).unwrap();
        remove_com_server(HKCU, &class, 0x0200).unwrap();
        assert!(matches!(Key::open(HKCU, &server, 0x0201), Err(2 | 3)));
        assert!(matches!(Key::open(HKCU, &class, 0x0201), Err(2 | 3)));
    }

    #[test]
    fn display_attribute_category_matches_update_script() {
        let expected = ffi::Guid::new(
            0x046b8c80,
            0x1647,
            0x40f7,
            [0x9b, 0x21, 0xb9, 0x3b, 0x81, 0xaa, 0xbc, 0x1b],
        );
        assert_eq!(
            // SAFETY: 讀取 Windows SDK 匯出嘅唯讀顯示屬性 GUID。
            unsafe { ffi::GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER },
            expected
        );
    }

    #[test]
    fn uielement_category_matches_update_script() {
        let expected = ffi::Guid::new(
            0x49d2f9cf,
            0x1f5e,
            0x11d7,
            [0xa6, 0xd3, 0, 6, 0x5b, 0x84, 0x43, 0x5c],
        );
        // SAFETY: 讀取 Windows SDK 匯出嘅唯讀 UIElement GUID。
        assert_eq!(unsafe { ffi::GUID_TFCAT_TIPCAP_UIELEMENTENABLED }, expected);
    }

    #[test]
    fn immersive_category_matches_update_script() {
        let expected = ffi::Guid::new(
            0x13a016df,
            0x560b,
            0x46cd,
            [0x94, 0x7a, 0x4c, 0x3a, 0xf1, 0xe0, 0xe3, 0x5d],
        );
        // SAFETY: 讀取 Windows SDK 匯出嘅唯讀沉浸式輸入 GUID。
        assert_eq!(unsafe { ffi::GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT }, expected);
    }
}
