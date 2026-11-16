//! 透過 Windows COM、TSF 與登錄 API 註冊；失敗時回復新建的項目。
use std::ptr;
use std::sync::atomic::Ordering;

use crate::ffi::{self, CategoryMgrVtbl, ComPtr, HResult, ProfileMgrVtbl, Raw};
use crate::{CLSID, LANGUAGE, MODULE, PROFILE};

const CLASS_KEY: &str = r"SOFTWARE\Classes\CLSID\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}";
const DESCRIPTION: &str = "Rust IME（測試版）";
const KEY_WRITE_64: u32 = 0x20006 | 0x100;
const HKEY_LOCAL_MACHINE: Raw = 0x80000002u32 as i32 as isize as Raw;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
fn win32_error(code: i32) -> HResult {
    if code <= 0 {
        code
    } else {
        (0x80070000u32 | code as u32) as i32
    }
}

struct RegistryKey(Raw);
impl Drop for RegistryKey {
    fn drop(&mut self) {
        unsafe {
            ffi::RegCloseKey(self.0);
        }
    }
}

unsafe fn create_key(parent: Raw, path: &str) -> Result<(RegistryKey, u32), HResult> {
    let mut key = ptr::null_mut();
    let mut disposition = 0;
    let status = ffi::RegCreateKeyExW(
        parent,
        wide(path).as_ptr(),
        0,
        ptr::null_mut(),
        0,
        KEY_WRITE_64,
        ptr::null_mut(),
        &mut key,
        &mut disposition,
    );
    if status == 0 {
        Ok((RegistryKey(key), disposition))
    } else {
        Err(win32_error(status))
    }
}

unsafe fn set_string(key: Raw, name: Option<&str>, value: &str) -> Result<(), HResult> {
    let name = name.map(wide);
    let value = wide(value);
    let status = ffi::RegSetValueExW(
        key,
        name.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
        0,
        1,
        value.as_ptr().cast(),
        (value.len() * 2) as u32,
    );
    if status == 0 {
        Ok(())
    } else {
        Err(win32_error(status))
    }
}

pub(crate) unsafe fn module_path() -> Result<String, HResult> {
    let module = MODULE.load(Ordering::Relaxed);
    if module.is_null() {
        return Err(ffi::E_UNEXPECTED);
    }
    let mut path = vec![0u16; 32768];
    let len = ffi::GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) as usize;
    if len == 0 || len >= path.len() {
        return Err(ffi::E_FAIL);
    }
    String::from_utf16(&path[..len]).map_err(|_| ffi::E_FAIL)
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
unsafe fn categories() -> Result<ComPtr, HResult> {
    ffi::create_instance(&ffi::CLSID_TF_CategoryMgr, &ffi::IID_ITfCategoryMgr)
}

unsafe fn register_inner(path: &str) -> Result<(), HResult> {
    let _apartment = ComApartment::enter()?;
    let profile_mgr = profiles()?;
    let category_mgr = categories()?;

    let (class, disposition) = create_key(HKEY_LOCAL_MACHINE, CLASS_KEY)?;
    if disposition != 1 {
        // 不覆蓋已安裝的版本；先解除註冊才能重新安裝。
        return Err(win32_error(183));
    }
    let mut profile_registered = false;
    let mut keyboard_registered = false;
    let mut tray_registered = false;
    let result = (|| {
        set_string(class.0, None, DESCRIPTION)?;
        let (server, _) = create_key(class.0, "InprocServer32")?;
        set_string(server.0, None, path)?;
        set_string(server.0, Some("ThreadingModel"), "Apartment")?;

        let desc: Vec<u16> = DESCRIPTION.encode_utf16().collect();
        let icon: Vec<u16> = path.encode_utf16().collect();
        let hr = (ffi::vtable::<ProfileMgrVtbl>(profile_mgr.0).register_profile)(
            profile_mgr.0,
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

        let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).register_category)(
            category_mgr.0,
            &CLSID,
            &ffi::GUID_TFCAT_TIP_KEYBOARD,
            &CLSID,
        );
        if hr < 0 {
            return Err(hr);
        }
        keyboard_registered = true;
        let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).register_category)(
            category_mgr.0,
            &CLSID,
            &ffi::GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
            &CLSID,
        );
        if hr < 0 {
            return Err(hr);
        }
        tray_registered = true;
        let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).register_category)(
            category_mgr.0,
            &CLSID,
            &ffi::GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
            &CLSID,
        );
        if hr < 0 {
            return Err(hr);
        }
        Ok(())
    })();

    if result.is_err() {
        if tray_registered {
            let _ = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).unregister_category)(
                category_mgr.0,
                &CLSID,
                &ffi::GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
                &CLSID,
            );
        }
        if keyboard_registered {
            let _ = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).unregister_category)(
                category_mgr.0,
                &CLSID,
                &ffi::GUID_TFCAT_TIP_KEYBOARD,
                &CLSID,
            );
        }
        if profile_registered {
            let _ = (ffi::vtable::<ProfileMgrVtbl>(profile_mgr.0).unregister_profile)(
                profile_mgr.0,
                &CLSID,
                LANGUAGE,
                &PROFILE,
                0,
            );
        }
        drop(class);
        let _ = ffi::RegDeleteTreeW(HKEY_LOCAL_MACHINE, wide(CLASS_KEY).as_ptr());
    }
    result
}

pub unsafe fn register() -> HResult {
    match module_path().and_then(|path| register_inner(&path)) {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

pub unsafe fn unregister() -> HResult {
    match unregister_inner() {
        Ok(()) => ffi::S_OK,
        Err(hr) => hr,
    }
}

/// 已安裝舊版時，只更新指定支援類別，不重建既有設定檔。
pub unsafe fn install_capability(install: bool, category: *const ffi::Guid) -> HResult {
    let result = (|| {
        let _apartment = ComApartment::enter()?;
        let category_mgr = categories()?;
        let table = ffi::vtable::<CategoryMgrVtbl>(category_mgr.0);
        let hr = if install {
            (table.register_category)(category_mgr.0, &CLSID, category, &CLSID)
        } else {
            (table.unregister_category)(category_mgr.0, &CLSID, category, &CLSID)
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
    let profile_mgr = profiles()?;
    let category_mgr = categories()?;
    let hr = (ffi::vtable::<ProfileMgrVtbl>(profile_mgr.0).unregister_profile)(
        profile_mgr.0,
        &CLSID,
        LANGUAGE,
        &PROFILE,
        0,
    );
    if hr < 0 {
        return Err(hr);
    }
    let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).unregister_category)(
        category_mgr.0,
        &CLSID,
        &ffi::GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
        &CLSID,
    );
    if hr < 0 {
        return Err(hr);
    }
    let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).unregister_category)(
        category_mgr.0,
        &CLSID,
        &ffi::GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
        &CLSID,
    );
    if hr < 0 {
        return Err(hr);
    }
    let hr = (ffi::vtable::<CategoryMgrVtbl>(category_mgr.0).unregister_category)(
        category_mgr.0,
        &CLSID,
        &ffi::GUID_TFCAT_TIP_KEYBOARD,
        &CLSID,
    );
    if hr < 0 {
        return Err(hr);
    }
    let status = ffi::RegDeleteTreeW(HKEY_LOCAL_MACHINE, wide(CLASS_KEY).as_ptr());
    if status == 0 || status == 2 {
        Ok(())
    } else {
        Err(win32_error(status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
