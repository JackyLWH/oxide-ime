//! 同一登入工作階段共用嘅字庫、組句及輸入模式服務。
mod client;
mod identity;
mod modes;
mod pipe;
mod protocol;
mod server;
mod smart;

#[cfg(not(test))]
pub(crate) use client::word_matches;
pub(crate) use client::{
    check, convert_clipboard, homophones, jyutping, lookup, modes, resolve, resolve_original,
    reverse, reverse_match, simplify_clipboard,
};
pub(crate) use client::{lookup_stroke_pages, smart_lookup, RemoteCandidates, RemoteStrokePages};
pub(crate) use modes::{startup_modes, ModeAction, Modes, Prediction};
pub(crate) use pipe::{current_logon_sid, is_appcontainer, is_elevated};
pub(crate) use server::serve;

pub(crate) struct SmartResponse {
    pub base: Option<crate::dictionary::JyutpingMatches<RemoteCandidates>>,
    pub decoded: crate::smart::Decoded,
}
