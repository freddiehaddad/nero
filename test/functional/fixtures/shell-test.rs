//! Fake shell fixture for functional tests (`test/functional/fixtures/shell-test.c`).

use std::env;
use std::io::{self, BufRead, Read, Write};
use std::net::TcpStream;
use std::process;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

fn flush_all() {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
}

fn flush_wait() {
    flush_all();
    thread::sleep(Duration::from_millis(10));
}

fn help() {
    println!("Fake shell");
    println!();
    println!("Usage:");
    println!("  shell-test --help");
    println!("    Prints this help to stdout.");
    println!("  shell-test");
    println!("  shell-test EXE");
    println!("    Prints \"ready $ \" to stderr.");
    println!("  shell-test -t {{prompt text}}");
    println!("    Prints \"{{prompt text}} $ \" to stderr.");
    println!("  shell-test EXE \"prog args...\"");
    println!("    Prints \"ready $ prog args...\\n\" to stderr.");
    println!("  shell-test -t {{prompt text}} EXE \"prog args...\"");
    println!("    Prints \"{{prompt text}} $ progs args...\" to stderr.");
    println!("  shell-test EXECVE [key=value] ... -- \"prog\" \"arg0\" args...");
    println!("    Executes prog with command line arg0 args... using execve().");
    println!("    Each key=value pair passed is added to environ[] without deduplicating.");
    println!("  shell-test REP N {{text}}");
    println!("    Prints \"{{lnr}}: {{text}}\\n\" to stdout N times, pausing every 100 lines.");
    println!("    Example:");
    println!("      shell-test REP 97 \"foo bar\"");
    println!("      0: foo bar");
    println!("      ...");
    println!("      96: foo bar");
    println!("  shell-test REPFAST N {{text}}");
    println!("    Like REP, but print as fast as possible and then exit immediately.");
    println!("  shell-test DRAIN N");
    println!("    Writes N numbered lines to both output streams and exits with status 17.");
    println!("  shell-test CLIPBOARD_COPY PATH");
    println!("    Stores stdin in PATH.");
    println!("  shell-test CLIPBOARD_PASTE PATH");
    println!("    Writes PATH to stdout.");
    println!("  shell-test INTERACT");
    println!("    Prints \"interact $ \" to stderr, and waits for \"exit\" input.");
    println!("  shell-test HOLD");
    println!(
        "    Prints \"holding $ \" to stderr, and waits indefinitely (without reading stdin, unlike INTERACT)."
    );
    println!("  shell-test EXIT {{code}}");
    println!("    Exits immediately with exit code \"{{code}}\".");
    println!("  shell-test PROCESS_TREE ADDRESS DEPTH");
    println!("    Announces each process over TCP and waits for the connection to close.");
    println!("  shell-test ORPHAN ADDRESS");
    println!("    Starts a TCP-controlled child, prints its PID, and exits on stdin input.");
}

fn process_tree_fixture(address: &str, depth: u32) -> io::Result<()> {
    let mut control = TcpStream::connect(address)?;
    let _child = if depth > 0 {
        Some(
            process::Command::new(env::current_exe()?)
                .args(["PROCESS_TREE", address, &(depth - 1).to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        )
    } else {
        None
    };
    writeln!(control, "{}", process::id())?;
    io::copy(&mut control, &mut io::sink())?;
    Ok(())
}

fn orphan_fixture(address: &str) -> io::Result<()> {
    let child = process::Command::new(env::current_exe()?)
        .args(["PROCESS_TREE", address, "0"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    println!("{}", child.id());
    io::stdout().flush()?;
    io::stdin().read_exact(&mut [0])?;
    drop(child);
    Ok(())
}

/// Runs `prog` with the current environment plus the given `key=value` entries,
/// keeping duplicate names, which `process::Command` would merge.
#[cfg(unix)]
fn execve_fixture(args: &[String]) -> i32 {
    use std::ffi::{CString, c_char, c_int};
    unsafe extern "C" {
        static environ: *const *const c_char;
        fn execve(
            path: *const c_char,
            argv: *const *const c_char,
            envp: *const *const c_char,
        ) -> c_int;
    }

    let mut exec_index = 2;
    while exec_index < args.len() && args[exec_index] != "--" {
        if !args[exec_index].contains('=') {
            eprintln!(
                "EXECVE environment entry must contain '=': {}",
                args[exec_index]
            );
            return 6;
        }
        exec_index += 1;
    }
    if exec_index == args.len() {
        eprintln!("EXECVE missing -- separator");
        return 6;
    }
    if exec_index + 2 >= args.len() {
        eprintln!("EXECVE expects \"prog\" and \"arg0\"");
        return 6;
    }

    let to_cstrings = |items: &[String]| -> Vec<CString> {
        items
            .iter()
            .map(|item| CString::new(item.as_str()).unwrap())
            .collect()
    };
    let added_env = to_cstrings(&args[2..exec_index]);
    let prog = CString::new(args[exec_index + 1].as_str()).unwrap();
    let argv_owned = to_cstrings(&args[exec_index + 2..]);

    let mut envp: Vec<*const c_char> = Vec::new();
    // SAFETY: `environ` is a NULL-terminated array that nothing changes while
    // this single-threaded fixture reads it.
    unsafe {
        let mut env = environ;
        while !(*env).is_null() {
            envp.push(*env);
            env = env.add(1);
        }
    }
    envp.extend(added_env.iter().map(|entry| entry.as_ptr()));
    envp.push(std::ptr::null());
    let mut argv: Vec<*const c_char> = argv_owned.iter().map(|arg| arg.as_ptr()).collect();
    argv.push(std::ptr::null());

    // SAFETY: every pointer refers to a NUL-terminated string owned above or
    // by `environ`, and both arrays end with NULL.
    unsafe { execve(prog.as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    eprintln!("execve: {}", io::Error::last_os_error());
    6
}

fn sscanf_int(s: &str) -> Option<i32> {
    let trimmed = s.trim_start();
    let mut end = 0;
    for (idx, ch) in trimmed.char_indices() {
        if (idx == 0 && (ch == '+' || ch == '-')) || ch.is_ascii_digit() {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    trimmed[..end].parse::<i32>().ok()
}

#[cfg(unix)]
fn drain_tty() {
    unsafe extern "C" {
        fn tcdrain(fd: std::ffi::c_int) -> std::ffi::c_int;
    }
    unsafe {
        let _ = tcdrain(1);
        let _ = tcdrain(2);
    }
}

#[cfg(not(unix))]
fn drain_tty() {}

fn run(args: &[String]) -> i32 {
    if args.len() == 2 && args[1] == "--help" {
        help();
    }

    if args.len() >= 2 {
        match args[1].as_str() {
            "PROCESS_TREE" => {
                let (Some(address), Some(depth)) = (
                    args.get(2),
                    args.get(3).and_then(|depth| depth.parse::<u32>().ok()),
                ) else {
                    eprintln!("PROCESS_TREE expects an address and depth");
                    return 4;
                };
                if let Err(error) = process_tree_fixture(address, depth) {
                    eprintln!("{error}");
                    return 1;
                }
            }
            "ORPHAN" => {
                let Some(address) = args.get(2) else {
                    eprintln!("ORPHAN expects an address");
                    return 4;
                };
                if let Err(error) = orphan_fixture(address) {
                    eprintln!("{error}");
                    return 1;
                }
            }
            "CLIPBOARD_COPY" => {
                let Some(path) = args.get(2) else { return 4 };
                let mut bytes = Vec::new();
                io::stdin().read_to_end(&mut bytes).unwrap();
                std::fs::write(path, bytes).unwrap();
            }
            "CLIPBOARD_PASTE" => {
                let Some(path) = args.get(2) else { return 4 };
                io::stdout()
                    .write_all(&std::fs::read(path).unwrap())
                    .unwrap();
            }
            "-t" => {
                if args.len() < 3 {
                    eprintln!("Missing prompt text for -t option");
                    return 5;
                }
                eprint!("{} $ ", args[2]);
                if args.len() >= 5 && args[3] == "EXE" {
                    eprintln!("{}", args[4]);
                }
            }
            "EXE" => {
                if args.len() >= 3 {
                    eprintln!("ready $ {}", args[2]);
                } else {
                    eprint!("ready $ ");
                }
            }
            #[cfg(unix)]
            "EXECVE" => return execve_fixture(args),
            "REP" | "REPFAST" => {
                let fast = args[1] == "REPFAST";
                if args.len() != 4 {
                    eprintln!("REP/REPFAST expects exactly 3 arguments");
                    return 4;
                }
                let Some(count) = sscanf_int(&args[2]) else {
                    eprintln!("Invalid count: {}", args[2]);
                    return 4;
                };
                for i in 0..count {
                    println!("{i}: {}", args[3]);
                    if !fast && i % 100 == 0 {
                        thread::sleep(Duration::from_millis(1));
                    }
                    flush_all();
                }
            }
            "DRAIN" => {
                let Some(count) = args.get(2).and_then(|s| s.parse::<usize>().ok()) else {
                    return 4;
                };
                let mut out = io::BufWriter::new(io::stdout().lock());
                let mut err = io::BufWriter::new(io::stderr().lock());
                for i in 0..count {
                    writeln!(out, "stdout {i:04} abcdefghijklmnopqrstuvwxyz").unwrap();
                    writeln!(err, "stderr {i:04} ABCDEFGHIJKLMNOPQRSTUVWXYZ").unwrap();
                }
                out.flush().unwrap();
                err.flush().unwrap();
                return 17;
            }
            "UTF-8" => {
                let mut out = io::stdout();
                let _ = out.write_all(b"\xc3");
                flush_wait();
                let _ = out.write_all(b"\xa5\n");
                flush_wait();

                let _ = out.write_all(b"ref: \xc3\xa5\xcc\xb2\n");
                flush_wait();

                let _ = out.write_all(b"1: \xc3");
                flush_wait();
                let _ = out.write_all(b"\xa5\xcc\xb2\n");
                flush_wait();

                let _ = out.write_all(b"2: \xc3\xa5");
                flush_wait();
                let _ = out.write_all(b"\xcc\xb2\n");
                flush_wait();

                let _ = out.write_all(b"3: \xc3\xa5\xcc");
                flush_wait();
                let _ = out.write_all(b"\xb2\n");
                flush_wait();
            }
            "INTERACT" => {
                let stdin = io::stdin();
                let mut line = String::new();
                loop {
                    eprint!("interact $ ");
                    flush_all();
                    line.clear();
                    match stdin.lock().read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                    let mut parts = line.split_whitespace();
                    let cmd = parts.next().unwrap_or("");
                    let arg = parts.next().and_then(sscanf_int).unwrap_or(0);
                    if cmd == "exit" {
                        return arg;
                    }
                    eprintln!("command not found: {cmd}");
                }
            }
            "HOLD" => {
                eprint!("holding $ ");
                flush_all();
                loop {
                    thread::sleep(Duration::from_secs(1));
                }
            }
            "EXIT" => {
                let mut code = 1;
                if args.len() >= 3 {
                    let Some(parsed) = sscanf_int(&args[2]) else {
                        eprintln!("Invalid exit code: {}", args[2]);
                        return 2;
                    };
                    code = parsed;
                }
                return code;
            }
            _ => {
                eprintln!("Unknown first argument: {}", args[1]);
                return 3;
            }
        }
        flush_all();
        0
    } else if args.len() == 1 {
        eprint!("ready $ ");
        flush_all();
        0
    } else {
        eprintln!("Missing first argument");
        2
    }
}

fn main() {
    #[cfg(windows)]
    {
        const CP_UTF8: u32 = 65001;
        unsafe extern "system" {
            fn SetConsoleOutputCP(wCodePageID: u32) -> i32;
        }
        unsafe {
            SetConsoleOutputCP(CP_UTF8);
        }
    }
    let args: Vec<String> = env::args().collect();
    let code = run(&args);
    flush_all();
    drain_tty();
    process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sscanf_int_parses_leading_signed_integers() {
        assert_eq!(sscanf_int("42"), Some(42));
        assert_eq!(sscanf_int(" -7abc"), Some(-7));
        assert_eq!(sscanf_int("abc"), None);
    }
}
