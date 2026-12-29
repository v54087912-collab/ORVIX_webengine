//! Minimal terminal utilities (zero external dependencies).

use std::io::{self, Read, Write};
#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
extern "C" {
    fn isatty(fd: i32) -> i32;
}

/// Returns true if stdin (fd 0) is attached to a terminal.
#[cfg_attr(not(unix), allow(dead_code))]
pub fn stdin_is_tty() -> bool {
    #[cfg(unix)]
    unsafe {
        isatty(0) != 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// RAII guard that switches the terminal to non-canonical, no-echo single-key mode
/// (keeping signals and output post-processing enabled) and restores the previous
/// settings cleanly on drop.
pub struct RawModeGuard {
    saved_state: Option<String>,
}

impl RawModeGuard {
    pub fn enter() -> Self {
        #[cfg(unix)]
        {
            if !stdin_is_tty() {
                return Self { saved_state: None };
            }
            let saved = Command::new("stty")
                .arg("-g")
                .stdin(std::process::Stdio::inherit())
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty());

            if saved.is_some() {
                let ok = Command::new("stty")
                    .args(["-icanon", "-echo", "min", "1", "time", "0"])
                    .stdin(std::process::Stdio::inherit())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if !ok {
                    return Self { saved_state: None };
                }
            }
            Self { saved_state: saved }
        }
        #[cfg(not(unix))]
        {
            Self { saved_state: None }
        }
    }

    pub fn is_active(&self) -> bool {
        self.saved_state.is_some()
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(ref saved) = self.saved_state {
            let _ = Command::new("stty")
                .arg(saved)
                .stdin(std::process::Stdio::inherit())
                .status();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    Esc,
    Up,
    Down,
    PageUp,
    PageDown,
    Eof,
}

/// Reads a single keypress from stdin when in non-canonical mode.
pub fn read_key() -> io::Result<Key> {
    let mut stdin = io::stdin();
    let mut buf = [0u8; 1];
    let n = stdin.read(&mut buf)?;
    if n == 0 {
        return Ok(Key::Eof);
    }
    match buf[0] {
        b'\r' | b'\n' => Ok(Key::Enter),
        0x7f | 0x08 => Ok(Key::Backspace),
        0x04 => Ok(Key::Eof),
        0x1b => {
            // Best-effort read of ANSI escape sequence if present.
            let mut seq = [0u8; 2];
            if stdin.read(&mut seq[..1]).unwrap_or(0) == 1 && seq[0] == b'[' {
                if stdin.read(&mut seq[1..2]).unwrap_or(0) == 1 {
                    return match seq[1] {
                        b'A' => Ok(Key::Up),
                        b'B' => Ok(Key::Down),
                        b'5' => {
                            let mut tilde = [0u8; 1];
                            let _ = stdin.read(&mut tilde);
                            Ok(Key::PageUp)
                        }
                        b'6' => {
                            let mut tilde = [0u8; 1];
                            let _ = stdin.read(&mut tilde);
                            Ok(Key::PageDown)
                        }
                        _ => Ok(Key::Esc),
                    };
                }
            }
            Ok(Key::Esc)
        }
        b => Ok(Key::Char(b as char)),
    }
}

/// Reads an echoed command line while in non-canonical mode, seeded with `initial`.
/// Returns `None` if cancelled with Esc or EOF.
pub fn read_command_line(prompt: &str, initial: &str) -> io::Result<Option<String>> {
    let mut out = io::stdout();
    let mut buf = String::from(initial);
    write!(out, "\r{}{}", prompt, buf)?;
    out.flush()?;

    loop {
        match read_key()? {
            Key::Enter => {
                writeln!(out)?;
                out.flush()?;
                return Ok(Some(buf));
            }
            Key::Esc => {
                writeln!(out, " (cancelled)")?;
                out.flush()?;
                return Ok(None);
            }
            Key::Eof => {
                writeln!(out)?;
                out.flush()?;
                return Ok(None);
            }
            Key::Backspace => {
                if buf.pop().is_some() {
                    write!(out, "\x08 \x08")?;
                    out.flush()?;
                }
            }
            Key::Char(c) if !c.is_control() => {
                buf.push(c);
                write!(out, "{}", c)?;
                out.flush()?;
            }
            _ => {}
        }
    }
}
