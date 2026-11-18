//! 為受 AppContainer 限制的宿主提供同一登入工作階段的字庫服務。
mod client;
mod permissions;
mod pipe;
mod protocol;
mod server;

pub(crate) use client::{
    check, convert_clipboard, homophones, jyutping, lookup, private_enabled,
    request_private_change, resolve, resolve_original, reverse, reverse_match,
};
pub(crate) use pipe::is_appcontainer;
pub(crate) use server::serve;
#[cfg(feature = "integration-fixtures")]
pub(crate) use server::set_test_permission;
