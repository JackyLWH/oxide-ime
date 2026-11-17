//! Windows TSF 的 COM 介面、文字服務和原生顯示。
mod candidate_window;
pub(crate) mod com;
mod composition;
mod display_attribute;
pub(crate) mod ffi;
mod font;
mod language_bar;
pub(crate) mod registration;
pub(crate) mod service;
mod toast_element;
mod ui_element;
