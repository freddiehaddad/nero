#![deny(unsafe_code)]

pub mod color;
pub mod encoding;
pub mod key_encode;
pub mod keyboard;
pub mod mouse;
pub mod mouse_encode;
pub mod parser;
pub mod pen;
pub mod screen;
pub mod state;
pub mod vterm;
#[cfg(test)]
pub mod vterm_test;
mod win32;
mod x11_colors;
