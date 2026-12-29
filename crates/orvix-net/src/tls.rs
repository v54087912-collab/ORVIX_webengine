//! Minimal, zero-dependency OpenSSL 3.x TLS client wrapper with STRICT
//! certificate, hostname/IP, SNI, and TLS 1.2+ verification.

use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::os::raw::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(windows)]
use std::os::windows::io::AsRawSocket;
use std::ptr;
use std::sync::{Mutex, OnceLock};

use crate::error::{NetError, Result};

// Verified against OpenSSL 3.5.9 headers.
const SSL_VERIFY_PEER: c_int = 0x01;
const SSL_CTRL_SET_SESS_CACHE_MODE: c_int = 44;
const SSL_CTRL_SET_TLSEXT_HOSTNAME: c_int = 55;
const SSL_CTRL_SET_MIN_PROTO_VERSION: c_int = 123;
const SSL_SESS_CACHE_CLIENT: c_long = 0x0001;
const TLSEXT_NAMETYPE_HOST_NAME: c_long = 0;
const TLS1_2_VERSION: c_long = 0x0303;
const X509_V_OK: c_long = 0;
const X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS: c_uint = 0x4;
const MAX_CACHED_TLS_SESSIONS: usize = 32;

const SSL_ERROR_SSL: c_int = 1;
const SSL_ERROR_WANT_READ: c_int = 2;
const SSL_ERROR_WANT_WRITE: c_int = 3;
const SSL_ERROR_SYSCALL: c_int = 5;
const SSL_ERROR_ZERO_RETURN: c_int = 6;

#[repr(C)]
struct SSL_METHOD {
    _private: [u8; 0],
}
#[repr(C)]
struct SSL_CTX {
    _private: [u8; 0],
}
#[repr(C)]
struct SSL {
    _private: [u8; 0],
}
#[repr(C)]
struct SSL_SESSION {
    _private: [u8; 0],
}
#[repr(C)]
struct X509_VERIFY_PARAM {
    _private: [u8; 0],
}
#[cfg(windows)]
#[repr(C)]
struct X509 {
    _private: [u8; 0],
}
#[cfg(windows)]
#[repr(C)]
struct X509_STORE {
    _private: [u8; 0],
}

#[link(name = "ssl")]
extern "C" {
    fn TLS_client_method() -> *const SSL_METHOD;
    fn SSL_CTX_new(meth: *const SSL_METHOD) -> *mut SSL_CTX;
    fn SSL_CTX_free(ctx: *mut SSL_CTX);
    fn SSL_CTX_set_default_verify_paths(ctx: *mut SSL_CTX) -> c_int;
    #[cfg(windows)]
    fn SSL_CTX_get_cert_store(ctx: *const SSL_CTX) -> *mut X509_STORE;
    fn SSL_CTX_set_verify(
        ctx: *mut SSL_CTX,
        mode: c_int,
        callback: *const c_void,
    );
    fn SSL_CTX_ctrl(
        ctx: *mut SSL_CTX,
        cmd: c_int,
        larg: c_long,
        parg: *mut c_void,
    ) -> c_long;

    fn SSL_new(ctx: *mut SSL_CTX) -> *mut SSL;
    fn SSL_free(ssl: *mut SSL);
    fn SSL_set_fd(ssl: *mut SSL, fd: c_int) -> c_int;
    fn SSL_set_session(ssl: *mut SSL, session: *mut SSL_SESSION) -> c_int;
    fn SSL_get1_session(ssl: *mut SSL) -> *mut SSL_SESSION;
    fn SSL_SESSION_free(ses: *mut SSL_SESSION);
    fn SSL_SESSION_is_resumable(s: *const SSL_SESSION) -> c_int;
    fn SSL_ctrl(
        ssl: *mut SSL,
        cmd: c_int,
        larg: c_long,
        parg: *mut c_void,
    ) -> c_long;
    fn SSL_get0_param(ssl: *mut SSL) -> *mut X509_VERIFY_PARAM;
    fn SSL_connect(ssl: *mut SSL) -> c_int;
    fn SSL_read(ssl: *mut SSL, buf: *mut c_void, num: c_int) -> c_int;
    fn SSL_write(ssl: *mut SSL, buf: *const c_void, num: c_int) -> c_int;
    fn SSL_shutdown(ssl: *mut SSL) -> c_int;
    fn SSL_get_error(ssl: *const SSL, ret: c_int) -> c_int;
    fn SSL_get_verify_result(ssl: *const SSL) -> c_long;
}

#[link(name = "crypto")]
extern "C" {
    fn X509_VERIFY_PARAM_set_hostflags(param: *mut X509_VERIFY_PARAM, flags: c_uint);
    fn X509_VERIFY_PARAM_set1_host(
        param: *mut X509_VERIFY_PARAM,
        name: *const c_char,
        namelen: usize,
    ) -> c_int;
    fn X509_VERIFY_PARAM_set1_ip_asc(
        param: *mut X509_VERIFY_PARAM,
        ipasc: *const c_char,
    ) -> c_int;
    fn X509_verify_cert_error_string(n: c_long) -> *const c_char;
    fn ERR_get_error() -> c_ulong;
    fn ERR_clear_error();
    fn ERR_error_string_n(e: c_ulong, buf: *mut c_char, len: usize);
    #[cfg(windows)]
    fn d2i_X509(px: *mut *mut X509, in_: *mut *const u8, len: c_long) -> *mut X509;
    #[cfg(windows)]
    fn X509_STORE_add_cert(ctx: *mut X509_STORE, x: *mut X509) -> c_int;
    #[cfg(windows)]
    fn X509_free(a: *mut X509);
}

#[cfg(windows)]
#[repr(C)]
struct CertContext {
    dw_cert_encoding_type: u32,
    pb_cert_encoded: *const u8,
    cb_cert_encoded: u32,
    p_cert_info: *mut c_void,
    h_cert_store: *mut c_void,
}

#[cfg(windows)]
#[link(name = "crypt32")]
extern "system" {
    fn CertOpenSystemStoreA(h_prov: *mut c_void, sz_subsystem_protocol: *const u8) -> *mut c_void;
    fn CertEnumCertificatesInStore(
        h_cert_store: *mut c_void,
        p_prev_cert_context: *const CertContext,
    ) -> *const CertContext;
    fn CertCloseStore(h_cert_store: *mut c_void, dw_flags: u32) -> c_int;
}

/// Load trusted Root CA certificates from the Windows system `ROOT` certificate store.
#[cfg(windows)]
unsafe fn load_windows_root_certs(ctx: *mut SSL_CTX) -> usize {
    const X509_ASN_ENCODING: u32 = 0x0000_0001;
    let store = SSL_CTX_get_cert_store(ctx);
    if store.is_null() {
        return 0;
    }
    let h_store = CertOpenSystemStoreA(ptr::null_mut(), b"ROOT\0".as_ptr());
    if h_store.is_null() {
        return 0;
    }
    let mut loaded = 0usize;
    let mut prev: *const CertContext = ptr::null();
    loop {
        let cert_ctx = CertEnumCertificatesInStore(h_store, prev);
        if cert_ctx.is_null() {
            break;
        }
        prev = cert_ctx;
        let c = &*cert_ctx;
        if (c.dw_cert_encoding_type & X509_ASN_ENCODING) == 0
            || c.pb_cert_encoded.is_null()
            || c.cb_cert_encoded == 0
        {
            continue;
        }
        let mut p = c.pb_cert_encoded;
        let x509 = d2i_X509(ptr::null_mut(), &mut p, c.cb_cert_encoded as c_long);
        if !x509.is_null() {
            if X509_STORE_add_cert(store, x509) == 1 {
                loaded += 1;
            }
            // Clear duplicate-cert errors so subsequent additions stay clean.
            ERR_clear_error();
            X509_free(x509);
        }
    }
    let _ = CertCloseStore(h_store, 0);
    loaded
}

/// Process-wide read-only `SSL_CTX` so we load the system trust store once instead of per handshake.
struct SharedSslCtx(*mut SSL_CTX);

// OpenSSL 3.x permits concurrent `SSL_new(ctx)` calls on a configured read-only `SSL_CTX`.
unsafe impl Send for SharedSslCtx {}
unsafe impl Sync for SharedSslCtx {}

/// Owned OpenSSL session ticket handle for TLS session resumption.
struct SharedSslSession(*mut SSL_SESSION);

unsafe impl Send for SharedSslSession {}

impl Drop for SharedSslSession {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { SSL_SESSION_free(self.0) };
        }
    }
}

fn tls_session_cache() -> &'static Mutex<HashMap<String, SharedSslSession>> {
    static CACHE: OnceLock<Mutex<HashMap<String, SharedSslSession>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shared_ssl_ctx() -> Result<*mut SSL_CTX> {
    static CTX: OnceLock<std::result::Result<SharedSslCtx, String>> = OnceLock::new();
    let res = CTX.get_or_init(|| unsafe {
        ERR_clear_error();

        let method = TLS_client_method();
        if method.is_null() {
            return Err(last_openssl_error("TLS_client_method"));
        }

        let ctx = SSL_CTX_new(method);
        if ctx.is_null() {
            return Err(last_openssl_error("SSL_CTX_new"));
        }

        // Enforce TLS 1.2 minimum (allows TLS 1.2 and TLS 1.3).
        if SSL_CTX_ctrl(
            ctx,
            SSL_CTRL_SET_MIN_PROTO_VERSION,
            TLS1_2_VERSION,
            ptr::null_mut(),
        ) != 1
        {
            let err = last_openssl_error("SSL_CTX_set_min_proto_version");
            SSL_CTX_free(ctx);
            return Err(err);
        }

        // Enable client-side TLS session caching for faster reconnects.
        let _ = SSL_CTX_ctrl(ctx, SSL_CTRL_SET_SESS_CACHE_MODE, SSL_SESS_CACHE_CLIENT, ptr::null_mut());

        // Load system trust store once.
        #[cfg(windows)]
        {
            let _ = SSL_CTX_set_default_verify_paths(ctx);
            ERR_clear_error();
            let loaded = load_windows_root_certs(ctx);
            if loaded == 0 {
                SSL_CTX_free(ctx);
                return Err("failed to load trusted CA certificates from Windows ROOT store".into());
            }
        }
        #[cfg(not(windows))]
        if SSL_CTX_set_default_verify_paths(ctx) != 1 {
            let err = last_openssl_error("SSL_CTX_set_default_verify_paths");
            SSL_CTX_free(ctx);
            return Err(err);
        }

        // Strict certificate chain verification; never disable.
        SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, ptr::null());
        Ok(SharedSslCtx(ctx))
    });
    match res {
        Ok(shared) => Ok(shared.0),
        Err(msg) => Err(NetError::TlsError(msg.clone())),
    }
}

/// TLS stream wrapping a connected `TcpStream` and per-connection OpenSSL handle.
/// Field drop order matters: `ssl` must be freed before `_stream` closes the fd.
pub struct TlsStream {
    ssl: *mut SSL,
    _stream: TcpStream,
}

// `TlsStream` owns its `SSL` object exclusively and never shares it across threads without `&mut`.
unsafe impl Send for TlsStream {}

impl Drop for TlsStream {
    fn drop(&mut self) {
        unsafe {
            if !self.ssl.is_null() {
                let _ = SSL_shutdown(self.ssl);
                SSL_free(self.ssl);
                self.ssl = ptr::null_mut();
            }
        }
    }
}

/// Upgrade a connected `TcpStream` to TLS with strict CA, SNI, TLS 1.2+, and hostname/IP verification.
pub fn connect(stream: TcpStream, host: &str) -> Result<TlsStream> {
    let c_host = CString::new(host)
        .map_err(|_| NetError::TlsError("hostname contains NUL byte".into()))?;
    let is_ip = host.parse::<IpAddr>().is_ok();
    let ctx = shared_ssl_ctx()?;

    unsafe {
        ERR_clear_error();

        let ssl = SSL_new(ctx);
        if ssl.is_null() {
            return Err(NetError::TlsError(last_openssl_error("SSL_new")));
        }

        let tls = TlsStream {
            ssl,
            _stream: stream,
        };

        // Enable strict hostname or IP SAN verification.
        let param = SSL_get0_param(tls.ssl);
        if param.is_null() {
            return Err(NetError::TlsError("SSL_get0_param returned null".into()));
        }
        if is_ip {
            if X509_VERIFY_PARAM_set1_ip_asc(param, c_host.as_ptr()) != 1 {
                return Err(NetError::TlsError(last_openssl_error(
                    "X509_VERIFY_PARAM_set1_ip_asc",
                )));
            }
        } else {
            X509_VERIFY_PARAM_set_hostflags(param, X509_CHECK_FLAG_NO_PARTIAL_WILDCARDS);
            if X509_VERIFY_PARAM_set1_host(param, c_host.as_ptr(), host.len()) != 1 {
                return Err(NetError::TlsError(last_openssl_error(
                    "X509_VERIFY_PARAM_set1_host",
                )));
            }
            // Send SNI extension for DNS hostnames (RFC 6066 forbids IP literals in SNI).
            if SSL_ctrl(
                tls.ssl,
                SSL_CTRL_SET_TLSEXT_HOSTNAME,
                TLSEXT_NAMETYPE_HOST_NAME,
                c_host.as_ptr() as *mut c_void,
            ) != 1
            {
                return Err(NetError::TlsError(last_openssl_error(
                    "SSL_set_tlsext_host_name",
                )));
            }
        }

        #[cfg(unix)]
        let fd = tls._stream.as_raw_fd();
        #[cfg(windows)]
        let fd = tls._stream.as_raw_socket() as c_int;
        if SSL_set_fd(tls.ssl, fd) != 1 {
            return Err(NetError::TlsError(last_openssl_error("SSL_set_fd")));
        }

        if let Ok(cache) = tls_session_cache().lock() {
            if let Some(sess) = cache.get(host) {
                let _ = SSL_set_session(tls.ssl, sess.0);
            }
        }

        let ret = SSL_connect(tls.ssl);
        if ret != 1 {
            let verify_res = SSL_get_verify_result(tls.ssl);
            if verify_res != X509_V_OK {
                return Err(NetError::TlsError(format!(
                    "certificate verification failed for '{}': {}",
                    host,
                    verify_error_string(verify_res)
                )));
            }
            let ssl_err = SSL_get_error(tls.ssl, ret);
            let detail = match ssl_err {
                SSL_ERROR_WANT_READ => "TLS handshake timed out (SSL_ERROR_WANT_READ)".to_string(),
                SSL_ERROR_WANT_WRITE => "TLS handshake timed out (SSL_ERROR_WANT_WRITE)".to_string(),
                SSL_ERROR_ZERO_RETURN => "peer closed connection during TLS handshake".to_string(),
                _ => last_openssl_error("SSL_connect"),
            };
            return Err(NetError::TlsError(format!(
                "TLS handshake failed for '{}' (ssl_error={}): {}",
                host, ssl_err, detail
            )));
        }

        // Defense-in-depth: explicitly check verify result even after SSL_connect succeeded.
        let verify_res = SSL_get_verify_result(tls.ssl);
        if verify_res != X509_V_OK {
            return Err(NetError::TlsError(format!(
                "certificate verification failed for '{}': {}",
                host,
                verify_error_string(verify_res)
            )));
        }

        let sess = SSL_get1_session(tls.ssl);
        if !sess.is_null() {
            if SSL_SESSION_is_resumable(sess) != 0 {
                if let Ok(mut cache) = tls_session_cache().lock() {
                    if cache.len() >= MAX_CACHED_TLS_SESSIONS && !cache.contains_key(host) {
                        cache.clear();
                    }
                    cache.insert(host.to_string(), SharedSslSession(sess));
                } else {
                    SSL_SESSION_free(sess);
                }
            } else {
                SSL_SESSION_free(sess);
            }
        }

        Ok(tls)
    }
}

impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = buf.len().min(c_int::MAX as usize) as c_int;
        loop {
            unsafe {
                ERR_clear_error();
                let n = SSL_read(self.ssl, buf.as_mut_ptr() as *mut c_void, len);
                if n > 0 {
                    return Ok(n as usize);
                }
                match SSL_get_error(self.ssl, n) {
                    SSL_ERROR_ZERO_RETURN => return Ok(0),
                    SSL_ERROR_WANT_READ | SSL_ERROR_WANT_WRITE => continue,
                    SSL_ERROR_SYSCALL => {
                        let e = ERR_get_error();
                        if e == 0 {
                            let last = io::Error::last_os_error();
                            if last.raw_os_error() == Some(0) {
                                return Ok(0);
                            }
                            return Err(last);
                        }
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            format_openssl_code(e),
                        ));
                    }
                    SSL_ERROR_SSL => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            last_openssl_error("SSL_read"),
                        ));
                    }
                    code => {
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            format!("SSL_read error code {}: {}", code, last_openssl_error("SSL_read")),
                        ));
                    }
                }
            }
        }
    }
}

impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let len = buf.len().min(c_int::MAX as usize) as c_int;
        loop {
            unsafe {
                ERR_clear_error();
                let n = SSL_write(self.ssl, buf.as_ptr() as *const c_void, len);
                if n > 0 {
                    return Ok(n as usize);
                }
                match SSL_get_error(self.ssl, n) {
                    SSL_ERROR_WANT_READ | SSL_ERROR_WANT_WRITE => continue,
                    SSL_ERROR_SYSCALL => {
                        let e = ERR_get_error();
                        if e == 0 {
                            return Err(io::Error::last_os_error());
                        }
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            format_openssl_code(e),
                        ));
                    }
                    code => {
                        return Err(io::Error::new(
                            io::ErrorKind::Other,
                            format!("SSL_write error code {}: {}", code, last_openssl_error("SSL_write")),
                        ));
                    }
                }
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self._stream.flush()
    }
}

fn verify_error_string(code: c_long) -> String {
    unsafe {
        let ptr = X509_verify_cert_error_string(code);
        if ptr.is_null() {
            format!("verify error {}", code)
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
}

fn last_openssl_error(ctx: &str) -> String {
    unsafe {
        let mut msgs = Vec::new();
        loop {
            let e = ERR_get_error();
            if e == 0 {
                break;
            }
            msgs.push(format_openssl_code(e));
        }
        if msgs.is_empty() {
            format!("{} failed", ctx)
        } else {
            format!("{}: {}", ctx, msgs.join("; "))
        }
    }
}

fn format_openssl_code(code: c_ulong) -> String {
    let mut buf = [0u8; 256];
    unsafe {
        ERR_error_string_n(code, buf.as_mut_ptr() as *mut c_char, buf.len());
        CStr::from_ptr(buf.as_ptr() as *const c_char)
            .to_string_lossy()
            .into_owned()
    }
}
