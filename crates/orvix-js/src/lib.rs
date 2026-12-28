mod ffi;
mod host;
mod runtime;

#[cfg(test)]
mod tests;

use std::fmt;

pub use runtime::JsRuntime;

#[derive(Clone, Debug)]
pub struct JsConfig {
    pub memory_limit_bytes: usize,
    pub stack_limit_bytes: usize,
    pub timeout_ms: u64,
    pub max_scripts: usize,
    pub max_script_bytes: usize,
    pub max_timers: usize,
    pub max_console_entries: usize,
}

impl Default for JsConfig {
    fn default() -> Self {
        Self {
            memory_limit_bytes: 16 * 1024 * 1024, // 16 MiB
            stack_limit_bytes: 512 * 1024,        // 512 KiB
            timeout_ms: 2000,
            max_scripts: 64,
            max_script_bytes: 2 * 1024 * 1024, // 2 MiB
            max_timers: 128,
            max_console_entries: 256,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JsStats {
    pub scripts_run: usize,
    pub scripts_blocked: usize,
    pub scripts_failed: usize,
    pub events_dispatched: usize,
    pub fetch_requests: usize,
    pub fetch_blocked: usize,
    pub console_messages: usize,
    pub memory_used_bytes: usize,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsError {
    InitFailed(String),
    SyntaxOrRuntime(String),
    Timeout,
    MemoryLimit,
    Disabled,
    ScriptBlocked(String),
}

impl fmt::Display for JsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JsError::InitFailed(msg) => write!(f, "JS init failed: {}", msg),
            JsError::SyntaxOrRuntime(msg) => write!(f, "JS error: {}", msg),
            JsError::Timeout => write!(f, "JS execution timed out"),
            JsError::MemoryLimit => write!(f, "JS memory limit exceeded"),
            JsError::Disabled => write!(f, "JS execution disabled"),
            JsError::ScriptBlocked(msg) => write!(f, "JS script blocked: {}", msg),
        }
    }
}

impl std::error::Error for JsError {}
