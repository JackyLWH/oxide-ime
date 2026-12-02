//! 碼表種類及筆劃按鍵對應。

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

pub(crate) fn stroke_key(key: char) -> Option<(char, char)> {
    let code = match key.to_ascii_lowercase() {
        'u' | '7' => 'h',
        'i' | '8' => 's',
        'o' | '9' => 'p',
        'j' | '4' => 'n',
        'k' | '5' => 'z',
        'l' | '6' => '*',
        _ => return None,
    };
    Some((code, stroke_root(code)))
}

pub(super) fn stroke_root(code: char) -> char {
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
