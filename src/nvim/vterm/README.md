# Terminal emulator (`src/nvim/vterm/`)

The emulator behind `:terminal` and `nvim_open_term()`. It started as a Rust port of Neovim's
in-tree copy of [libvterm](https://www.leonerd.org.uk/code/libvterm/) (vendored from libvterm
0.3.3). Neovim replaced libvterm with libghostty-vt in neovim/neovim#43184; Nero keeps and
extends this emulator instead
([#519](https://github.com/freddiehaddad/nero/issues/519), decision 1).

The key encoding for the child process (`key_encode.rs`, and `win32.rs` for win32-input-mode) and
the keyboard modes that select it (Kitty keyboard flags, modifyOtherKeys, and DEC modes 66, 67,
1035, 1036, 1039 and 9001), and the mouse encoding (`mouse_encode.rs`) and the mouse modes it
reads, are ported from [libghostty-vt](https://github.com/ghostty-org/ghostty) 1.1.0, which
Neovim uses for `:terminal`. See [LICENSE](LICENSE).

The editor's side of the terminal, which writes the emulator's rows into the buffer, is
`src/nvim/terminal.rs` and `src/nvim/terminal/lines.rs`.

## Files

| File | What it does |
|---|---|
| `vterm.rs` | The `VTerm` instance: its size, and the bytes it sends to the program (replies and encoded input). |
| `parser.rs` | Splits the program's output into text, controls, and ESC, CSI, OSC, DCS, APC, PM and SOS sequences (`vterm_input_write()`). |
| `state.rs` | Acts on them: the cursor, modes, margins, character sets, tab stops, replies, OSC 133 prompt marks, and the line info of each row (`VTermLineInfo`). |
| `xtgettcap.rs` | The terminfo capabilities that XTGETTCAP (`DCS + q`) reports, and its replies. |
| `pen.rs`, `color.rs`, `x11_colors.rs` | SGR and the pen; OSC 4, 104, 10 to 19, 110 to 119 and 21 colors; X11 color names. |
| `encoding.rs` | Character sets: UTF-8, and the 94-character sets that ESC sequences designate (US ASCII, DEC Special Graphics and the United Kingdom set). |
| `screen.rs` | The cells of the primary and alternate screens, damage, `VTermLineInfo`, the callbacks to the editor (`VTermScreenCallbacks`), and resizes (`resize_buffer()`). |
| `history.rs` | A row of history kept compactly (`HistoryRow`: the text the buffer shows, the cells' layout, attribute runs and line info), and taking a line back from history (`pop_line()`). |
| `key_encode.rs`, `modify_other_keys.rs`, `win32.rs` | Key encoding: libghostty-vt's encoder, xterm's modifyOtherKeys for ordinary keys, and win32-input-mode records. |
| `mouse_encode.rs` | Mouse encoding, from libghostty-vt. |
| `keyboard.rs`, `mouse.rs` | They keep the names of libvterm's files, but hold the state's types (`VTermStateFull`, the pen, saved cursors) and bracketed paste, and the core and parser types (`VTerm`, `VTermParser`, `VTermPos`). |
| `vterm_test.rs` | Unit tests, ported from Neovim's `test/unit/vterm_spec.lua` and its `vterm_test.c` harness (both removed from Neovim with libvterm in `0828fb2061`), with Nero's own. Test names keep libvterm's numbered groups, such as `spec_13state_edit` and `spec_69screen_resize_keeps_prompt_marks`. |

## From the program's output to the buffer

1. The program's output arrives on the terminal's channel: `terminal_receive()` and
   `write_output()` in `terminal.rs` pass it to `vterm_input_write()`.
2. `parser.rs` calls `state.rs`, which changes the cursor and modes and calls `screen.rs` to
   write and move cells.
3. `screen.rs` reports damage, and calls the editor's callbacks: `term_sb_push()` when a row
   leaves the top of the primary screen, `term_sb_pop()` when a larger screen takes rows back,
   `term_sb_clear()` for ED 3, `term_full_reset()` for RIS, and `term_sb_marks()` and
   `term_sb_blank()` when a resize clears a prompt.
4. `invalidate_terminal()` starts the refresh timer (`REFRESH_DELAY`, 10 ms), or waits while a
   synchronized update (mode 2026) is pending. An update ends by itself `SYNC_LIMIT_MS` (1 s)
   after the program last started it, counted from the end of the write that started it
   (`write_output()`, `sync_limit_timer_cb()`, #1034).
5. `refresh_terminal()` gives the emulator the size that the windows gave the terminal
   (`refresh_size()`), then writes the lines (`refresh_lines()`): `trim_scrollback()`, then
   `terminal/lines.rs` plans which buffer lines change, and `write_region()` writes them.

Emulator callbacks run while `with_vterm_mut()` borrows the emulator. Anything that can run
editor code waits as a `TermEffect` until the borrow ends (AGENTS.md, rule 1).

Input goes the other way: `terminal_send_key()` encodes keys with `key_encode.rs`, and
`send_mouse_event()` encodes mouse events with `mouse_encode.rs`. `vterm.rs` buffers the bytes, and
`term_output_callback()` in `terminal.rs` writes them to the program.

## Lines

Each line that a program prints on the primary screen is one buffer line, however many rows it
fills, in history and on the screen. Each row of the alternate screen is a line of its own
([#900](https://github.com/freddiehaddad/nero/issues/900),
[#971](https://github.com/freddiehaddad/nero/issues/971)). Windows wrap lines for display
('wrap').

What makes a row part of a line is its `VTermLineInfo`, which moves with the row between the
screen and history:

| Line info | Meaning |
|---|---|
| `continuation()` | The row continues the row above it: the program's text wrapped onto it at the row's edge, or a resize re-wrapped a line onto it. Erases, deletes, line feeds in scroll regions and other edits that change what follows a row end it (`end_wrap_into()` in `state.rs`). |
| `spacer_head()` | The row's last column is the one that a wide character skipped when it wrapped to the next row ([#592](https://github.com/freddiehaddad/nero/issues/592)). It counts only while a wide character starts the next row ([#975](https://github.com/freddiehaddad/nero/issues/975)). |
| `prompt_mark()` | The row's OSC 133 mark: whether it starts a prompt, or continues a prompt or its input ([#690](https://github.com/freddiehaddad/nero/issues/690), [#756](https://github.com/freddiehaddad/nero/issues/756)). |
| `broken_wrap()` | The row continued the row above it until a resize cleared one of them for a shell that redraws its prompt. It is a buffer line of its own, but counts with the line above it for 'scrollback' ([#981](https://github.com/freddiehaddad/nero/issues/981)). |
| `doublewidth()`, `doubleheight()` | DECDWL and DECDHL. A row comes back from history single width. |

Every path that moves rows keeps the line info: `sb_lineinfo()` and `term_sb_push()` into
history, `term_sb_pop()`, `take_back_line()` and `pop_line()` back, and the re-wrap and the plain
resize in `resize_buffer()`. A new bit needs all of them, and tests that fail if any of them drops
it.

The refresh compares the rows that each buffer line showed with the emulator's rows
(`lines::Published`). When a wrap starts or ends, it joins or splits buffer lines, and marks and
extmarks move with their text, as with `:join` and a line break. After a resize it matches lines
by their text instead of their rows.

## History and 'scrollback'

- **History rows.** `Terminal::sb_buffer` holds the rows that left the screen, newest first, as
  `HistoryRow`s ([#523](https://github.com/freddiehaddad/nero/issues/523)).
- **'scrollback' is exact.** It counts printed lines, not rows (`push_history_row()`,
  `drop_oldest_line()`). When a line starts beyond the limit, the oldest line goes with all its
  rows. Neovim limits history by bytes, so its 'scrollback' is approximate.
- **Long lines.** A line in history ends at the row that reaches `HISTORY_LINE_CELLS` (10,000)
  cells, and each piece counts as a line
  ([#908](https://github.com/freddiehaddad/nero/issues/908)), so taking a line back onto the screen
  and re-wrapping it costs at most that much.
- **A resize deletes no line.** While the emulator resizes (`Terminal::resizing`), history drops
  nothing. While the screen is smaller than the largest it has had, history keeps beyond
  'scrollback' as many lines as resizes moved into it (`Terminal::sb_extra`, at most
  `Terminal::largest` rows) ([#977](https://github.com/freddiehaddad/nero/issues/977)).
- **A cleared prompt counts as one line.** A resize that clears a prompt in history leaves a blank
  line for each of its rows, where the shell expects them, and they count as the one line that
  the prompt was (`broken_wrap()`, [#981](https://github.com/freddiehaddad/nero/issues/981)).

## Resizes

`resize_buffer()` in `screen.rs` resizes each screen:

- Only the primary screen re-wraps, and only when the width changes. History is not re-wrapped:
  its rows keep the width they were printed at, and the buffer shows each printed line whole. On
  WSL, 20 width changes with 100,000 lines of history take about 9 ms of CPU, where Neovim,
  which re-wraps history, takes about 1.5 s (`test/benchmark/terminal_spec.lua`).
- The line that continues from history onto the screen is taken back whole and re-wrapped at the
  new width ([#909](https://github.com/freddiehaddad/nero/issues/909),
  [#980](https://github.com/freddiehaddad/nero/issues/980)). A taller screen takes rows back
  from history.
- A prompt whose shell asked for it (OSC 133 `redraw`) is cleared, on the screen and in history,
  and each cleared row keeps its place, since the shell moves up by the rows that the prompt had
  before the resize ([#691](https://github.com/freddiehaddad/nero/issues/691),
  [#765](https://github.com/freddiehaddad/nero/issues/765),
  [#981](https://github.com/freddiehaddad/nero/issues/981)).
- The cursor and saved cursors move with their text
  ([#653](https://github.com/freddiehaddad/nero/issues/653)).

## Deciding behavior

The emulator follows the specifications (ECMA-48, DEC STD 070, xterm's control sequences, and the
specifications of extensions such as OSC 133 and the Kitty keyboard protocol), what users expect
and what is correct, not what libvterm, libghostty-vt or Neovim happen to do. Each difference
from Neovim is a row in MAINTAIN.md's
[intentional differences](../../../MAINTAIN.md#4-intentional-differences-from-neovim), with the
tests that cover it. A change to behavior that Neovim shares still needs the maintainer's
approval ([AGENTS.md](../../../AGENTS.md#neovim-bugs)).

## Tests

- Unit tests: `cargo test --lib vterm::` and `cargo test --lib terminal::`.
- Functional tests: `cargo xtask functionaltest --release test/functional/terminal`
  (`buffer_spec.lua`, `scrollback_spec.lua` and `window_spec.lua` cover the line model).
- Benchmarks: `cargo xtask benchmark --release test/benchmark/terminal_spec.lua`, against the
  unchanged build and Neovim. Small differences in output throughput can come from where the
  compiler places functions, with the same instructions
  ([#598](https://github.com/freddiehaddad/nero/issues/598)).