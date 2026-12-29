//! Self-updater for `orvix` — zero extra crates, native TLS (`orvix-net`),
//! pure-Rust FIPS 180-4 SHA-256, staging smoke-test, single rolling backup,
//! and rollback memory (`rejectedSha256`).

use std::env;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use orvix_agent::{parse_json, stringify_pretty, JsonValue};
use orvix_net::{HttpClient, PrivacyPolicy};

/// Default static manifest hosted on Cloudflare Pages.
pub const DEFAULT_MANIFEST_URL: &str = "https://orvixweb.pages.dev/releases/latest.json";
/// Environment variable overriding the manifest URL.
pub const UPDATE_URL_ENV: &str = "ORVIX_UPDATE_URL";
/// Environment variable disabling automatic startup update checks.
pub const DISABLE_AUTO_UPDATE_ENV: &str = "ORVIX_DISABLE_AUTO_UPDATE";
/// Environment variable set when re-executing right after a swap (prevents loops).
pub const JUST_UPDATED_ENV: &str = "ORVIX_JUST_UPDATED";
/// Optional override for the `~/.orvix` state/backup directory (used by tests).
pub const STATE_DIR_ENV: &str = "ORVIX_STATE_DIR";

/// Maximum accepted manifest payload size (128 KiB).
pub const MAX_MANIFEST_BYTES: usize = 128 * 1024;
/// Maximum accepted binary payload size (25 MiB — matches Cloudflare Pages limit).
pub const MAX_BINARY_BYTES: usize = 25 * 1024 * 1024;

/// Timeout for background/startup manifest check.
pub const STARTUP_TIMEOUT_SECS: u64 = 5;
/// Timeout for manual `orvix update` manifest check.
pub const MANUAL_TIMEOUT_SECS: u64 = 15;
/// Timeout for downloading a replacement binary.
pub const DOWNLOAD_TIMEOUT_SECS: u64 = 90;

const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Compile-time platform key used to select the matching asset in `latest.json`.
pub fn platform_key() -> &'static str {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", feature = "visual"))]
    {
        return "linux-x86_64-visual";
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(feature = "visual")))]
    {
        return "linux-x86_64";
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        return "windows-x86_64";
    }
    #[cfg(all(target_os = "android", target_arch = "aarch64"))]
    {
        return "android-aarch64";
    }
    #[allow(unreachable_code)]
    "unknown"
}

/// Returns the active manifest URL (`ORVIX_UPDATE_URL` or [`DEFAULT_MANIFEST_URL`]).
pub fn manifest_url() -> String {
    env::var(UPDATE_URL_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_MANIFEST_URL.to_string())
}

fn env_truthy(name: &str) -> bool {
    match env::var(name) {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

/// Validate that an update URL uses HTTPS (allowing loopback HTTP for local testing).
pub fn validate_update_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("update URL must not be empty".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("https://") {
        let host = rest.split(['/', '?', '#']).next().unwrap_or("");
        if host.is_empty() {
            return Err(format!("invalid HTTPS update URL '{}'", trimmed));
        }
        return Ok(());
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let is_loopback = authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority == "localhost"
            || authority.starts_with("localhost:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:");
        if is_loopback {
            return Ok(());
        }
        return Err(format!(
            "refusing insecure HTTP update URL '{}' (HTTPS required)",
            trimmed
        ));
    }
    Err(format!(
        "unsupported update URL scheme in '{}' (HTTPS required)",
        trimmed
    ))
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (zero external crates)
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let off = i * 4;
            w[i] = u32::from_be_bytes([block[off], block[off + 1], block[off + 2], block[off + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = need.min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                Self::compress(&mut self.state, &self.buf);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            Self::compress(&mut self.state, &block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            Self::compress(&mut self.state, &self.buf);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        Self::compress(&mut self.state, &self.buf);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    bytes_to_hex(&h.finalize())
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|e| format!("failed to open '{}': {}", path.display(), e))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read '{}': {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(bytes_to_hex(&h.finalize()))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn normalize_sha256(s: &str) -> Result<String, String> {
    let norm = s.trim().to_ascii_lowercase();
    if norm.len() != 64 || !norm.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid sha256 digest '{}'", s.trim()));
    }
    Ok(norm)
}

// ---------------------------------------------------------------------------
// Manifest & State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetInfo {
    pub url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub version: String,
    pub commit: String,
    pub notes: String,
    pub asset: AssetInfo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub platform: String,
    pub manifest_url: String,
    pub local_sha256: String,
    pub remote_sha256: String,
    pub remote_version: String,
    pub remote_commit: String,
    pub remote_size: Option<u64>,
    pub asset_url: String,
    pub notes: String,
    pub update_available: bool,
    pub rejected: bool,
}

pub fn parse_manifest_for_platform(raw: &str, platform: &str) -> Result<Manifest, String> {
    let root = parse_json(raw).map_err(|e| format!("invalid update manifest JSON: {}", e))?;
    let version = root.get_str("version").unwrap_or("unknown").to_string();
    let commit = root.get_str("commit").unwrap_or("").to_string();
    let notes = root.get_str("notes").unwrap_or("").to_string();
    let assets = root
        .get("assets")
        .ok_or_else(|| "update manifest missing 'assets' object".to_string())?;
    let entry = assets
        .get(platform)
        .ok_or_else(|| format!("update manifest has no asset for platform '{}'", platform))?;
    let url = entry
        .get_str("url")
        .ok_or_else(|| format!("asset '{}' missing 'url'", platform))?
        .to_string();
    validate_update_url(&url)?;
    let sha_raw = entry
        .get_str("sha256")
        .ok_or_else(|| format!("asset '{}' missing 'sha256'", platform))?;
    let sha256 = normalize_sha256(sha_raw)?;
    let size = entry.get_u64("size");
    if let Some(sz) = size {
        if sz == 0 || sz > MAX_BINARY_BYTES as u64 {
            return Err(format!(
                "asset '{}' size {} out of range (1..={})",
                platform, sz, MAX_BINARY_BYTES
            ));
        }
    }
    Ok(Manifest {
        version,
        commit,
        notes,
        asset: AssetInfo { url, sha256, size },
    })
}

fn state_dir() -> Result<PathBuf, String> {
    if let Ok(override_dir) = env::var(STATE_DIR_ENV) {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }
    let home = env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .map_err(|_| "cannot determine home directory (HOME/USERPROFILE unset)".to_string())?;
    Ok(PathBuf::from(home).join(".orvix"))
}

fn state_file_path() -> Result<PathBuf, String> {
    Ok(state_dir()?.join("update-state.json"))
}

fn backup_dir_path() -> Result<PathBuf, String> {
    Ok(state_dir()?.join("backups"))
}

fn backup_binary_path() -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "orvix-prev.exe"
    } else {
        "orvix-prev"
    };
    Ok(backup_dir_path()?.join(name))
}

fn backup_meta_path() -> Result<PathBuf, String> {
    Ok(backup_dir_path()?.join("previous.json"))
}

fn load_rejected_sha256() -> Option<String> {
    let path = state_file_path().ok()?;
    let raw = fs::read_to_string(path).ok()?;
    let json = parse_json(&raw).ok()?;
    json.get_str("rejectedSha256")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() == 64)
}

fn save_rejected_sha256(sha: Option<&str>) -> Result<(), String> {
    let dir = state_dir()?;
    fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create state dir '{}': {}", dir.display(), e))?;
    let val = match sha {
        Some(s) => JsonValue::string(s.to_ascii_lowercase()),
        None => JsonValue::Null,
    };
    let obj = JsonValue::object(vec![("rejectedSha256", val)]);
    let path = dir.join("update-state.json");
    fs::write(&path, stringify_pretty(&obj))
        .map_err(|e| format!("failed to write '{}': {}", path.display(), e))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Networking via native `orvix-net` (zero external `curl` dependency)
// ---------------------------------------------------------------------------

fn fetch_bytes(url: &str, timeout_secs: u64, max_bytes: usize) -> Result<Vec<u8>, String> {
    validate_update_url(url)?;
    let mut policy = PrivacyPolicy::default();
    policy.https_only = true;
    policy.allow_http = false;
    policy.allow_local_http = true;
    policy.block_trackers = false;
    policy.max_response_bytes = max_bytes;
    policy.timeout_secs = timeout_secs;
    let mut client = HttpClient::new(policy);
    let resp = client
        .get(url)
        .map_err(|e| format!("failed to fetch '{}': {}", url, e))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("HTTP {} fetching '{}'", resp.status, url));
    }
    if resp.body.len() > max_bytes {
        return Err(format!(
            "response from '{}' exceeds max size ({} > {} bytes)",
            url,
            resp.body.len(),
            max_bytes
        ));
    }
    Ok(resp.body)
}

// ---------------------------------------------------------------------------
// Cleanup, Staging, Smoke-test, Backup, Atomic Swap & Rollback
// ---------------------------------------------------------------------------

/// Remove any leftover `.exe.old` file created by a prior Windows self-update.
pub fn cleanup_old_binary() {
    #[cfg(windows)]
    {
        if let Ok(exe) = env::current_exe() {
            let mut old_name = exe.as_os_str().to_os_string();
            old_name.push(".old");
            let old_path = PathBuf::from(old_name);
            if old_path.exists() {
                let _ = fs::remove_file(&old_path);
            }
        }
    }
}

fn staging_path_for(target: &Path) -> PathBuf {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    dir.join(format!(".orvix-update-{}.tmp", process::id()))
}

fn write_and_smoke_test(target_exe: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let tmp = staging_path_for(target_exe);
    let write_res = (|| -> Result<(), String> {
        let mut f = File::create(&tmp)
            .map_err(|e| format!("failed to create staging file '{}': {}", tmp.display(), e))?;
        f.write_all(bytes)
            .map_err(|e| format!("failed to write staging file '{}': {}", tmp.display(), e))?;
        f.flush()
            .map_err(|e| format!("failed to flush staging file '{}': {}", tmp.display(), e))?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&tmp) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            if let Err(e) = fs::set_permissions(&tmp, perms) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("failed to chmod staging binary: {}", e));
            }
        }
    }

    // Smoke-test the staged binary with `--version` before touching the installed file.
    let smoke = Command::new(&tmp)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    match smoke {
        Ok(out)
            if out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .to_ascii_lowercase()
                    .contains("orvix") =>
        {
            Ok(tmp)
        }
        Ok(out) => {
            let _ = fs::remove_file(&tmp);
            Err(format!(
                "staged binary failed --version smoke-test (exit {:?}): {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(format!("failed to execute staged binary smoke-test: {}", e))
        }
    }
}

fn save_single_backup(current_exe: &Path, current_sha: &str) -> Result<(), String> {
    let bdir = backup_dir_path()?;
    fs::create_dir_all(&bdir)
        .map_err(|e| format!("failed to create backup dir '{}': {}", bdir.display(), e))?;
    let prev_bin = backup_binary_path()?;
    let tmp_backup = bdir.join(".orvix-prev.tmp");
    let size = fs::copy(current_exe, &tmp_backup)
        .map_err(|e| format!("failed to back up current binary: {}", e))?;
    // Overwrite single rolling backup atomically so storage stays bounded (~1 binary).
    if let Err(e) = fs::rename(&tmp_backup, &prev_bin) {
        let _ = fs::remove_file(&tmp_backup);
        return Err(format!("failed to finalize backup '{}': {}", prev_bin.display(), e));
    }
    let meta = JsonValue::object(vec![
        ("sha256", JsonValue::string(current_sha)),
        ("version", JsonValue::string(CURRENT_VERSION)),
        ("size", JsonValue::Number(size as f64)),
        ("replacedAt", JsonValue::Number(unix_now_secs() as f64)),
    ]);
    let meta_path = backup_meta_path()?;
    fs::write(&meta_path, stringify_pretty(&meta))
        .map_err(|e| format!("failed to write '{}': {}", meta_path.display(), e))
}

fn atomic_swap(staged: &Path, target_exe: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        let mut old_name = target_exe.as_os_str().to_os_string();
        old_name.push(".old");
        let old_path = PathBuf::from(old_name);
        if old_path.exists() {
            let _ = fs::remove_file(&old_path);
        }
        fs::rename(target_exe, &old_path).map_err(|e| {
            let _ = fs::remove_file(staged);
            format!(
                "failed to move current exe '{}' aside: {}",
                target_exe.display(),
                e
            )
        })?;
        if let Err(e) = fs::rename(staged, target_exe) {
            let _ = fs::rename(&old_path, target_exe);
            let _ = fs::remove_file(staged);
            return Err(format!(
                "failed to install new exe '{}': {}",
                target_exe.display(),
                e
            ));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        fs::rename(staged, target_exe).map_err(|e| {
            let _ = fs::remove_file(staged);
            format!(
                "failed to replace '{}' atomically: {}",
                target_exe.display(),
                e
            )
        })
    }
}

fn check_against_exe(exe_path: &Path, url: &str, timeout_secs: u64) -> Result<UpdateCheck, String> {
    let platform = platform_key();
    if platform == "unknown" {
        return Err("auto-update is not supported on this platform/architecture".to_string());
    }
    let local_sha256 = sha256_file(exe_path)?;
    let raw = fetch_bytes(url, timeout_secs, MAX_MANIFEST_BYTES)?;
    let text = String::from_utf8(raw)
        .map_err(|_| "update manifest is not valid UTF-8".to_string())?;
    let manifest = parse_manifest_for_platform(&text, platform)?;
    let rejected_sha = load_rejected_sha256();
    let rejected = rejected_sha.as_deref() == Some(manifest.asset.sha256.as_str());
    let update_available = local_sha256 != manifest.asset.sha256;
    Ok(UpdateCheck {
        platform: platform.to_string(),
        manifest_url: url.to_string(),
        local_sha256,
        remote_sha256: manifest.asset.sha256,
        remote_version: manifest.version,
        remote_commit: manifest.commit,
        remote_size: manifest.asset.size,
        asset_url: manifest.asset.url,
        notes: manifest.notes,
        update_available,
        rejected,
    })
}

fn install_update(check: &UpdateCheck, target_exe: &Path) -> Result<(), String> {
    let bytes = fetch_bytes(&check.asset_url, DOWNLOAD_TIMEOUT_SECS, MAX_BINARY_BYTES)?;
    if let Some(expected_size) = check.remote_size {
        if bytes.len() as u64 != expected_size {
            return Err(format!(
                "downloaded binary size mismatch (got {}, expected {})",
                bytes.len(),
                expected_size
            ));
        }
    }
    let actual_sha = sha256_hex(&bytes);
    if actual_sha != check.remote_sha256 {
        return Err(format!(
            "downloaded binary SHA-256 mismatch (got {}, expected {})",
            actual_sha, check.remote_sha256
        ));
    }
    let staged = write_and_smoke_test(target_exe, &bytes)?;
    save_single_backup(target_exe, &check.local_sha256)?;
    atomic_swap(&staged, target_exe)?;
    // Clear any prior rejection once user installs an update cleanly.
    let _ = save_rejected_sha256(None);
    Ok(())
}

pub fn run_rollback() -> Result<(), String> {
    let prev_bin = backup_binary_path()?;
    if !prev_bin.exists() {
        return Err(format!(
            "no previous backup found at '{}'",
            prev_bin.display()
        ));
    }
    let target_exe =
        env::current_exe().map_err(|e| format!("failed to locate current binary: {}", e))?;
    let current_sha = sha256_file(&target_exe)?;
    let bytes = fs::read(&prev_bin)
        .map_err(|e| format!("failed to read backup '{}': {}", prev_bin.display(), e))?;
    let staged = write_and_smoke_test(&target_exe, &bytes)?;
    save_rejected_sha256(Some(&current_sha))?;
    atomic_swap(&staged, &target_exe)?;
    println!(
        "Rolled back orvix to previous backup ({}). Broken hash {} blocked from auto-update.",
        prev_bin.display(),
        &current_sha[..12]
    );
    Ok(())
}

/// Execute `orvix update`, `orvix update --check`, or `orvix update --rollback`.
pub fn run_update_command(check_only: bool, rollback: bool) -> Result<(), String> {
    if rollback {
        return run_rollback();
    }
    let exe = env::current_exe().map_err(|e| format!("failed to locate current binary: {}", e))?;
    let url = manifest_url();
    let check = check_against_exe(&exe, &url, MANUAL_TIMEOUT_SECS)?;

    if check_only {
        let obj = JsonValue::object(vec![
            ("platform", JsonValue::string(&check.platform)),
            ("manifest_url", JsonValue::string(&check.manifest_url)),
            ("current_version", JsonValue::string(CURRENT_VERSION)),
            ("remote_version", JsonValue::string(&check.remote_version)),
            ("remote_commit", JsonValue::string(&check.remote_commit)),
            ("local_sha256", JsonValue::string(&check.local_sha256)),
            ("remote_sha256", JsonValue::string(&check.remote_sha256)),
            ("update_available", JsonValue::Bool(check.update_available)),
            ("rejected", JsonValue::Bool(check.rejected)),
        ]);
        println!("{}", stringify_pretty(&obj));
        return Ok(());
    }

    if !check.update_available {
        println!(
            "orvix is already up to date ({}, sha256={}).",
            check.platform,
            &check.local_sha256[..12]
        );
        return Ok(());
    }

    eprintln!(
        "Updating orvix ({}) → v{} ({})...",
        check.platform,
        check.remote_version,
        &check.remote_sha256[..12]
    );
    install_update(&check, &exe)?;
    println!(
        "Updated orvix successfully to v{} (sha256={}). Previous binary saved in backup.",
        check.remote_version,
        &check.remote_sha256[..12]
    );
    if !check.notes.is_empty() {
        println!("Notes: {}", check.notes);
    }
    Ok(())
}

/// Automatically check, verify, swap, and re-exec on interactive startup when enabled.
/// Never throws hard errors offline — failures only log a quiet notice to stderr.
pub fn maybe_auto_update_on_startup(no_update_flag: bool) {
    if no_update_flag || env_truthy(DISABLE_AUTO_UPDATE_ENV) || env_truthy(JUST_UPDATED_ENV) {
        return;
    }
    let Ok(exe) = env::current_exe() else {
        return;
    };
    let url = manifest_url();
    let check = match check_against_exe(&exe, &url, STARTUP_TIMEOUT_SECS) {
        Ok(c) => c,
        Err(_) => return,
    };
    if !check.update_available || check.rejected {
        return;
    }
    eprintln!(
        "orvix: new build detected ({} → {}); updating...",
        &check.local_sha256[..12],
        &check.remote_sha256[..12]
    );
    if let Err(e) = install_update(&check, &exe) {
        eprintln!("orvix: auto-update skipped ({})", e);
        return;
    }
    eprintln!("orvix: update complete — restarting...");
    let args: Vec<String> = env::args().skip(1).collect();
    reexec_current(&exe, &args);
}

fn reexec_current(exe: &Path, args: &[String]) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(exe)
            .args(args)
            .env(JUST_UPDATED_ENV, "1")
            .exec();
        eprintln!("orvix: failed to restart after update: {}", err);
    }
    #[cfg(not(unix))]
    {
        match Command::new(exe)
            .args(args)
            .env(JUST_UPDATED_ENV, "1")
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
        {
            Ok(status) => process::exit(status.code().unwrap_or(0)),
            Err(e) => eprintln!("orvix: failed to restart after update: {}", e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // 112-byte multi-block vector.
        assert_eq!(
            sha256_hex(b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn validate_update_url_enforces_https_except_loopback() {
        assert!(validate_update_url("https://orvixweb.pages.dev/releases/latest.json").is_ok());
        assert!(validate_update_url("http://127.0.0.1:8080/latest.json").is_ok());
        assert!(validate_update_url("http://localhost:9000/latest.json").is_ok());
        assert!(validate_update_url("http://[::1]:9000/latest.json").is_ok());
        assert!(validate_update_url("http://example.com/latest.json").is_err());
        assert!(validate_update_url("file:///etc/passwd").is_err());
        assert!(validate_update_url("https://").is_err());
        assert!(validate_update_url("").is_err());
    }

    #[test]
    fn parse_manifest_validates_asset_and_sha256() {
        let valid_sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let raw = format!(
            r#"{{
                "version": "0.2.0",
                "commit": "abc1234",
                "notes": "CSS Arc CoW fix",
                "assets": {{
                    "linux-x86_64": {{
                        "url": "https://orvixweb.pages.dev/releases/orvix-linux-x86_64",
                        "sha256": "{sha}",
                        "size": 3071064
                    }}
                }}
            }}"#,
            sha = valid_sha
        );
        let m = parse_manifest_for_platform(&raw, "linux-x86_64").unwrap();
        assert_eq!(m.version, "0.2.0");
        assert_eq!(m.asset.sha256, valid_sha);
        assert_eq!(m.asset.size, Some(3071064));
        assert!(parse_manifest_for_platform(&raw, "windows-x86_64").is_err());

        let bad_sha = raw.replace(valid_sha, "not-a-sha");
        assert!(parse_manifest_for_platform(&bad_sha, "linux-x86_64").is_err());

        let bad_url = raw.replace("https://orvixweb.pages.dev", "http://evil.example");
        assert!(parse_manifest_for_platform(&bad_url, "linux-x86_64").is_err());
    }

    #[test]
    fn check_against_exe_detects_update_over_loopback_http() {
        let tmp_bin = env::temp_dir().join(format!("orvix_upd_test_{}", process::id()));
        fs::write(&tmp_bin, b"old-binary-content").unwrap();
        let local_sha = sha256_file(&tmp_bin).unwrap();
        let remote_sha = sha256_hex(b"new-binary-content");

        let manifest = format!(
            r#"{{"version":"0.9.0","commit":"deadbeef","notes":"test","assets":{{"{plat}":{{"url":"http://127.0.0.1:9/orvix","sha256":"{sha}","size":18}}}}}}"#,
            plat = platform_key(),
            sha = remote_sha
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = manifest.clone();
        let handle = thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
            }
        });

        let url = format!("http://127.0.0.1:{}/latest.json", addr.port());
        let check = check_against_exe(&tmp_bin, &url, 5).unwrap();
        handle.join().unwrap();
        let _ = fs::remove_file(&tmp_bin);

        assert_eq!(check.local_sha256, local_sha);
        assert_eq!(check.remote_sha256, remote_sha);
        assert_eq!(check.remote_version, "0.9.0");
        assert!(check.update_available);
    }
}
