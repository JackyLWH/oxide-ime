//! 透過 Windows COM、TSF 與登錄 API 註冊；失敗時回復新建的項目。
use crate::win32::{
    registry::{self, Key, HKLM},
    wide,
};
use std::ptr;
use windows_sys::Win32::{
    Foundation::{FreeLibrary, GetLastError},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

use super::ffi::{self, CategoryMgrVtbl, ComPtr, HResult, ProfileMgrVtbl, Raw, ThreadManagerVtbl};
use super::{CLSID, LANGUAGE, PROFILE};
use crate::project_files;

const CLASS_KEY: &str = r"SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}";
pub(crate) const SERVER_KEY: &str =
    r"SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\InprocServer32";
pub(crate) const PROFILE_KEY: &str = concat!(
    r"SOFTWARE\Microsoft\CTF\TIP\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}",
    r"\LanguageProfile\0x00000404\{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}"
);
const INPUT_PROFILE: &str =
    "0x0404:{4BD0700E-5DD1-4310-A9D2-F3D579D54730}{21A75529-20A1-4CF2-B7D8-1BB94267E1C9}";
const DESCRIPTION: &str = crate::PRODUCT_NAME;
const KEY_WRITE_VIEW: u32 = 0x20006
    | if cfg!(target_arch = "x86") {
        0x200
    } else {
        0x100
    };

fn win32_error(code: i32) -> HResult {
    if code <= 0 {
        code
    } else {
        (0x80070000u32 | code as u32) as i32
    }
}

unsafe fn create_key(parent: Raw, path: &str) -> Result<(Key, u32), HResult> {
    Key::create(parent, path, 0, KEY_WRITE_VIEW).map_err(win32_error)
}

struct ComApartment(bool);
impl ComApartment {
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
            unsafe {
                ffi::CoUninitialize();
            }
        }
    }
}

unsafe fn profiles() -> Result<ComPtr, HResult> {
    ffi::create_instance(
        &ffi::CLSID_TF_InputProcessorProfiles,
        &ffi::IID_ITfInputProcessorProfileMgr,
    )
}

pub(crate) fn profile_is_active() -> bool {
    unsafe {
        let Ok(_apartment) = ComApartment::enter() else {
            return false;
        };
        let Ok(manager) = profiles() else {
            return false;
        };
        let manager = manager.as_raw();
        let mut active = std::mem::MaybeUninit::<ffi::InputProcessorProfile>::uninit();
        let hr = (ffi::vtable::<ProfileMgrVtbl>(manager).get_active_profile)(
            manager,
            &ffi::GUID_TFCAT_TIP_KEYBOARD,
            active.as_mut_ptr(),
        );
        if hr != ffi::S_OK {
            return false;
        }
        let active = active.assume_init();
        active.clsid == CLSID && active.profile == PROFILE
    }
}

pub(crate) fn enable_profile_for_user() -> Result<(), HResult> {
    unsafe {
        let _registered = Key::open(HKLM, PROFILE_KEY, 0x0101).map_err(win32_error)?;
        let _apartment = ComApartment::enter()?;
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
                let install: unsafe extern "system" fn(*const u16, u32) -> i32 =
                    std::mem::transmute(function);
                // 使用零旗標加入目前使用者的鍵盤清單，沿用現有鍵盤及預設值。
                if install(wide(INPUT_PROFILE).as_ptr(), 0) != 0 {
                    Ok(())
                } else {
                    Err(ffi::E_FAIL)
                }
            }
            None => Err(win32_error(GetLastError() as i32)),
        };
        FreeLibrary(library);
        result
    }
}

pub(crate) fn change_profile(activate: bool) -> Result<(), HResult> {
    const INPUT_PROCESSOR: u32 = 1;
    const FOR_SESSION: u32 = 0x2000_0000;
    const ENABLE_PROFILE: u32 = 1;
    const IGNORE_INPUT_LANGUAGE: u32 = 4;
    const FREE_UNUSED_LIBRARIES: u32 = 1;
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
                LANGUAGE,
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
                LANGUAGE,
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
        if result < 0 {
            Err(result)
        } else {
            Ok(())
        }
    }
}
unsafe fn categories() -> Result<ComPtr, HResult> {
    ffi::create_instance(&ffi::CLSID_TF_CategoryMgr, &ffi::IID_ITfCategoryMgr)
}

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
unsafe fn register_class_only(path: &str) -> Result<(), HResult> {
    let (class, class_disposition) = create_key(HKLM, CLASS_KEY)?;
    let mut server_created = false;
    let result = (|| {
        if class_disposition == 1 {
            class.set_string(None, DESCRIPTION).map_err(win32_error)?;
        }
        let (server, disposition) = create_key(class.0, "InprocServer32")?;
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
            let _ = registry::RegDeleteTreeW(HKLM, wide(CLASS_KEY).as_ptr());
        } else if server_created {
            let server = wide(&format!(r"{CLASS_KEY}\InprocServer32"));
            let _ = registry::RegDeleteKeyExW(HKLM, server.as_ptr(), 0x200, 0);
        }
    }
    result
}

unsafe fn register_inner(path: &str) -> Result<(), HResult> {
    let _apartment = ComApartment::enter()?;
    let profile_mgr = profiles()?;
    let category_mgr = categories()?;

    let (class, disposition) = create_key(HKLM, CLASS_KEY)?;
    if disposition != 1 {
        // 不覆蓋已安裝的版本；先解除註冊才能重新安裝。
        return Err(win32_error(183));
    }
    let mut profile_registered = false;
    let mut categories_registered = Vec::new();
    let result = (|| {
        class.set_string(None, DESCRIPTION).map_err(win32_error)?;
        let (server, _) = create_key(class.0, "InprocServer32")?;
        server.set_string(None, path).map_err(win32_error)?;
        server
            .set_string(Some("ThreadingModel"), "Apartment")
            .map_err(win32_error)?;

        let desc: Vec<u16> = DESCRIPTION.encode_utf16().collect();
        let icon: Vec<u16> = path.encode_utf16().collect();
        let hr = (ffi::vtable::<ProfileMgrVtbl>(profile_mgr.as_raw()).register_profile)(
            profile_mgr.as_raw(),
            &CLSID,
            LANGUAGE,
            &PROFILE,
            desc.as_ptr(),
            desc.len() as u32,
            icon.as_ptr(),
            icon.len() as u32,
            0,
            ptr::null_mut(),
            0,
            0,
            0,
        );
        if hr < 0 {
            return Err(hr);
        }
        profile_registered = true;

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
        if profile_registered {
            let _ = (ffi::vtable::<ProfileMgrVtbl>(profile_mgr.as_raw()).unregister_profile)(
                profile_mgr.as_raw(),
                &CLSID,
                LANGUAGE,
                &PROFILE,
                0,
            );
        }
        drop(class);
        let _ = registry::RegDeleteTreeW(HKLM, wide(CLASS_KEY).as_ptr());
    }
    result
}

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

pub unsafe fn unregister() -> HResult {
    match unregister_owned_view(cfg!(target_arch = "x86")) {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

/// 維護程式只有在確認此登錄檢視指向本安裝後才呼叫。
pub(crate) unsafe fn unregister_owned_view(x86: bool) -> Result<(), HResult> {
    if x86 {
        remove_com_server(HKLM, CLASS_KEY, 0x0200)
    } else {
        unregister_inner()
    }
}

unsafe fn remove_com_server(parent: Raw, class: &str, view: u32) -> Result<(), HResult> {
    let server = wide(&format!(r"{class}\InprocServer32"));
    match registry::RegDeleteKeyExW(parent, server.as_ptr(), view, 0) {
        0 | 2 | 3 => Ok(()),
        code => Err(win32_error(code)),
    }
}

/// 已安裝舊版時，只更新指定支援類別，不重建既有設定檔。
pub unsafe fn install_capability(install: bool, category: *const ffi::Guid) -> HResult {
    let result = (|| {
        let _apartment = ComApartment::enter()?;
        let category_mgr = categories()?;
        let table = ffi::vtable::<CategoryMgrVtbl>(category_mgr.as_raw());
        let hr = if install {
            (table.register_category)(category_mgr.as_raw(), &CLSID, category, &CLSID)
        } else {
            (table.unregister_category)(category_mgr.as_raw(), &CLSID, category, &CLSID)
        };
        if hr < 0 {
            Err(hr)
        } else {
            Ok(())
        }
    })();
    match result {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

unsafe fn unregister_inner() -> Result<(), HResult> {
    let _apartment = ComApartment::enter()?;
    match Key::open(HKLM, PROFILE_KEY, 0x0101) {
        Ok(_) => {
            let manager = profiles()?;
            let manager = manager.as_raw();
            let hr = (ffi::vtable::<ProfileMgrVtbl>(manager).unregister_profile)(
                manager, &CLSID, LANGUAGE, &PROFILE, 0,
            );
            if hr < 0 {
                return Err(hr);
            }
        }
        Err(2 | 3) => (),
        Err(code) => return Err(win32_error(code)),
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
    match registry::RegDeleteTreeW(HKLM, wide(CLASS_KEY).as_ptr()) {
        0 | 2 | 3 => Ok(()),
        code => Err(win32_error(code)),
    }
}

#[repr(C)]
struct EnumGuidVtbl {
    base: ffi::UnknownVtbl,
    next: unsafe extern "system" fn(Raw, u32, *mut ffi::Guid, *mut u32) -> HResult,
}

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
        unsafe {
            let (key, _) = Key::create(HKCU, &server, 0, 0x0202).unwrap();
            key.set_string(None, r"C:\missing\oxide_ime_v3.0_x86.dll")
                .unwrap();
            drop(key);
            remove_com_server(HKCU, &class, 0x0200).unwrap();
            remove_com_server(HKCU, &class, 0x0200).unwrap();
            assert!(matches!(Key::open(HKCU, &server, 0x0201), Err(2 | 3)));
            assert_eq!(
                registry::RegDeleteKeyExW(HKCU, wide(&class).as_ptr(), 0x0200, 0),
                0
            );
        }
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
        assert_eq!(unsafe { ffi::GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT }, expected);
    }
}
