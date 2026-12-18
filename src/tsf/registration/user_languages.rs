//! 管理 Windows 使用者語言清單中的香港輸入法對應。
use super::{win32_error, InputLanguage};
use crate::{
    tsf::ffi::{self, HResult},
    win32::{registry::Key, wide},
};
use std::ptr;
use windows_sys::Win32::{
    Foundation::ERROR_FILE_NOT_FOUND,
    Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME},
    System::Registry::{
        RegGetValueW, RegSetValueExW, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_MULTI_SZ,
        RRF_RT_REG_MULTI_SZ,
    },
};

pub(crate) const USER_LANGUAGES: &str = r"Control Panel\International\User Profile";
const LANGUAGES: &str = "Languages";
const HONG_KONG: &str = "zh-Hant-HK";
const VALUE_ACCESS: u32 = KEY_QUERY_VALUE | KEY_SET_VALUE;

fn is_hong_kong(tag: &str) -> bool {
    tag.eq_ignore_ascii_case(HONG_KONG) || tag.eq_ignore_ascii_case("zh-HK")
}

fn is_traditional_chinese(tag: &str) -> bool {
    let tag = tag.to_ascii_lowercase();
    matches!(tag.as_str(), "zh-hant" | "zh-hk" | "zh-tw" | "zh-mo") || tag.starts_with("zh-hant-")
}

fn language_tags(buffer: &[u16]) -> Result<Vec<String>, HResult> {
    buffer
        .split(|unit| *unit == 0)
        .take_while(|tag| !tag.is_empty())
        .map(|tag| String::from_utf16(tag).map_err(|_| ffi::E_FAIL))
        .collect()
}

fn read_languages(key: &Key) -> Result<Option<Vec<String>>, HResult> {
    let value = wide(LANGUAGES);
    // SAFETY: 保留登錄鍵及值名，先查容量再按位元組數讀取 MULTI_SZ。
    let read = |buffer, size| unsafe {
        RegGetValueW(
            key.parent().as_raw(),
            ptr::null(),
            value.as_ptr(),
            RRF_RT_REG_MULTI_SZ,
            ptr::null_mut(),
            buffer,
            size,
        )
    };
    let mut size = 0;
    match read(ptr::null_mut(), &mut size) {
        ERROR_FILE_NOT_FOUND => return Ok(None),
        0 => (),
        code => return Err(win32_error(code as i32)),
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    match read(buffer.as_mut_ptr().cast(), &mut size) {
        0 => language_tags(&buffer).map(Some),
        code => Err(win32_error(code as i32)),
    }
}

fn default_languages() -> Result<Vec<String>, HResult> {
    let (mut count, mut size) = (0, 0);
    // SAFETY: 語言清單使用系統回報嘅 UTF-16 容量及獨立計數槽。
    let read = |buffer, count, size| unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, count, buffer, size)
    };
    if read(ptr::null_mut(), &mut count, &mut size) == 0 {
        return Err(win32_error(crate::win32::last_error_code() as i32));
    }
    let mut buffer = vec![0; size as usize];
    if read(buffer.as_mut_ptr(), &mut count, &mut size) == 0 {
        return Err(win32_error(crate::win32::last_error_code() as i32));
    }
    language_tags(&buffer)
}

fn write_languages(key: &Key, tags: &[String]) -> Result<(), HResult> {
    let buffer: Vec<u16> = tags
        .iter()
        .flat_map(|tag| tag.encode_utf16().chain([0]))
        .chain([0])
        .collect();
    // SAFETY: 寫入嘅 MULTI_SZ 包括結尾空字串，容量按位元組計算。
    let result = unsafe {
        RegSetValueExW(
            key.parent().as_raw(),
            wide(LANGUAGES).as_ptr(),
            0,
            REG_MULTI_SZ,
            buffer.as_ptr().cast(),
            (buffer.len() * 2) as u32,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(win32_error(result as i32))
    }
}

fn install_tip(name: &str) -> Option<String> {
    let (langid, profile) = name.split_once(':')?;
    if langid.len() != 4 || !langid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let is_guid = |guid: &[u8]| {
        guid.iter().enumerate().all(|(index, byte)| match index {
            0 => *byte == b'{',
            9 | 14 | 19 | 24 => *byte == b'-',
            37 => *byte == b'}',
            _ => byte.is_ascii_hexdigit(),
        })
    };
    if profile.len() == 8 && profile.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Some(format!("0x{langid}:0x{profile}"))
    } else if profile.len() == 76 && {
        let (first, second) = profile.as_bytes().split_at(38);
        is_guid(first) && is_guid(second)
    } {
        Some(format!("0x{name}"))
    } else {
        None
    }
}

pub(super) struct HongKongPreferences {
    key: Key,
    original: Option<Vec<String>>,
    updated: Vec<String>,
    carried: Vec<(String, String)>,
}

impl HongKongPreferences {
    pub(super) fn prepare() -> Result<Self, HResult> {
        let user = Key::current_user(KEY_READ).map_err(win32_error)?;
        let (key, _) = Key::create(user.parent(), USER_LANGUAGES, 0, KEY_READ | KEY_SET_VALUE)
            .map_err(win32_error)?;
        let original = read_languages(&key)?;
        let mut updated = match &original {
            Some(tags) => tags.clone(),
            None => default_languages()?,
        };
        let first = updated
            .iter()
            .position(|tag| is_traditional_chinese(tag))
            .unwrap_or(updated.len());
        let mut carried = Vec::<(String, String)>::new();
        let selected = InputLanguage::HongKong.tip_value();
        let previous = InputLanguage::Taiwan.tip_value();
        if !updated
            .get(first)
            .is_some_and(|tag| tag.eq_ignore_ascii_case(HONG_KONG))
        {
            // Windows 以語言清單中第一項繁體中文合併顯示同文字系統的鍵盤。
            // input.dll 以 zh-Hant-HK 寫入，即使原始清單使用較短的 zh-HK。
            for (index, tag) in updated.iter().enumerate() {
                if index != first && !tag.eq_ignore_ascii_case("zh-HK") {
                    continue;
                }
                let Some(source) =
                    Key::open_optional(key.parent(), tag, KEY_QUERY_VALUE).map_err(win32_error)?
                else {
                    continue;
                };
                let mut tips: Vec<_> = source
                    .value_names()
                    .map_err(win32_error)?
                    .into_iter()
                    .filter(|name| {
                        !name.eq_ignore_ascii_case(&selected)
                            && !name.eq_ignore_ascii_case(&previous)
                            && !carried
                                .iter()
                                .any(|(_, old)| name.eq_ignore_ascii_case(old))
                    })
                    .filter_map(|name| Some((source.dword(&name)?, install_tip(&name)?, name)))
                    .collect();
                tips.sort_by_key(|(position, _, _)| *position);
                carried.extend(tips.into_iter().map(|(_, tip, name)| (tip, name)));
            }
            updated.retain(|tag| !is_hong_kong(tag));
            updated.insert(first, HONG_KONG.to_owned());
        }
        if let Some(target_key) =
            Key::open_optional(key.parent(), HONG_KONG, KEY_QUERY_VALUE).map_err(win32_error)?
        {
            carried.retain(|(_, name)| target_key.dword(name).is_none());
        }
        if original.as_ref() != Some(&updated) {
            write_languages(&key, &updated)?;
        }
        Ok(Self {
            key,
            original,
            updated,
            carried,
        })
    }

    pub(super) fn install_list(&self) -> String {
        self.carried
            .iter()
            .map(|(tip, _)| tip.clone())
            .chain([InputLanguage::HongKong.input_tip()])
            .collect::<Vec<_>>()
            .join(";")
    }

    pub(super) fn verify(&self) -> Result<(), HResult> {
        let selected = InputLanguage::HongKong.tip_value();
        let tags = read_languages(&self.key)?.ok_or(ffi::E_FAIL)?;
        let first = tags.iter().find(|tag| is_traditional_chinese(tag));
        if !first.is_some_and(|tag| is_hong_kong(tag)) {
            return Err(ffi::E_FAIL);
        }
        let target =
            Key::open(self.key.parent(), HONG_KONG, KEY_QUERY_VALUE).map_err(win32_error)?;
        if target.dword(&selected).is_none() {
            return Err(ffi::E_FAIL);
        }
        Ok(())
    }

    pub(super) fn remove_other_mappings(&self) -> Result<(), HResult> {
        let selected = InputLanguage::HongKong.tip_value();
        let previous = InputLanguage::Taiwan.tip_value();
        let mut removed = Vec::<(Key, String, u32)>::new();
        let result = (|| {
            for tag in self.key.subkeys().map_err(win32_error)? {
                for name in [&previous, &selected] {
                    if name == &selected && tag.eq_ignore_ascii_case(HONG_KONG) {
                        continue;
                    }
                    let Some(key) = Key::open_optional(self.key.parent(), &tag, VALUE_ACCESS)
                        .map_err(win32_error)?
                    else {
                        continue;
                    };
                    if let Some(value) = key.dword(name) {
                        key.remove_value(name).map_err(win32_error)?;
                        removed.push((key, name.clone(), value));
                    }
                }
            }
            Ok(())
        })();
        if result.is_err() {
            for (key, name, value) in removed {
                let _ = key.set_dword(&name, value);
            }
        }
        result
    }

    pub(super) fn restore(&self) {
        if self.original.as_ref() == Some(&self.updated) {
            return;
        }
        if let Ok(target) = Key::open(self.key.parent(), HONG_KONG, VALUE_ACCESS) {
            for (_, name) in &self.carried {
                let _ = target.remove_value(name);
            }
        }
        if read_languages(&self.key).is_ok_and(|tags| tags.as_deref() == Some(&self.updated)) {
            if let Some(original) = &self.original {
                let _ = write_languages(&self.key, original);
            } else {
                let _ = self.key.remove_value(LANGUAGES);
            }
        }
    }
}
