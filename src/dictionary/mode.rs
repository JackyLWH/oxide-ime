//! 輸入方案、查碼規則及字根對照。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum InputMode {
    #[default]
    Cangjie,
    Quick,
    Stroke,
    Jyutping,
}

impl InputMode {
    pub(crate) fn supports_smart(self) -> bool {
        matches!(self, Self::Cangjie | Self::Quick | Self::Jyutping)
    }

    pub(crate) fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Cangjie),
            1 => Some(Self::Quick),
            2 => Some(Self::Stroke),
            3 => Some(Self::Jyutping),
            _ => None,
        }
    }

    pub(crate) fn accepts_code(self, code: &[u8]) -> bool {
        !code.is_empty()
            && match self {
                Self::Stroke => code.iter().all(|key| b"hspnz*".contains(key)),
                Self::Cangjie | Self::Quick => code.iter().all(u8::is_ascii_lowercase),
                Self::Jyutping => false,
            }
    }

    pub(crate) fn accepts_lookup(self, keys: &[u8]) -> bool {
        !keys.is_empty()
            && keys.iter().all(|key| {
                key.is_ascii_lowercase() || (self == Self::Stroke && (b'4'..=b'9').contains(key))
            })
    }
}

const CANGJIE_ROOTS: [char; 26] = [
    '日', '月', '金', '木', '水', '火', '土', '竹', '戈', '十', '大', '中', '一', '弓', '人', '心',
    '手', '口', '尸', '廿', '山', '女', '田', '難', '卜', '重',
];

/// 倉頡與速成共用字根，回查多組字碼時保留分隔空格。
pub(crate) fn cangjie_roots(code: &str) -> String {
    code.bytes()
        .map(|ch| {
            let ch = ch.to_ascii_lowercase();
            if ch.is_ascii_lowercase() {
                CANGJIE_ROOTS[(ch - b'a') as usize]
            } else {
                ch as char
            }
        })
        .collect()
}

/// 英文字母及小鍵盤按鍵轉為 Rime 筆劃碼。
pub(crate) fn stroke_code_for_key(key: char) -> Option<char> {
    Some(match key.to_ascii_lowercase() {
        'u' | '7' => 'h',
        'i' | '8' => 's',
        'o' | '9' => 'p',
        'j' | '4' => 'n',
        'k' | '5' => 'z',
        'l' | '6' => '*',
        _ => return None,
    })
}

pub(crate) fn stroke_root(code: char) -> char {
    match code {
        'h' => '一',
        's' => '丨',
        'p' => '丿',
        'n' => '丶',
        'z' => '乛',
        '*' => '＊',
        _ => code,
    }
}
