//! 管理登錄控制代碼，並保留呼叫者指定的 x64／x86 登錄檢視。
use super::{wide, wide_os};
use std::ffi::{c_void, OsStr, OsString};
use std::os::windows::ffi::OsStringExt;
use std::ptr;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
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

pub(crate) struct Key(HKEY);

#[derive(Clone, Copy)]
pub(crate) enum Parent<'a> {
    User,
    Machine,
    Open(&'a Key),
}

pub(crate) const HKCU: Parent<'static> = Parent::User;
pub(crate) const HKLM: Parent<'static> = Parent::Machine;

impl Parent<'_> {
    pub(crate) fn as_raw(self) -> HKEY {
        match self {
            Self::User => HKEY_CURRENT_USER,
            Self::Machine => HKEY_LOCAL_MACHINE,
            Self::Open(key) => key.0,
        }
    }
}

// SAFETY: HKEY 可跨執行緒使用。Key 獨佔一次 RegCloseKey；服務端以 Mutex 協調模式讀寫。
unsafe impl Send for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Key 只接管成功開啟嘅控制代碼，析構時只關閉一次。
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    pub(crate) fn parent(&self) -> Parent<'_> {
        Parent::Open(self)
    }

    pub(crate) fn open(parent: Parent<'_>, path: &str, access: u32) -> Result<Self, i32> {
        let mut key = ptr::null_mut();
        // SAFETY: 父鍵借用同 NUL 結尾路徑保持至返回，輸出槽獨立可寫。
        match unsafe { RegOpenKeyExW(parent.as_raw(), wide(path).as_ptr(), 0, access, &mut key) } {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(code as i32),
        }
    }

    pub(crate) fn open_optional(
        parent: Parent<'_>,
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
        // SAFETY: 開啟目前身分嘅使用者鍵，成功先接管輸出。
        match unsafe { RegOpenCurrentUser(access, &mut key) } {
            ERROR_SUCCESS => Ok(Self(key)),
            code => Err(code as i32),
        }
    }

    pub(crate) fn remove_tree(parent: Parent<'_>, path: &str, view: u32) -> Result<(), i32> {
        let (container, name) = path
            .rsplit_once('\\')
            .ok_or(ERROR_INVALID_PARAMETER as i32)?;
        let access = view | DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | KEY_SET_VALUE;
        let Some(key) = Self::open_optional(parent, container, access)? else {
            return Ok(());
        };
        // SAFETY: 父鍵仍開啟，子鍵名稱以 NUL 結尾。
        match unsafe { RegDeleteTreeW(key.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
            code => Err(code as i32),
        }
    }

    pub(crate) fn subkeys(&self) -> Result<Vec<String>, i32> {
        // SAFETY: enum_names 提供可寫 UTF-16 緩衝區，len 係單元容量。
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
        // SAFETY: enum_names 每次按實際陣列容量重設 len，唔要求讀取值資料。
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
        // SAFETY: 名稱由外層緩衝區持有，空指標查詢長度後按位元組數配置。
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
        // SAFETY: 借用已開啟嘅鍵，值名以 NUL 結尾。
        match unsafe { RegDeleteValueW(self.0, wide(name).as_ptr()) } {
            ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
            code => Err(code as i32),
        }
    }

    pub(crate) fn dword(&self, name: &str) -> Option<u32> {
        read_dword(self.parent(), None, name)
    }

    pub(crate) fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        // SAFETY: REG_DWORD 來源指向存活嘅四位元組整數。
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
        // SAFETY: REG_SZ 緩衝區含終止符，傳入長度以位元組計算。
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

    pub(crate) fn create(
        parent: Parent<'_>,
        path: &str,
        options: u32,
        access: u32,
    ) -> Result<(Self, u32), i32> {
        let mut key = ptr::null_mut();
        let mut disposition = 0;
        // SAFETY: 父鍵及路徑保持有效，控制代碼同 disposition 分別寫入獨立輸出。
        let rc = unsafe {
            RegCreateKeyExW(
                parent.as_raw(),
                wide(path).as_ptr(),
                0,
                ptr::null(),
                options,
                access,
                ptr::null(),
                &mut key,
                &mut disposition,
            )
        };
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

pub(crate) fn read_dword(key: Parent<'_>, subkey: Option<&str>, name: &str) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4;
    let subkey = subkey.map(wide);
    // SAFETY: 子鍵可為空，值名有效，輸出只容納一個 DWORD。
    let rc = unsafe {
        RegGetValueW(
            key.as_raw(),
            subkey.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            wide(name).as_ptr(),
            RRF_RT_REG_DWORD,
            ptr::null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    (rc == ERROR_SUCCESS && size == 4).then_some(value)
}
