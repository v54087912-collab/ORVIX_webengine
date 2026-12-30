use std::fmt;
use std::io;

#[derive(Debug)]
pub enum NetError {
    Blocked(String),
    DisallowedScheme(String),
    TlsError(String),
    TooManyRedirects(usize),
    ResponseTooLarge(usize),
    Timeout(String),
    Io(io::Error),
    InvalidUrl(String),
    Http(String),
    Proxy(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NetError::Blocked(msg) => write!(f, "blocked by privacy policy: {}", msg),
            NetError::DisallowedScheme(s) => write!(f, "disallowed URL scheme: {}", s),
            NetError::TlsError(msg) => write!(f, "TLS error: {}", msg),
            NetError::TooManyRedirects(n) => write!(f, "too many redirects (max {})", n),
            NetError::ResponseTooLarge(max) => {
                write!(f, "response exceeded max size of {} bytes", max)
            }
            NetError::Timeout(msg) => write!(f, "request timed out: {}", msg),
            NetError::Io(err) => write!(f, "I/O error: {}", err),
            NetError::InvalidUrl(msg) => write!(f, "invalid URL: {}", msg),
            NetError::Http(msg) => write!(f, "HTTP protocol error: {}", msg),
            NetError::Proxy(msg) => write!(f, "proxy error: {}", msg),
        }
    }
}

impl std::error::Error for NetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            NetError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for NetError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => {
                NetError::Timeout(err.to_string())
            }
            _ => NetError::Io(err),
        }
    }
}

pub type Result<T> = std::result::Result<T, NetError>;
