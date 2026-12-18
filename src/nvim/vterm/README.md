# Virtual Terminal Emulator (`src/nvim/vterm/`)

Pure-Rust port of [`libvterm`](https://www.leonerd.org.uk/code/libvterm/), used by Neovim's embedded terminal emulator (`:terminal`).

The key encoding for the child process (`key_encode.rs`, and `win32.rs` for win32-input-mode) and
the keyboard modes that select it (Kitty keyboard flags, modifyOtherKeys, and DEC modes 66, 67,
1035, 1036, 1039 and 9001) are ported from
[libghostty-vt](https://github.com/ghostty-org/ghostty) 1.1.0, which upstream Neovim uses for
`:terminal`. See [LICENSE](LICENSE).
