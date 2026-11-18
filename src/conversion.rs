//! 共用 OpenCC 詞表的 Unicode 前綴比對。

/// 有多個相符的前綴時，回傳最長者與其 UTF-8 長度。
pub(crate) fn longest_prefix<T>(
    text: &str,
    max_chars: usize,
    mut find: impl FnMut(&str) -> Option<T>,
) -> Option<(usize, T)> {
    let end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(index, _)| index);
    text[..end].char_indices().rev().find_map(|(index, ch)| {
        let end = index + ch.len_utf8();
        find(&text[..end]).map(|value| (end, value))
    })
}

/// 逐段替換原文；加入結果的文字不會再送回詞表。
pub(crate) fn replace_prefixes<'a>(
    mut text: &str,
    mut find: impl FnMut(&str) -> Option<(usize, &'a str)>,
) -> String {
    let mut output = String::with_capacity(text.len());
    while let Some(ch) = text.chars().next() {
        if let Some((len, replacement)) = find(text) {
            output.push_str(replacement);
            text = &text[len..];
        } else {
            output.push(ch);
            text = &text[ch.len_utf8()..];
        }
    }
    output
}
