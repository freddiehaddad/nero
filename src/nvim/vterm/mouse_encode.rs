//! Mouse encoding for the child process of a terminal, ported from libghostty-vt 1.1.0
//! (`src/input/mouse_encode.zig`, the tracking modes and formats of `src/terminal/mouse.zig`, and
//! the encoder state of `src/terminal/c/mouse_encode.zig`).
//!
//! The port covers the events that `send_mouse_event()` creates, as upstream's glue does. Upstream
//! gives the encoder 1x1-pixel cells and a screen of the terminal's size
//! (`set_mouse_encoder_size()`), so its pixel positions are cell positions; this port takes cell
//! positions. It always tracks the last reported cell, as upstream enables
//! `GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL`. It omits buttons 10 and 11, which upstream never
//! sends, and the SGR-Pixels format (mode 1016), which Nero does not recognize (#551).
#![forbid(unsafe_code)]

use crate::vterm::key_encode::Mods;

/// The mouse tracking mode that the program selected (`mouse.Event`). Modes 9, 1000, 1002 and 1003
/// select one; resetting any of them selects `None`, as in xterm (#548).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Tracking {
    #[default]
    None,
    /// Mode 9: presses of the left, middle and right buttons, without modifiers.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: also motion while a button is held.
    Button,
    /// Mode 1003: also motion without a held button.
    Any,
}

impl Tracking {
    /// Whether the mode reports motion (`eventSendsMotion`).
    #[inline]
    const fn sends_motion(self) -> bool {
        matches!(self, Self::Button | Self::Any)
    }
}

/// The report format that the program selected (`mouse.Format`). Modes 1005, 1006 and 1015 select
/// one; resetting the selected one restores `X10`, and resetting another does nothing, as in xterm
/// (#548).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) enum Format {
    #[default]
    X10,
    /// Mode 1005.
    Utf8,
    /// Mode 1006.
    Sgr,
    /// Mode 1015.
    Urxvt,
}

/// What a mouse event does (`mouse.Action`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Press,
    Release,
    Motion,
}

/// A mouse button (`mouse.Button`), named by its X11 button number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Button {
    Left,
    Middle,
    Right,
    /// Wheel up.
    Four,
    /// Wheel down.
    Five,
    /// Wheel left.
    Six,
    /// Wheel right.
    Seven,
    Eight,
    Nine,
}

impl Button {
    /// The bit of the button in a set of held buttons.
    #[inline]
    pub(crate) const fn bit(self) -> u16 {
        1 << self as u16
    }
}

/// A mouse event (`Event`) at a cell of the terminal, with (0, 0) at its top left. The cell may be
/// outside the terminal.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Event {
    pub(crate) action: Action,
    /// `None` for motion without a held button.
    pub(crate) button: Option<Button>,
    pub(crate) mods: Mods,
    pub(crate) col: i32,
    pub(crate) row: i32,
}

/// A cell of the terminal (`point.Coordinate`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Cell {
    col: u16,
    row: u16,
}

/// The state that affects mouse encoding (`Options`).
#[derive(Clone, Copy, Debug)]
struct Options {
    tracking: Tracking,
    format: Format,
    /// The terminal size, at least one cell in each direction.
    cols: u16,
    rows: u16,
    /// Whether a button is held, including a button that this event presses.
    any_button_pressed: bool,
}

/// A mouse encoder with the state of upstream's `GhosttyMouseEncoder`: the selected modes, the
/// terminal size and the cell of the last report.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Encoder {
    tracking: Tracking,
    format: Format,
    cols: u16,
    rows: u16,
    last_cell: Option<Cell>,
}

impl Encoder {
    /// An encoder for a terminal of `cols` by `rows` cells, without mouse tracking.
    pub(crate) fn new(cols: u16, rows: u16) -> Self {
        Self {
            tracking: Tracking::None,
            format: Format::X10,
            cols: cols.max(1),
            rows: rows.max(1),
            last_cell: None,
        }
    }

    /// Sets the terminal size (`GHOSTTY_MOUSE_ENCODER_OPT_SIZE`), forgetting the last cell only if
    /// the size changed.
    pub(crate) fn set_size(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = (cols.max(1), rows.max(1));
        if (cols, rows) != (self.cols, self.rows) {
            self.last_cell = None;
        }
        self.cols = cols;
        self.rows = rows;
    }

    /// Sets the modes that the program selected (`ghostty_mouse_encoder_set_from_terminal()`),
    /// forgetting the last cell only if they changed.
    pub(crate) fn set_modes(&mut self, tracking: Tracking, format: Format) {
        if (tracking, format) != (self.tracking, self.format) {
            self.last_cell = None;
        }
        self.tracking = tracking;
        self.format = format;
    }

    /// Appends the report of `event` to `out`; some events produce none
    /// (`ghostty_mouse_encoder_encode()`).
    pub(crate) fn encode(&mut self, out: &mut Vec<u8>, event: &Event, any_button_pressed: bool) {
        let opts = Options {
            tracking: self.tracking,
            format: self.format,
            cols: self.cols,
            rows: self.rows,
            any_button_pressed,
        };
        encode(out, event, &opts, &mut self.last_cell);
    }
}

/// Appends the report of `event` to `out`; some events produce none (`encode`). `last_cell` is the
/// cell of the last report, so that motion within one cell is reported once.
fn encode(out: &mut Vec<u8>, event: &Event, opts: &Options, last_cell: &mut Option<Cell>) {
    if !should_report(event, opts.tracking) {
        return;
    }

    // A release is reported wherever it happens. Another event outside the terminal is reported
    // only in a mode that reports motion while a button is held, so that a program can follow a
    // drag out of the terminal.
    if event.action != Action::Release
        && pos_out_of_viewport(event, opts)
        && (!opts.tracking.sends_motion() || !opts.any_button_pressed)
    {
        return;
    }

    let cell = pos_to_cell(event, opts);
    if event.action == Action::Motion && *last_cell == Some(cell) {
        return;
    }
    *last_cell = Some(cell);

    let code = button_code(event, opts);
    match opts.format {
        Format::X10 => {
            // A byte holds positions up to 223.
            if cell.col > 222 || cell.row > 222 {
                return;
            }
            out.extend_from_slice(b"\x1b[M");
            out.push(32 + code);
            out.push(33 + cell.col as u8);
            out.push(33 + cell.row as u8);
        }
        Format::Utf8 => {
            out.extend_from_slice(b"\x1b[M");
            push_utf8(out, 32 + u32::from(code));
            push_utf8(out, 33 + u32::from(cell.col));
            push_utf8(out, 33 + u32::from(cell.row));
        }
        Format::Sgr => {
            out.extend_from_slice(b"\x1b[<");
            push_decimal(out, u32::from(code));
            out.push(b';');
            push_decimal(out, u32::from(cell.col) + 1);
            out.push(b';');
            push_decimal(out, u32::from(cell.row) + 1);
            out.push(if event.action == Action::Release {
                b'm'
            } else {
                b'M'
            });
        }
        Format::Urxvt => {
            out.extend_from_slice(b"\x1b[");
            push_decimal(out, 32 + u32::from(code));
            out.push(b';');
            push_decimal(out, u32::from(cell.col) + 1);
            out.push(b';');
            push_decimal(out, u32::from(cell.row) + 1);
            out.push(b'M');
        }
    }
}

/// Whether the tracking mode reports `event` (`shouldReport`).
fn should_report(event: &Event, tracking: Tracking) -> bool {
    match tracking {
        Tracking::None => false,
        Tracking::X10 => {
            event.action == Action::Press
                && matches!(
                    event.button,
                    Some(Button::Left | Button::Middle | Button::Right)
                )
        }
        Tracking::Normal => event.action != Action::Motion,
        Tracking::Button => event.button.is_some(),
        Tracking::Any => true,
    }
}

/// The button code of a report (`buttonCode`).
fn button_code(event: &Event, opts: &Options) -> u8 {
    let mut code = match event.button {
        // Motion without a held button, and a release in a format other than SGR.
        None => 3,
        Some(_) if event.action == Action::Release && opts.format != Format::Sgr => 3,
        Some(Button::Left) => 0,
        Some(Button::Middle) => 1,
        Some(Button::Right) => 2,
        Some(Button::Four) => 64,
        Some(Button::Five) => 65,
        Some(Button::Six) => 66,
        Some(Button::Seven) => 67,
        Some(Button::Eight) => 128,
        Some(Button::Nine) => 129,
    };
    if opts.tracking != Tracking::X10 {
        if event.mods.contains(Mods::SHIFT) {
            code += 4;
        }
        if event.mods.contains(Mods::ALT) {
            code += 8;
        }
        if event.mods.contains(Mods::CTRL) {
            code += 16;
        }
    }
    if event.action == Action::Motion {
        code += 32;
    }
    code
}

/// Whether the position is outside the terminal (`posOutOfViewport`). With upstream's 1x1-pixel
/// cells, a position one past the last column or row is on the screen's edge, which is inside.
fn pos_out_of_viewport(event: &Event, opts: &Options) -> bool {
    event.col < 0
        || event.row < 0
        || event.col > i32::from(opts.cols)
        || event.row > i32::from(opts.rows)
}

/// The cell of the position, clamped to the terminal (`posToCell`).
fn pos_to_cell(event: &Event, opts: &Options) -> Cell {
    let clamp = |pos: i32, size: u16| pos.clamp(0, i32::from(size) - 1) as u16;
    Cell {
        col: clamp(event.col, opts.cols),
        row: clamp(event.row, opts.rows),
    }
}

/// Appends the UTF-8 form of `cp`, which is below 0x110000. A surrogate gets its three-byte form,
/// as `utf_char2bytes()` gives it, which a terminal over 55,000 columns wide would need.
fn push_utf8(out: &mut Vec<u8>, cp: u32) {
    if cp < 0x80 {
        out.push(cp as u8);
    } else if cp < 0x800 {
        out.extend_from_slice(&[0xc0 | (cp >> 6) as u8, 0x80 | (cp & 0x3f) as u8]);
    } else if cp < 0x10000 {
        out.extend_from_slice(&[
            0xe0 | (cp >> 12) as u8,
            0x80 | ((cp >> 6) & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]);
    } else {
        out.extend_from_slice(&[
            0xf0 | (cp >> 18) as u8,
            0x80 | ((cp >> 12) & 0x3f) as u8,
            0x80 | ((cp >> 6) & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]);
    }
}

fn push_decimal(out: &mut Vec<u8>, mut n: u32) {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[i..]);
}

#[cfg(test)]
mod tests {
    //! The applicable tests of libghostty-vt 1.1.0 `src/input/mouse_encode.zig` and
    //! `src/terminal/c/mouse_encode.zig`, with cell positions: none for SGR-Pixels (#551), button
    //! 10, the C API's buffer sizes or `ghostty_mouse_encoder_reset()`, which upstream never calls.
    //! As in those tests, the terminal is 1000x1000 cells unless a test sets another size.
    use super::*;

    fn shift_alt_ctrl() -> Mods {
        Mods::SHIFT | Mods::ALT | Mods::CTRL
    }

    fn event(action: Action, button: Option<Button>, col: i32, row: i32) -> Event {
        Event {
            action,
            button,
            mods: Mods::NONE,
            col,
            row,
        }
    }

    fn opts(tracking: Tracking, format: Format) -> Options {
        Options {
            tracking,
            format,
            cols: 1000,
            rows: 1000,
            any_button_pressed: false,
        }
    }

    fn enc(event: &Event, opts: &Options) -> Vec<u8> {
        let mut out = Vec::new();
        encode(&mut out, event, opts, &mut None);
        out
    }

    #[test]
    fn should_report_none_mode_never_reports() {
        for action in [Action::Press, Action::Release, Action::Motion] {
            assert!(!should_report(
                &event(action, Some(Button::Left), 0, 0),
                Tracking::None
            ));
        }
    }

    #[test]
    fn should_report_x10_reports_only_left_middle_right_press() {
        for button in [Button::Left, Button::Middle, Button::Right] {
            assert!(should_report(
                &event(Action::Press, Some(button), 0, 0),
                Tracking::X10
            ));
        }
        assert!(!should_report(
            &event(Action::Release, Some(Button::Left), 0, 0),
            Tracking::X10
        ));
        assert!(!should_report(
            &event(Action::Motion, Some(Button::Left), 0, 0),
            Tracking::X10
        ));
        assert!(!should_report(
            &event(Action::Press, Some(Button::Four), 0, 0),
            Tracking::X10
        ));
        assert!(!should_report(
            &event(Action::Press, None, 0, 0),
            Tracking::X10
        ));
    }

    #[test]
    fn should_report_normal_reports_press_and_release_but_not_motion() {
        let left = Some(Button::Left);
        assert!(should_report(
            &event(Action::Press, left, 0, 0),
            Tracking::Normal
        ));
        assert!(should_report(
            &event(Action::Release, left, 0, 0),
            Tracking::Normal
        ));
        assert!(!should_report(
            &event(Action::Motion, left, 0, 0),
            Tracking::Normal
        ));
    }

    #[test]
    fn should_report_button_mode_requires_a_button() {
        for action in [Action::Press, Action::Release, Action::Motion] {
            assert!(should_report(
                &event(action, Some(Button::Left), 0, 0),
                Tracking::Button
            ));
            assert!(!should_report(&event(action, None, 0, 0), Tracking::Button));
        }
    }

    #[test]
    fn should_report_any_mode_reports_everything() {
        for action in [Action::Press, Action::Release, Action::Motion] {
            assert!(should_report(
                &event(action, Some(Button::Left), 0, 0),
                Tracking::Any
            ));
        }
        assert!(should_report(
            &event(Action::Motion, None, 0, 0),
            Tracking::Any
        ));
    }

    #[test]
    fn x10_press_left() {
        let mut ev = event(Action::Press, Some(Button::Left), 0, 0);
        ev.mods = shift_alt_ctrl();
        assert_eq!(
            enc(&ev, &opts(Tracking::X10, Format::X10)),
            [0x1b, b'[', b'M', 32, 33, 33]
        );
    }

    #[test]
    fn x10_ignores_release() {
        let ev = event(Action::Release, Some(Button::Left), 0, 0);
        assert!(enc(&ev, &opts(Tracking::X10, Format::X10)).is_empty());
    }

    #[test]
    fn normal_ignores_motion() {
        let ev = event(Action::Motion, Some(Button::Left), 0, 0);
        assert!(enc(&ev, &opts(Tracking::Normal, Format::Sgr)).is_empty());
    }

    #[test]
    fn button_mode_requires_button() {
        let ev = event(Action::Motion, None, 0, 0);
        assert!(enc(&ev, &opts(Tracking::Button, Format::Sgr)).is_empty());
    }

    #[test]
    fn sgr_release_keeps_button_identity() {
        let ev = event(Action::Release, Some(Button::Right), 4, 5);
        assert_eq!(enc(&ev, &opts(Tracking::Any, Format::Sgr)), b"\x1b[<2;5;6m");
    }

    #[test]
    fn sgr_motion_with_no_button() {
        let ev = event(Action::Motion, None, 1, 2);
        assert_eq!(
            enc(&ev, &opts(Tracking::Any, Format::Sgr)),
            b"\x1b[<35;2;3M"
        );
    }

    #[test]
    fn urxvt_with_modifiers() {
        let mut ev = event(Action::Press, Some(Button::Left), 2, 3);
        ev.mods = shift_alt_ctrl();
        assert_eq!(
            enc(&ev, &opts(Tracking::Any, Format::Urxvt)),
            b"\x1b[60;3;4M"
        );
    }

    #[test]
    fn utf8_encodes_large_coordinates() {
        let ev = event(Action::Press, Some(Button::Left), 300, 400);
        let out = enc(&ev, &opts(Tracking::Any, Format::Utf8));
        assert_eq!(out[..4], [0x1b, b'[', b'M', 32]);
        let cps: Vec<u32> = std::str::from_utf8(&out[4..])
            .unwrap()
            .chars()
            .map(u32::from)
            .collect();
        assert_eq!(cps, [333, 433]);
    }

    #[test]
    fn utf8_encodes_extended_mouse_buttons() {
        let ev = event(Action::Press, Some(Button::Eight), 2, 3);
        assert_eq!(
            enc(&ev, &opts(Tracking::Any, Format::Utf8)),
            "\x1b[M\u{a0}#$".as_bytes()
        );
    }

    #[test]
    fn x10_coordinate_limit() {
        let ev = event(Action::Press, Some(Button::Left), 223, 0);
        assert!(enc(&ev, &opts(Tracking::X10, Format::X10)).is_empty());
    }

    #[test]
    fn sgr_wheel_button_mappings() {
        for (button, want) in [
            (Button::Four, "\x1b[<64;1;1M"),
            (Button::Five, "\x1b[<65;1;1M"),
            (Button::Six, "\x1b[<66;1;1M"),
            (Button::Seven, "\x1b[<67;1;1M"),
        ] {
            let ev = event(Action::Press, Some(button), 0, 0);
            assert_eq!(enc(&ev, &opts(Tracking::Any, Format::Sgr)), want.as_bytes());
        }
    }

    #[test]
    fn urxvt_release_uses_legacy_button_3_encoding() {
        let ev = event(Action::Release, Some(Button::Right), 2, 3);
        assert_eq!(
            enc(&ev, &opts(Tracking::Any, Format::Urxvt)),
            b"\x1b[35;3;4M"
        );
    }

    #[test]
    fn position_exactly_at_viewport_boundary_is_encoded_in_final_cell() {
        let ev = event(Action::Press, Some(Button::Left), 5, 5);
        let opts = Options {
            cols: 5,
            rows: 5,
            ..opts(Tracking::Any, Format::Sgr)
        };
        assert_eq!(enc(&ev, &opts), b"\x1b[<0;5;5M");
    }

    #[test]
    fn outside_viewport_motion_with_no_pressed_button_is_ignored() {
        let ev = event(Action::Motion, Some(Button::Left), -1, -1);
        assert!(enc(&ev, &opts(Tracking::Any, Format::Sgr)).is_empty());
    }

    #[test]
    fn outside_viewport_motion_with_pressed_button_is_reported() {
        let ev = event(Action::Motion, Some(Button::Left), -1, -1);
        let opts = Options {
            any_button_pressed: true,
            ..opts(Tracking::Any, Format::Sgr)
        };
        assert_eq!(enc(&ev, &opts), b"\x1b[<32;1;1M");
    }

    #[test]
    fn motion_is_deduped_by_last_cell() {
        let ev = event(Action::Motion, Some(Button::Left), 5, 6);
        let opts = opts(Tracking::Any, Format::Sgr);
        let mut last_cell = None;
        let mut out = Vec::new();
        encode(&mut out, &ev, &opts, &mut last_cell);
        assert!(!out.is_empty());
        out.clear();
        encode(&mut out, &ev, &opts, &mut last_cell);
        assert!(out.is_empty());
    }

    fn encoder(tracking: Tracking, format: Format) -> Encoder {
        let mut encoder = Encoder::new(1000, 1000);
        encoder.set_modes(tracking, format);
        encoder
    }

    #[test]
    fn encoder_motion_dedupe_survives_unchanged_syncs() {
        // A host that syncs the modes before every event, with or without setting the same size,
        // still gets repeated motion skipped.
        for set_size in [false, true] {
            let mut encoder = encoder(Tracking::Any, Format::Sgr);
            let ev = event(Action::Motion, Some(Button::Left), 5, 6);
            let mut reports = 0;
            for _ in 0..3 {
                encoder.set_modes(Tracking::Any, Format::Sgr);
                if set_size {
                    encoder.set_size(1000, 1000);
                }
                let mut out = Vec::new();
                encoder.encode(&mut out, &ev, false);
                reports += usize::from(!out.is_empty());
            }
            assert_eq!(reports, 1);
        }
    }

    #[test]
    fn encoder_motion_reported_after_a_mode_format_or_size_change() {
        // Each change happens between two motion events in the same cell. The second event must
        // be reported, not dropped as a repeat.
        let changes: [fn(&mut Encoder); 3] = [
            |e| e.set_modes(Tracking::Button, Format::Sgr),
            |e| e.set_modes(Tracking::Any, Format::X10),
            |e| e.set_size(999, 1000),
        ];
        for change in changes {
            let mut encoder = encoder(Tracking::Any, Format::Sgr);
            let ev = event(Action::Motion, Some(Button::Left), 5, 6);
            for expect_report in [true, false] {
                let mut out = Vec::new();
                encoder.encode(&mut out, &ev, false);
                assert_eq!(!out.is_empty(), expect_report);
            }
            change(&mut encoder);
            let mut out = Vec::new();
            encoder.encode(&mut out, &ev, false);
            assert!(!out.is_empty());
        }
    }
}
