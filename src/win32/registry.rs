//! 管理登錄控制代碼，並保留呼叫者指定的 x64／x86 登錄檢視。
use super::{wide, wide_os};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::ptr;
use windows_sys::Win32::System::Registry::{
    RegEnumKeyExW, RegEnumValueW, RegOpenCurrentUser, KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE,
    KEY_SET_VALUE,
};
use windows_sys::Win32::{Foundation::ERROR_NO_MORE_ITEMS, Storage::FileSystem::DELETE};

type Raw = *mut c_void;
pub(crate) const HKCU: Raw = 0x8000_0001u32 as i32 as isize as Raw;
pub(crate) const HKLM: Raw = 0x8000_0002u32 as i32 as isize as Raw;

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        parent: Raw,
        path: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        access: u32,
        security: Raw,
        key: *mut Raw,
        disposition: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: Raw) -> i32;
    fn RegOpenKeyExW(
        parent: Raw,
        path: *const u16,
        options: u32,
        access: u32,
        key: *mut Raw,
    ) -> i32;
    fn RegDeleteValueW(key: Raw, name: *const u16) -> i32;
    pub(crate) fn RegGetValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: Raw,
        size: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: Raw,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        size: u32,
    ) -> i32;
    pub(crate) fn RegDeleteKeyExW(key: Raw, subkey: *const u16, access: u32, reserved: u32) -> i32;
    pub(crate) fn RegDeleteTreeW(key: Raw, subkey: *const u16) -> i32;
}

pub(crate) struct Key(pub(crate) Raw);

// HKEY 可跨執行緒使用。Key 獨佔一次 RegCloseKey；服務端以 Mutex 協調模式讀寫。
unsafe impl Send for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub(crate) unsafe fn open(parent: Raw, path: &str, access: u32) -> Result<Self, i32> {
        let mut key = ptr::null_mut();
        let rc = RegOpenKeyExW(parent, wide(path).as_ptr(), 0, access, &mut key);
        if rc == 0 {
            Ok(Self(key))
        } else {
            Err(rc)
        }
    }

    pub(crate) unsafe fn open_optional(
        parent: Raw,
        path: &str,
        access: u32,
    ) -> Result<Option<Self>, i32> {
        match Self::open(parent, path, access) {
            Ok(key) => Ok(Some(key)),
            Err(2 | 3) => Ok(None),
            Err(code) => Err(code),
        }
    }

    pub(crate) fn current_user(access: u32) -> Result<Self, i32> {
        let mut key = ptr::null_mut();
        match unsafe { RegOpenCurrentUser(access, &mut key) } {
            0 => Ok(Self(key)),
            code => Err(code as i32),
        }
    }

    pub(crate) unsafe fn remove_tree(parent: Raw, path: &str, view: u32) -> Result<(), i32> {
        let (container, name) = path.rsplit_once('\\').ok_or(87)?;
        let access = view | DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | KEY_SET_VALUE;
        let Some(key) = Self::open_optional(parent, container, access)? else {
            return Ok(());
        };
        match RegDeleteTreeW(key.0, wide(name).as_ptr()) {
            0 | 2 | 3 => Ok(()),
            code => Err(code),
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
        let read = |buffer: Raw, size: &mut u32| unsafe {
            RegGetValueW(self.0, ptr::null(), name, 2, ptr::null_mut(), buffer, size)
        };
        let mut size = 0;
        match read(ptr::null_mut(), &mut size) {
            2 => return Ok(None), // ERROR_FILE_NOT_FOUND
            0 => (),
            rc => return Err(rc),
        }
        // Windows 可表示的執行檔路徑，另留位置給零結尾及 Run 項目的參數。
        if size > (32_768 + 32) * 2 {
            return Err(234); // ERROR_MORE_DATA
        }
        let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
        match read(buffer.as_mut_ptr().cast(), &mut size) {
            0 => {
                let end = buffer
                    .iter()
                    .position(|unit| *unit == 0)
                    .unwrap_or(buffer.len());
                Ok(Some(OsString::from_wide(&buffer[..end])))
            }
            2 => Ok(None),
            rc => Err(rc),
        }
    }

    pub(crate) fn remove_value(&self, name: &str) -> Result<(), i32> {
        match unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) } {
            0 | 2 => Ok(()),
            rc => Err(rc),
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
                4,
                (&value as *const u32).cast(),
                4,
            )
        };
        if rc == 0 {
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
                1,
                value.as_ptr().cast(),
                (value.len() * 2) as u32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(rc)
        }
    }

    pub(crate) unsafe fn create(
        parent: Raw,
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
            ptr::null_mut(),
            options,
            access,
            ptr::null_mut(),
            &mut key,
            &mut disposition,
        );
        if rc == 0 {
            Ok((Self(key), disposition))
        } else {
            Err(rc)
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
            0 => names.push(String::from_utf16_lossy(&buffer[..len as usize])),
            ERROR_NO_MORE_ITEMS => return Ok(names),
            code => return Err(code as i32),
        }
    }
    unreachable!()
}

/// subkey 可為空指標，或指向有效、以 NUL 結束的 UTF-16 路徑。
pub(crate) unsafe fn read_dword(key: Raw, subkey: *const u16, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4;
    let rc = RegGetValueW(
        key,
        subkey,
        wide(name).as_ptr(),
        0x10,
        ptr::null_mut(),
        (&mut value as *mut u32).cast(),
        &mut size,
    );
    (rc == 0 && size == 4).then_some(value)
}
