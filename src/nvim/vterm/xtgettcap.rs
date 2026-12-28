//! XTGETTCAP (`DCS + q Pt ST`): a program asks the terminal for terminfo capabilities by name
//! (#771). This is how a program learns what the terminal supports when the terminfo database
//! doesn't describe it, such as over SSH or in a nested editor.
//!
//! The table starts from the entry built into libghostty-vt 1.1.0, which Neovim answers from. It
//! leaves out the capabilities that this terminal lacks (`kent`, `km`, `xm`, `rv`, `xr`, `cols`,
//! `lines`), corrects the modified F3 keys (`kf15`, `kf27`, `kf39`, `kf51`, `kf63`) and `acsc` to
//! what the terminal sends and draws, and adds twenty capabilities that the terminal has. Their
//! values are those of the ncurses 6.6 entries for xterm, VTE, mintty and libghostty-vt, and for
//! `CS`, `CE` and `OTnl`, the cursor-key and line-feed parts of `smkx`, `rmkx` and `cud1`. `Co` and
//! `RGB` are xterm's: the number of colors, and 8 bits for each RGB channel.

#![forbid(unsafe_code)]

/// The longest request that gets replies, as in libghostty-vt (`max_bytes` in `dcs.zig`). A longer
/// one gets none.
pub(crate) const MAX_REQUEST_LEN: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    /// A boolean capability that the terminal has. A reply carries no value.
    Bool,
    Num(u32),
    /// A string capability: the bytes it stands for, or, when it has parameters (`%`) or delays
    /// (`$<`), its terminfo text, which the program expands as it would the entry's.
    Str(&'static [u8]),
}

/// The capabilities, sorted by name.
pub(crate) static CAPS: [(&[u8], Value); 285] = [
    (b"AX", Value::Bool),
    (b"BD", Value::Str(b"\x1b[?2004l")),
    (b"BE", Value::Str(b"\x1b[?2004h")),
    (b"CE", Value::Str(b"\x1b[?1l")),
    (b"CS", Value::Str(b"\x1b[?1h")),
    (b"Clmg", Value::Str(b"\x1b[s")),
    (b"Cmg", Value::Str(b"\\E[%i%p1%d;%p2%ds")),
    (b"Co", Value::Num(256)),
    (b"Dsmg", Value::Str(b"\x1b[?69l")),
    (b"E3", Value::Str(b"\x1b[3J")),
    (b"Enmg", Value::Str(b"\x1b[?69h")),
    (b"Ms", Value::Str(b"\\E]52;%p1%s;%p2%s\\007")),
    (b"OTNL", Value::Bool),
    (b"OTbs", Value::Bool),
    (b"OTnl", Value::Str(b"\x0a")),
    (b"OTpt", Value::Bool),
    (b"PE", Value::Str(b"\x1b[201~")),
    (b"PS", Value::Str(b"\x1b[200~")),
    (b"RGB", Value::Num(8)),
    (b"RV", Value::Str(b"\x1b[>c")),
    (b"Rmol", Value::Str(b"\x1b[55m")),
    (b"Se", Value::Str(b"\x1b[0 q")),
    (b"Setulc", Value::Str(b"\\E[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%d%;m")),
    (b"Smol", Value::Str(b"\x1b[53m")),
    (b"Smulx", Value::Str(b"\\E[4:%p1%dm")),
    (b"Ss", Value::Str(b"\\E[%p1%d q")),
    (b"Su", Value::Bool),
    (b"Sync", Value::Str(b"\\E[?2026%?%p1%{1}%-%tl%eh%;")),
    (b"TS", Value::Str(b"\x1b]2;")),
    (b"Tc", Value::Bool),
    (b"XF", Value::Bool),
    (b"XM", Value::Str(b"\\E[?1006;1000%?%p1%{1}%=%th%el%;")),
    (b"XR", Value::Str(b"\x1b[>0q")),
    (b"XT", Value::Bool),
    (b"acsc", Value::Str(b"``aaffggiijjkkllmmnnooppqqrrssttuuvvwwxxyyzz{{||}}~~")),
    (b"am", Value::Bool),
    (b"bce", Value::Bool),
    (b"bel", Value::Str(b"\x07")),
    (b"blink", Value::Str(b"\x1b[5m")),
    (b"bold", Value::Str(b"\x1b[1m")),
    (b"cbt", Value::Str(b"\x1b[Z")),
    (b"ccc", Value::Bool),
    (b"civis", Value::Str(b"\x1b[?25l")),
    (b"clear", Value::Str(b"\x1b[H\x1b[2J")),
    (b"cnorm", Value::Str(b"\x1b[?12l\x1b[?25h")),
    (b"colors", Value::Num(256)),
    (b"cr", Value::Str(b"\x0d")),
    (b"csr", Value::Str(b"\\E[%i%p1%d;%p2%dr")),
    (b"cub", Value::Str(b"\\E[%p1%dD")),
    (b"cub1", Value::Str(b"\x08")),
    (b"cud", Value::Str(b"\\E[%p1%dB")),
    (b"cud1", Value::Str(b"\x0a")),
    (b"cuf", Value::Str(b"\\E[%p1%dC")),
    (b"cuf1", Value::Str(b"\x1b[C")),
    (b"cup", Value::Str(b"\\E[%i%p1%d;%p2%dH")),
    (b"cuu", Value::Str(b"\\E[%p1%dA")),
    (b"cuu1", Value::Str(b"\x1b[A")),
    (b"cvvis", Value::Str(b"\x1b[?12;25h")),
    (b"dch", Value::Str(b"\\E[%p1%dP")),
    (b"dch1", Value::Str(b"\x1b[P")),
    (b"dim", Value::Str(b"\x1b[2m")),
    (b"dl", Value::Str(b"\\E[%p1%dM")),
    (b"dl1", Value::Str(b"\x1b[M")),
    (b"dsl", Value::Str(b"\x1b]2;\x07")),
    (b"ech", Value::Str(b"\\E[%p1%dX")),
    (b"ed", Value::Str(b"\x1b[J")),
    (b"el", Value::Str(b"\x1b[K")),
    (b"el1", Value::Str(b"\x1b[1K")),
    (b"enacs", Value::Str(b"\x1b(B\x1b)0")),
    (b"fd", Value::Str(b"\x1b[?1004l")),
    (b"fe", Value::Str(b"\x1b[?1004h")),
    (b"flash", Value::Str(b"\\E[?5h$<100/>\\E[?5l")),
    (b"fsl", Value::Str(b"\x07")),
    (b"fullkbd", Value::Bool),
    (b"home", Value::Str(b"\x1b[H")),
    (b"hpa", Value::Str(b"\\E[%i%p1%dG")),
    (b"hs", Value::Bool),
    (b"ht", Value::Str(b"\x09")),
    (b"hts", Value::Str(b"\x1bH")),
    (b"ich", Value::Str(b"\\E[%p1%d@")),
    (b"ich1", Value::Str(b"\x1b[@")),
    (b"il", Value::Str(b"\\E[%p1%dL")),
    (b"il1", Value::Str(b"\x1b[L")),
    (b"ind", Value::Str(b"\x0a")),
    (b"indn", Value::Str(b"\\E[%p1%dS")),
    (b"initc", Value::Str(b"\\E]4;%p1%d;rgb\\:%p2%{255}%*%{1000}%/%2.2X/%p3%{255}%*%{1000}%/%2.2X/%p4%{255}%*%{1000}%/%2.2X\\E\\\\")),
    (b"invis", Value::Str(b"\x1b[8m")),
    (b"is2", Value::Str(b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>")),
    (b"it", Value::Num(8)),
    (b"kDC", Value::Str(b"\x1b[3;2~")),
    (b"kDC3", Value::Str(b"\x1b[3;3~")),
    (b"kDC4", Value::Str(b"\x1b[3;4~")),
    (b"kDC5", Value::Str(b"\x1b[3;5~")),
    (b"kDC6", Value::Str(b"\x1b[3;6~")),
    (b"kDC7", Value::Str(b"\x1b[3;7~")),
    (b"kDN", Value::Str(b"\x1b[1;2B")),
    (b"kDN3", Value::Str(b"\x1b[1;3B")),
    (b"kDN4", Value::Str(b"\x1b[1;4B")),
    (b"kDN5", Value::Str(b"\x1b[1;5B")),
    (b"kDN6", Value::Str(b"\x1b[1;6B")),
    (b"kDN7", Value::Str(b"\x1b[1;7B")),
    (b"kEND", Value::Str(b"\x1b[1;2F")),
    (b"kEND3", Value::Str(b"\x1b[1;3F")),
    (b"kEND4", Value::Str(b"\x1b[1;4F")),
    (b"kEND5", Value::Str(b"\x1b[1;5F")),
    (b"kEND6", Value::Str(b"\x1b[1;6F")),
    (b"kEND7", Value::Str(b"\x1b[1;7F")),
    (b"kHOM", Value::Str(b"\x1b[1;2H")),
    (b"kHOM3", Value::Str(b"\x1b[1;3H")),
    (b"kHOM4", Value::Str(b"\x1b[1;4H")),
    (b"kHOM5", Value::Str(b"\x1b[1;5H")),
    (b"kHOM6", Value::Str(b"\x1b[1;6H")),
    (b"kHOM7", Value::Str(b"\x1b[1;7H")),
    (b"kIC", Value::Str(b"\x1b[2;2~")),
    (b"kIC3", Value::Str(b"\x1b[2;3~")),
    (b"kIC4", Value::Str(b"\x1b[2;4~")),
    (b"kIC5", Value::Str(b"\x1b[2;5~")),
    (b"kIC6", Value::Str(b"\x1b[2;6~")),
    (b"kIC7", Value::Str(b"\x1b[2;7~")),
    (b"kLFT", Value::Str(b"\x1b[1;2D")),
    (b"kLFT3", Value::Str(b"\x1b[1;3D")),
    (b"kLFT4", Value::Str(b"\x1b[1;4D")),
    (b"kLFT5", Value::Str(b"\x1b[1;5D")),
    (b"kLFT6", Value::Str(b"\x1b[1;6D")),
    (b"kLFT7", Value::Str(b"\x1b[1;7D")),
    (b"kNXT", Value::Str(b"\x1b[6;2~")),
    (b"kNXT3", Value::Str(b"\x1b[6;3~")),
    (b"kNXT4", Value::Str(b"\x1b[6;4~")),
    (b"kNXT5", Value::Str(b"\x1b[6;5~")),
    (b"kNXT6", Value::Str(b"\x1b[6;6~")),
    (b"kNXT7", Value::Str(b"\x1b[6;7~")),
    (b"kPRV", Value::Str(b"\x1b[5;2~")),
    (b"kPRV3", Value::Str(b"\x1b[5;3~")),
    (b"kPRV4", Value::Str(b"\x1b[5;4~")),
    (b"kPRV5", Value::Str(b"\x1b[5;5~")),
    (b"kPRV6", Value::Str(b"\x1b[5;6~")),
    (b"kPRV7", Value::Str(b"\x1b[5;7~")),
    (b"kRIT", Value::Str(b"\x1b[1;2C")),
    (b"kRIT3", Value::Str(b"\x1b[1;3C")),
    (b"kRIT4", Value::Str(b"\x1b[1;4C")),
    (b"kRIT5", Value::Str(b"\x1b[1;5C")),
    (b"kRIT6", Value::Str(b"\x1b[1;6C")),
    (b"kRIT7", Value::Str(b"\x1b[1;7C")),
    (b"kUP", Value::Str(b"\x1b[1;2A")),
    (b"kUP3", Value::Str(b"\x1b[1;3A")),
    (b"kUP4", Value::Str(b"\x1b[1;4A")),
    (b"kUP5", Value::Str(b"\x1b[1;5A")),
    (b"kUP6", Value::Str(b"\x1b[1;6A")),
    (b"kUP7", Value::Str(b"\x1b[1;7A")),
    (b"kbs", Value::Str(b"\x7f")),
    (b"kcbt", Value::Str(b"\x1b[Z")),
    (b"kcub1", Value::Str(b"\x1bOD")),
    (b"kcud1", Value::Str(b"\x1bOB")),
    (b"kcuf1", Value::Str(b"\x1bOC")),
    (b"kcuu1", Value::Str(b"\x1bOA")),
    (b"kdch1", Value::Str(b"\x1b[3~")),
    (b"kend", Value::Str(b"\x1bOF")),
    (b"kf1", Value::Str(b"\x1bOP")),
    (b"kf10", Value::Str(b"\x1b[21~")),
    (b"kf11", Value::Str(b"\x1b[23~")),
    (b"kf12", Value::Str(b"\x1b[24~")),
    (b"kf13", Value::Str(b"\x1b[1;2P")),
    (b"kf14", Value::Str(b"\x1b[1;2Q")),
    (b"kf15", Value::Str(b"\x1b[13;2~")),
    (b"kf16", Value::Str(b"\x1b[1;2S")),
    (b"kf17", Value::Str(b"\x1b[15;2~")),
    (b"kf18", Value::Str(b"\x1b[17;2~")),
    (b"kf19", Value::Str(b"\x1b[18;2~")),
    (b"kf2", Value::Str(b"\x1bOQ")),
    (b"kf20", Value::Str(b"\x1b[19;2~")),
    (b"kf21", Value::Str(b"\x1b[20;2~")),
    (b"kf22", Value::Str(b"\x1b[21;2~")),
    (b"kf23", Value::Str(b"\x1b[23;2~")),
    (b"kf24", Value::Str(b"\x1b[24;2~")),
    (b"kf25", Value::Str(b"\x1b[1;5P")),
    (b"kf26", Value::Str(b"\x1b[1;5Q")),
    (b"kf27", Value::Str(b"\x1b[13;5~")),
    (b"kf28", Value::Str(b"\x1b[1;5S")),
    (b"kf29", Value::Str(b"\x1b[15;5~")),
    (b"kf3", Value::Str(b"\x1bOR")),
    (b"kf30", Value::Str(b"\x1b[17;5~")),
    (b"kf31", Value::Str(b"\x1b[18;5~")),
    (b"kf32", Value::Str(b"\x1b[19;5~")),
    (b"kf33", Value::Str(b"\x1b[20;5~")),
    (b"kf34", Value::Str(b"\x1b[21;5~")),
    (b"kf35", Value::Str(b"\x1b[23;5~")),
    (b"kf36", Value::Str(b"\x1b[24;5~")),
    (b"kf37", Value::Str(b"\x1b[1;6P")),
    (b"kf38", Value::Str(b"\x1b[1;6Q")),
    (b"kf39", Value::Str(b"\x1b[13;6~")),
    (b"kf4", Value::Str(b"\x1bOS")),
    (b"kf40", Value::Str(b"\x1b[1;6S")),
    (b"kf41", Value::Str(b"\x1b[15;6~")),
    (b"kf42", Value::Str(b"\x1b[17;6~")),
    (b"kf43", Value::Str(b"\x1b[18;6~")),
    (b"kf44", Value::Str(b"\x1b[19;6~")),
    (b"kf45", Value::Str(b"\x1b[20;6~")),
    (b"kf46", Value::Str(b"\x1b[21;6~")),
    (b"kf47", Value::Str(b"\x1b[23;6~")),
    (b"kf48", Value::Str(b"\x1b[24;6~")),
    (b"kf49", Value::Str(b"\x1b[1;3P")),
    (b"kf5", Value::Str(b"\x1b[15~")),
    (b"kf50", Value::Str(b"\x1b[1;3Q")),
    (b"kf51", Value::Str(b"\x1b[13;3~")),
    (b"kf52", Value::Str(b"\x1b[1;3S")),
    (b"kf53", Value::Str(b"\x1b[15;3~")),
    (b"kf54", Value::Str(b"\x1b[17;3~")),
    (b"kf55", Value::Str(b"\x1b[18;3~")),
    (b"kf56", Value::Str(b"\x1b[19;3~")),
    (b"kf57", Value::Str(b"\x1b[20;3~")),
    (b"kf58", Value::Str(b"\x1b[21;3~")),
    (b"kf59", Value::Str(b"\x1b[23;3~")),
    (b"kf6", Value::Str(b"\x1b[17~")),
    (b"kf60", Value::Str(b"\x1b[24;3~")),
    (b"kf61", Value::Str(b"\x1b[1;4P")),
    (b"kf62", Value::Str(b"\x1b[1;4Q")),
    (b"kf63", Value::Str(b"\x1b[13;4~")),
    (b"kf7", Value::Str(b"\x1b[18~")),
    (b"kf8", Value::Str(b"\x1b[19~")),
    (b"kf9", Value::Str(b"\x1b[20~")),
    (b"khome", Value::Str(b"\x1bOH")),
    (b"kich1", Value::Str(b"\x1b[2~")),
    (b"kind", Value::Str(b"\x1b[1;2B")),
    (b"kmous", Value::Str(b"\x1b[<")),
    (b"knp", Value::Str(b"\x1b[6~")),
    (b"kpp", Value::Str(b"\x1b[5~")),
    (b"kri", Value::Str(b"\x1b[1;2A")),
    (b"kxIN", Value::Str(b"\x1b[I")),
    (b"kxOUT", Value::Str(b"\x1b[O")),
    (b"mc5i", Value::Bool),
    (b"mgc", Value::Str(b"\x1b[?69l")),
    (b"mir", Value::Bool),
    (b"msgr", Value::Bool),
    (b"nel", Value::Str(b"\x1bE")),
    (b"norm", Value::Str(b"\x1b[22m")),
    (b"npc", Value::Bool),
    (b"oc", Value::Str(b"\x1b]104\x07")),
    (b"op", Value::Str(b"\x1b[39;49m")),
    (b"opaq", Value::Str(b"\x1b[28m")),
    (b"pairs", Value::Num(32767)),
    (b"rc", Value::Str(b"\x1b8")),
    (b"rep", Value::Str(b"%p1%c\\E[%p2%{1}%-%db")),
    (b"rev", Value::Str(b"\x1b[7m")),
    (b"ri", Value::Str(b"\x1bM")),
    (b"rin", Value::Str(b"\\E[%p1%dT")),
    (b"ritm", Value::Str(b"\x1b[23m")),
    (b"rmacs", Value::Str(b"\x1b(B")),
    (b"rmam", Value::Str(b"\x1b[?7l")),
    (b"rmcup", Value::Str(b"\x1b[?1049l")),
    (b"rmir", Value::Str(b"\x1b[4l")),
    (b"rmkx", Value::Str(b"\x1b[?1l\x1b>")),
    (b"rmso", Value::Str(b"\x1b[27m")),
    (b"rmul", Value::Str(b"\x1b[24m")),
    (b"rmxx", Value::Str(b"\x1b[29m")),
    (b"rs1", Value::Str(b"\x1b]\x1b\\\x1bc")),
    (b"rs2", Value::Str(b"\x1b[!p\x1b[?3;4l\x1b[4l\x1b>")),
    (b"sc", Value::Str(b"\x1b7")),
    (b"setab", Value::Str(b"\\E[%?%p1%{8}%<%t4%p1%d%e%p1%{16}%<%t10%p1%{8}%-%d%e48;5;%p1%d%;m")),
    (b"setaf", Value::Str(b"\\E[%?%p1%{8}%<%t3%p1%d%e%p1%{16}%<%t9%p1%{8}%-%d%e38;5;%p1%d%;m")),
    (b"setal", Value::Str(b"\\E[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm")),
    (b"setrgbb", Value::Str(b"\\E[48:2:%p1%d:%p2%d:%p3%dm")),
    (b"setrgbf", Value::Str(b"\\E[38:2:%p1%d:%p2%d:%p3%dm")),
    (b"sgr", Value::Str(b"%?%p9%t\\E(0%e\\E(B%;\\E[0%?%p6%t;1%;%?%p5%t;2%;%?%p2%t;4%;%?%p1%p3%|%t;7%;%?%p4%t;5%;%?%p7%t;8%;m")),
    (b"sgr0", Value::Str(b"\x1b(B\x1b[m")),
    (b"sitm", Value::Str(b"\x1b[3m")),
    (b"smacs", Value::Str(b"\x1b(0")),
    (b"smam", Value::Str(b"\x1b[?7h")),
    (b"smcup", Value::Str(b"\x1b[?1049h")),
    (b"smglp", Value::Str(b"\\E[?69h\\E[%i%p1%ds")),
    (b"smglr", Value::Str(b"\\E[?69h\\E[%i%p1%d;%p2%ds")),
    (b"smgrp", Value::Str(b"\\E[?69h\\E[%i;%p1%ds")),
    (b"smir", Value::Str(b"\x1b[4h")),
    (b"smkx", Value::Str(b"\x1b[?1h\x1b=")),
    (b"smso", Value::Str(b"\x1b[7m")),
    (b"smul", Value::Str(b"\x1b[4m")),
    (b"smul2", Value::Str(b"\x1b[21m")),
    (b"smxx", Value::Str(b"\x1b[9m")),
    (b"tbc", Value::Str(b"\x1b[3g")),
    (b"tsl", Value::Str(b"\x1b]2;")),
    (b"u6", Value::Str(b"\\E[%i%d;%dR")),
    (b"u7", Value::Str(b"\x1b[6n")),
    (b"u8", Value::Str(b"\\E[?%[;0123456789]c")),
    (b"u9", Value::Str(b"\x1b[c")),
    (b"vpa", Value::Str(b"\\E[%i%p1%dd")),
    (b"xenl", Value::Bool),
];

const _: () = {
    let mut i = 1;
    while i < CAPS.len() {
        assert!(
            name_less(CAPS[i - 1].0, CAPS[i].0),
            "CAPS must be sorted by name"
        );
        i += 1;
    }
};

const fn name_less(a: &[u8], b: &[u8]) -> bool {
    let mut i = 0;
    while i < a.len() && i < b.len() {
        if a[i] != b[i] {
            return a[i] < b[i];
        }
        i += 1;
    }
    a.len() < b.len()
}

/// The value of the capability `name`, if the terminal has it.
pub(crate) fn lookup(name: &[u8]) -> Option<Value> {
    CAPS.binary_search_by(|&(n, _)| n.cmp(name))
        .ok()
        .map(|i| CAPS[i].1)
}

/// Appends a reply for each name in `request`, a list of hex-encoded names separated by `;`, in
/// order. A capability the terminal has is `DCS 1 + r Pt ST`, with `Pt` the name and, unless it is
/// a boolean, `=` and its value, in uppercase hex. A name it lacks is `DCS 0 + r Pt ST`, and an
/// empty name or one that isn't hex is `DCS 0 + r ST`, as in xterm. xterm stops at the first name
/// it lacks, and libghostty-vt doesn't reply to names it lacks; replying to every name tells the
/// program when it has all of its answers.
pub(crate) fn push_replies(out: &mut Vec<u8>, request: &[u8]) {
    let mut name = Vec::new();
    for hex_name in request.split(|&b| b == b';') {
        out.extend_from_slice(b"\x1bP");
        if decode_hex(hex_name, &mut name) {
            match lookup(&name) {
                Some(value) => {
                    out.extend_from_slice(b"1+r");
                    push_hex(out, &name);
                    match value {
                        Value::Bool => {}
                        Value::Num(n) => {
                            out.push(b'=');
                            push_hex(out, n.to_string().as_bytes());
                        }
                        Value::Str(s) => {
                            out.push(b'=');
                            push_hex(out, s);
                        }
                    }
                }
                None => {
                    out.extend_from_slice(b"0+r");
                    push_hex(out, &name);
                }
            }
        } else {
            out.extend_from_slice(b"0+r");
        }
        out.extend_from_slice(b"\x1b\\");
    }
}

/// Decodes `hex`, in either case, into `out`. Returns false for an empty, odd-length or non-hex
/// `hex`.
fn decode_hex(hex: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    let (pairs, rest) = hex.as_chunks::<2>();
    if pairs.is_empty() || !rest.is_empty() {
        return false;
    }
    for &[hi, lo] in pairs {
        let (Some(hi), Some(lo)) = (hex_digit(hi), hex_digit(lo)) else {
            return false;
        };
        out.push((hi << 4) | lo);
    }
    true
}

fn hex_digit(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for &b in bytes {
        out.push(DIGITS[usize::from(b >> 4)]);
        out.push(DIGITS[usize::from(b & 0xf)]);
    }
}
