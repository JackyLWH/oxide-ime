//! 管理登錄控制代碼，並保留呼叫者指定的 x64／x86 登錄檢視。
use super::{wide, wide_os};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::ptr;
pub(crate) use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER as HKCU, HKEY_LOCAL_MACHINE as HKLM,
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_INVALID_PARAMETER, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS,
        ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    },
    Storage::FileSystem::DELETE,
    System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW,
        RegEnumValueW, RegGetValueW, RegOpenCurrentUser, RegOpenKeyExW, RegSetValueExW, HKEY,
        KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD, REG_SZ,
        RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    },
};

pub(crate) struct Key(pub(crate) HKEY);

// HKEY 可跨執行緒使用。Key 獨佔一次 RegCloseKey；服務端以 Mutex 協調模式讀寫。
unsafe impl Send for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub(crate) unsafe fn open(parent: HKEY, path: &str, access: u32) -> Result<Self, i32> {
        let mut key = ptr::null_mut();
        match RegOpenKeyExW(parent, wide(path).as_ptr(), 0, access, &mut key) {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(code as i32),
        }
    }

    pub(crate) unsafe fn open_optional(
        parent: HKEY,
        path: &str,
        access: u32,
    ) -> Result<Option<Self>, i32> {
        match Self::open(parent, path, access) {
            Ok(key) => Ok(Some(key)),
            Err(code) if matches!(code as u32, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) => {
                Ok(None)
            }
            Err(code) => Err(code),
        }
    }

    pub(crate) fn current_user(access: u32) -> Result<Self, i32> {
        let mut key = ptr::null_mut();
        match unsafe { RegOpenCurrentUser(access, &mut key) } {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(code as i32),
        }
    }

    pub(crate) unsafe fn remove_tree(parent: HKEY, path: &str, view: u32) -> Result<(), i32> {
        let (container, name) = path
            .rsplit_once('\\')
            .ok_or(ERROR_INVALID_PARAMETER as i32)?;
        let access = view | DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | KEY_SET_VALUE;
        let Some(key) = Self::open_optional(parent, container, access)? else {
            return Ok(());
        };
        match RegDeleteTreeW(key.0, wide(name).as_ptr()) {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            code => Err(code as i32),
        }
    }

    pub(crate) fn subkeys(&self) -> Result<Vec<String>, i32> {
        enum_names(256, |index, buffer, len| unsafe {
            RegEnumKeyExW(
                self.0,
                index,
                buffer,
                len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        })
    }

    pub(crate) fn value_names(&self) -> Result<Vec<String>, i32> {
        enum_names(16_384, |index, buffer, len| unsafe {
            RegEnumValueW(
                self.0,
                index,
                buffer,
                len,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        })
    }

    pub(crate) fn string(&self, name: Option<&str>) -> Result<Option<OsString>, i32> {
        let name = name.map(wide);
        let name = name.as_ref().map_or(ptr::null(), |name| name.as_ptr());
        let read = |buffer: *mut c_void, size: &mut u32| unsafe {
            RegGetValueW(
                self.0,
                ptr::null(),
                name,
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buffer,
                size,
            )
        };
        let mut size = 0;
        match read(ptr::null_mut(), &mut size) {
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_SUCCESS => (),
            code => return Err(code as i32),
        }
        // Windows 可表示的執行檔路徑，另留位置給零結尾及 Run 項目的參數。
        if size > (32_768 + 32) * 2 {
            return Err(ERROR_MORE_DATA as i32);
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
        match read(buffer.as_mut_ptr().cast(), &mut size) {
            ERROR_SUCCESS => {
                let end = buffer
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(buffer.len());
                Ok(Some(OsString::from_wide(&buffer[..end])))
            }
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => Err(code as i32),
        }
    }

    pub(crate) fn remove_value(&self, name: &str) -> Result<(), i32> {
        match unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            code => Err(code as i32),
        }
    }

    pub(crate) fn dword(&self, name: &str) -> Option<u32> {
        unsafe { read_dword(self.0, ptr::null(), name) }
    }

    pub(crate) fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        let rc = unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                REG_DWORD,
                (&value as *const u32).cast(),
                4,
            )
        };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("無法寫入登錄設定（{rc}）"))
        }
    }

    pub(crate) fn set_string(
        &self,
        name: Option<&str>,
        value: impl AsRef<OsStr>,
    ) -> Result<(), i32> {
        let name = name.map(wide);
        let value = wide_os(value.as_ref());
        let rc = unsafe {
            RegSetValueExW(
                self.0,
                name.as_ref().map_or(ptr::null(), |name| name.as_ptr()),
                0,
                REG_SZ,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        };
        if rc == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(rc as i32)
        }
    }

    pub(crate) unsafe fn create(
        parent: HKEY,
        path: &str,
        options: u32,
        access: u32,
    ) -> Result<(Self, u32), i32> {
        let mut key = ptr::null_mut();
        let mut disposition = 0;
        let rc = RegCreateKeyExW(
            parent,
            wide(path).as_ptr(),
            0,
            ptr::null(),
            options,
            access,
            ptr::null(),
            &mut key,
            &mut disposition,
        );
        if rc == ERROR_SUCCESS {
            Ok((Self(key), disposition))
        } else {
            Err(rc as i32)
        }
    }
}

fn enum_names(
    capacity: usize,
    mut read: impl FnMut(u32, *mut u16, &mut u32) -> u32,
) -> Result<Vec<String>, i32> {
    let mut names = Vec::new();
    let mut buffer = vec![0; capacity];
    for index in 0.. {
        let mut len = capacity as u32;
        match read(index, buffer.as_mut_ptr(), &mut len) {
            ERROR_SUCCESS => names.push(String::from_utf16_lossy(&buffer[..len as usize])),
            ERROR_NO_MORE_ITEMS => return Ok(names),
            code => return Err(code as i32),
        }
    }
    unreachable!()
}

/// subkey 可為空指標，或指向有效、以 NUL 結束的 UTF-16 路徑。
pub(crate) unsafe fn read_dword(key: HKEY, subkey: *const u16, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4;
    let rc = RegGetValueW(
        key,
        subkey,
        wide(name).as_ptr(),
        RRF_RT_REG_DWORD,
        ptr::null_mut(),
        (&mut value as *mut u32).cast(),
        &mut size,
    );
    (rc == ERROR_SUCCESS && size == 4).then_some(value)
}
