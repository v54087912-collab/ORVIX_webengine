//! HTTP content decoding for gzip, deflate, and brotli.
//!
//! Uses the system `libz` and `libbrotlidec` libraries (no crates.io deps).
//! Decompressed output is capped by `max_bytes` to limit decompression bombs.

use std::os::raw::{c_char, c_int, c_ulong, c_void};
use std::ptr;

use crate::error::{NetError, Result};

const Z_NO_FLUSH: c_int = 0;
const Z_FINISH: c_int = 4;
const Z_OK: c_int = 0;
const Z_STREAM_END: c_int = 1;
const Z_BUF_ERROR: c_int = -5;

const BROTLI_DECODER_RESULT_ERROR: c_int = 0;
const BROTLI_DECODER_RESULT_SUCCESS: c_int = 1;
const BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT: c_int = 2;
const BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT: c_int = 3;

/// Encodings advertised in `Accept-Encoding`.
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br";

#[repr(C)]
struct ZStream {
    next_in: *const u8,
    avail_in: u32,
    total_in: c_ulong,
    next_out: *mut u8,
    avail_out: u32,
    total_out: c_ulong,
    msg: *const c_char,
    state: *mut c_void,
    zalloc: *mut c_void,
    zfree: *mut c_void,
    opaque: *mut c_void,
    data_type: c_int,
    adler: c_ulong,
    reserved: c_ulong,
}

impl ZStream {
    fn zeroed() -> Self {
        Self {
            next_in: ptr::null(),
            avail_in: 0,
            total_in: 0,
            next_out: ptr::null_mut(),
            avail_out: 0,
            total_out: 0,
            msg: ptr::null(),
            state: ptr::null_mut(),
            zalloc: ptr::null_mut(),
            zfree: ptr::null_mut(),
            opaque: ptr::null_mut(),
            data_type: 0,
            adler: 0,
            reserved: 0,
        }
    }
}

#[link(name = "z")]
extern "C" {
    fn zlibVersion() -> *const c_char;
    fn inflateInit2_(
        strm: *mut ZStream,
        window_bits: c_int,
        version: *const c_char,
        stream_size: c_int,
    ) -> c_int;
    fn inflate(strm: *mut ZStream, flush: c_int) -> c_int;
    fn inflateEnd(strm: *mut ZStream) -> c_int;
}

#[repr(C)]
struct BrotliDecoderState {
    _private: [u8; 0],
}

#[link(name = "brotlidec")]
extern "C" {
    fn BrotliDecoderCreateInstance(
        alloc_func: *mut c_void,
        free_func: *mut c_void,
        opaque: *mut c_void,
    ) -> *mut BrotliDecoderState;
    fn BrotliDecoderDestroyInstance(state: *mut BrotliDecoderState);
    fn BrotliDecoderDecompressStream(
        state: *mut BrotliDecoderState,
        available_in: *mut usize,
        next_in: *mut *const u8,
        available_out: *mut usize,
        next_out: *mut *mut u8,
        total_out: *mut usize,
    ) -> c_int;
}

/// Decode an HTTP response body according to `Content-Encoding`.
///
/// Multiple encodings are applied in reverse order (RFC 9110). `identity` is a no-op.
pub fn decode_content_encoding(encoding_header: &str, body: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let encodings: Vec<String> = encoding_header
        .split(',')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty() && part != "identity")
        .collect();
    if encodings.is_empty() {
        if body.len() > max_bytes {
            return Err(NetError::ResponseTooLarge(max_bytes));
        }
        return Ok(body.to_vec());
    }

    let mut current = body.to_vec();
    for encoding in encodings.iter().rev() {
        current = match encoding.as_str() {
            "gzip" | "x-gzip" => inflate_zlib(&current, 15 + 16, max_bytes)?,
            "deflate" => inflate_http_deflate(&current, max_bytes)?,
            "br" => brotli_decompress(&current, max_bytes)?,
            other => {
                return Err(NetError::Http(format!(
                    "unsupported Content-Encoding '{}'",
                    other
                )))
            }
        };
    }
    Ok(current)
}

fn inflate_http_deflate(input: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    match inflate_zlib(input, 15, max_bytes) {
        Ok(out) => Ok(out),
        Err(NetError::ResponseTooLarge(n)) => Err(NetError::ResponseTooLarge(n)),
        Err(_) => inflate_zlib(input, -15, max_bytes),
    }
}

fn inflate_zlib(input: &[u8], window_bits: c_int, max_bytes: usize) -> Result<Vec<u8>> {
    if input.is_empty() {
        return Ok(Vec::new());
    }

    let mut stream = ZStream::zeroed();
    let init = unsafe {
        inflateInit2_(
            &mut stream,
            window_bits,
            zlibVersion(),
            std::mem::size_of::<ZStream>() as c_int,
        )
    };
    if init != Z_OK {
        return Err(NetError::Http("zlib inflateInit2 failed".into()));
    }

    let result = inflate_loop(&mut stream, input, max_bytes);
    unsafe {
        inflateEnd(&mut stream);
    }
    result
}

fn inflate_loop(stream: &mut ZStream, input: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let initial_cap = input.len().saturating_mul(2).min(max_bytes).max(4096);
    let mut output = Vec::with_capacity(initial_cap);
    let mut in_off = 0usize;
    let mut chunk = [0u8; 16 * 1024];

    loop {
        if stream.avail_in == 0 && in_off < input.len() {
            let remain = input.len() - in_off;
            let take = remain.min(u32::MAX as usize);
            stream.next_in = unsafe { input.as_ptr().add(in_off) };
            stream.avail_in = take as u32;
            in_off += take;
        }

        stream.next_out = chunk.as_mut_ptr();
        stream.avail_out = chunk.len() as u32;

        let flush = if in_off >= input.len() && stream.avail_in == 0 {
            Z_FINISH
        } else {
            Z_NO_FLUSH
        };
        let rc = unsafe { inflate(stream, flush) };
        let produced = chunk.len() - stream.avail_out as usize;
        if produced > 0 {
            if output.len().saturating_add(produced) > max_bytes {
                return Err(NetError::ResponseTooLarge(max_bytes));
            }
            output.extend_from_slice(&chunk[..produced]);
        }

        match rc {
            Z_STREAM_END => return Ok(output),
            Z_OK => continue,
            Z_BUF_ERROR if produced == 0 && stream.avail_in == 0 && in_off >= input.len() => {
                return Err(NetError::Http("truncated compressed HTTP body".into()));
            }
            Z_BUF_ERROR => continue,
            _ => {
                let msg = if stream.msg.is_null() {
                    "zlib inflate failed".to_string()
                } else {
                    unsafe { std::ffi::CStr::from_ptr(stream.msg) }
                        .to_string_lossy()
                        .into_owned()
                };
                return Err(NetError::Http(format!("compressed body decode error: {}", msg)));
            }
        }
    }
}

fn brotli_decompress(input: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let state = unsafe { BrotliDecoderCreateInstance(ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
    if state.is_null() {
        return Err(NetError::Http("brotli decoder init failed".into()));
    }

    let result = brotli_loop(state, input, max_bytes);
    unsafe {
        BrotliDecoderDestroyInstance(state);
    }
    result
}

fn brotli_loop(state: *mut BrotliDecoderState, input: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    let initial_cap = input.len().saturating_mul(2).min(max_bytes).max(4096);
    let mut output = Vec::with_capacity(initial_cap);
    let mut next_in = input.as_ptr();
    let mut available_in = input.len();
    let mut chunk = [0u8; 16 * 1024];

    loop {
        let mut next_out = chunk.as_mut_ptr();
        let mut available_out = chunk.len();
        let rc = unsafe {
            BrotliDecoderDecompressStream(
                state,
                &mut available_in,
                &mut next_in,
                &mut available_out,
                &mut next_out,
                ptr::null_mut(),
            )
        };
        let produced = chunk.len() - available_out;
        if produced > 0 {
            if output.len().saturating_add(produced) > max_bytes {
                return Err(NetError::ResponseTooLarge(max_bytes));
            }
            output.extend_from_slice(&chunk[..produced]);
        }

        match rc {
            BROTLI_DECODER_RESULT_SUCCESS => return Ok(output),
            BROTLI_DECODER_RESULT_NEEDS_MORE_OUTPUT => continue,
            BROTLI_DECODER_RESULT_NEEDS_MORE_INPUT => {
                return Err(NetError::Http("truncated brotli HTTP body".into()));
            }
            BROTLI_DECODER_RESULT_ERROR => {
                return Err(NetError::Http("brotli decode error".into()));
            }
            _ => return Err(NetError::Http("unexpected brotli decoder result".into())),
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    const Z_DEFAULT_COMPRESSION: c_int = -1;
    const Z_MEM_LEVEL: c_int = 8;
    const Z_DEFLATED: c_int = 8;
    const Z_DEFAULT_STRATEGY: c_int = 0;

    #[link(name = "z")]
    extern "C" {
        fn deflateInit2_(
            strm: *mut ZStream,
            level: c_int,
            method: c_int,
            window_bits: c_int,
            mem_level: c_int,
            strategy: c_int,
            version: *const c_char,
            stream_size: c_int,
        ) -> c_int;
        fn deflate(strm: *mut ZStream, flush: c_int) -> c_int;
        fn deflateEnd(strm: *mut ZStream) -> c_int;
    }

    #[link(name = "brotlienc")]
    extern "C" {
        fn BrotliEncoderCompress(
            quality: c_int,
            lgwin: c_int,
            mode: c_int,
            input_size: usize,
            input_buffer: *const u8,
            encoded_size: *mut usize,
            encoded_buffer: *mut u8,
        ) -> c_int;
    }

    pub fn gzip_compress(input: &[u8]) -> Vec<u8> {
        zlib_compress(input, 15 + 16)
    }

    pub fn zlib_compress_wrapped(input: &[u8]) -> Vec<u8> {
        zlib_compress(input, 15)
    }

    pub fn raw_deflate_compress(input: &[u8]) -> Vec<u8> {
        zlib_compress(input, -15)
    }

    fn zlib_compress(input: &[u8], window_bits: c_int) -> Vec<u8> {
        let mut stream = ZStream::zeroed();
        let init = unsafe {
            deflateInit2_(
                &mut stream,
                Z_DEFAULT_COMPRESSION,
                Z_DEFLATED,
                window_bits,
                Z_MEM_LEVEL,
                Z_DEFAULT_STRATEGY,
                zlibVersion(),
                std::mem::size_of::<ZStream>() as c_int,
            )
        };
        assert_eq!(init, Z_OK, "deflateInit2 failed");

        let mut output = Vec::new();
        let mut chunk = vec![0u8; 16 * 1024];
        stream.next_in = input.as_ptr();
        stream.avail_in = input.len() as u32;

        loop {
            stream.next_out = chunk.as_mut_ptr();
            stream.avail_out = chunk.len() as u32;
            let rc = unsafe { deflate(&mut stream, Z_FINISH) };
            let produced = chunk.len() - stream.avail_out as usize;
            output.extend_from_slice(&chunk[..produced]);
            if rc == Z_STREAM_END {
                break;
            }
            assert!(rc == Z_OK || rc == Z_BUF_ERROR, "deflate failed: {}", rc);
        }
        unsafe {
            deflateEnd(&mut stream);
        }
        output
    }

    pub fn brotli_compress(input: &[u8]) -> Vec<u8> {
        let mut encoded_size = input.len().saturating_mul(2).saturating_add(1024);
        let mut encoded = vec![0u8; encoded_size];
        let ok = unsafe {
            BrotliEncoderCompress(
                5,
                22,
                0,
                input.len(),
                input.as_ptr(),
                &mut encoded_size,
                encoded.as_mut_ptr(),
            )
        };
        assert_eq!(ok, 1, "BrotliEncoderCompress failed");
        encoded.truncate(encoded_size);
        encoded
    }
}
