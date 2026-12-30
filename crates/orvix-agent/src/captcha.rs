//! CAPTCHA detection and optional third-party solver integration (CapSolver / 2Captcha).
//!
//! The solver layer is completely opt-in: without an API key session behavior is unchanged.
//! Manual solving is always supported by passing a token directly to `solve_captcha`.

use std::thread;
use std::time::{Duration, Instant};

use orvix_dom::{Document, NodeKind};
use orvix_net::{percent_encode, HttpClient, ProxyConfig, ProxyKind};

use crate::json::{parse_json, stringify, JsonValue};
use crate::session::{AgentError, BrowserSession};

/// CAPTCHA / anti-bot challenge families recognized on a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptchaKind {
    RecaptchaV2,
    RecaptchaV3,
    HCaptcha,
    Turnstile,
    Image,
    CloudflareChallenge,
}

impl CaptchaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CaptchaKind::RecaptchaV2 => "recaptcha_v2",
            CaptchaKind::RecaptchaV3 => "recaptcha_v3",
            CaptchaKind::HCaptcha => "hcaptcha",
            CaptchaKind::Turnstile => "turnstile",
            CaptchaKind::Image => "image",
            CaptchaKind::CloudflareChallenge => "cloudflare_challenge",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "recaptcha" | "recaptcha_v2" | "recaptcha2" | "grecaptcha" | "g_recaptcha" => {
                Some(CaptchaKind::RecaptchaV2)
            }
            "recaptcha_v3" | "recaptcha3" => Some(CaptchaKind::RecaptchaV3),
            "hcaptcha" | "h_captcha" => Some(CaptchaKind::HCaptcha),
            "turnstile" | "cf_turnstile" | "cloudflare_turnstile" => Some(CaptchaKind::Turnstile),
            "image" | "image_captcha" => Some(CaptchaKind::Image),
            "cloudflare" | "cloudflare_challenge" | "cf_challenge" => {
                Some(CaptchaKind::CloudflareChallenge)
            }
            _ => None,
        }
    }
}

/// Runtime solver configuration attached to a `BrowserSession`.
#[derive(Debug, Clone)]
pub struct CaptchaConfig {
    /// `capsolver` (default) or `2captcha`.
    pub provider: String,
    pub api_key: String,
    pub poll_interval_ms: u64,
    pub timeout_ms: u64,
    /// Automatically try to solve when `navigate` lands on a CAPTCHA page.
    pub auto: bool,
}

impl Default for CaptchaConfig {
    fn default() -> Self {
        Self {
            provider: "capsolver".to_string(),
            api_key: String::new(),
            poll_interval_ms: 2000,
            timeout_ms: 60_000,
            auto: false,
        }
    }
}

impl CaptchaConfig {
    pub fn new(provider: impl Into<String>, api_key: impl Into<String>, auto: bool) -> Self {
        let provider = provider.into();
        Self {
            provider: if provider.trim().is_empty() {
                "capsolver".to_string()
            } else {
                provider
            },
            api_key: api_key.into(),
            auto,
            ..Self::default()
        }
    }
}

/// Result of inspecting the current DOM for CAPTCHA widgets / challenge pages.
#[derive(Debug, Clone)]
pub struct CaptchaDetection {
    pub kind: CaptchaKind,
    pub sitekey: Option<String>,
    pub page_url: String,
    pub reason: String,
    pub callback: Option<String>,
}

impl CaptchaDetection {
    pub fn to_json(&self) -> JsonValue {
        JsonValue::object(vec![
            ("kind", JsonValue::string(self.kind.as_str())),
            (
                "sitekey",
                self.sitekey
                    .as_deref()
                    .map(JsonValue::string)
                    .unwrap_or(JsonValue::Null),
            ),
            ("url", JsonValue::string(&self.page_url)),
            ("reason", JsonValue::string(&self.reason)),
            (
                "callback",
                self.callback
                    .as_deref()
                    .map(JsonValue::string)
                    .unwrap_or(JsonValue::Null),
            ),
        ])
    }
}

fn attr_value<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn record_candidate(slot: &mut Option<CaptchaDetection>, candidate: CaptchaDetection) {
    let replace = match slot {
        None => true,
        Some(existing) => existing.sitekey.is_none() && candidate.sitekey.is_some(),
    };
    if replace {
        *slot = Some(candidate);
    }
}

/// Detect a CAPTCHA widget or anti-bot challenge in a parsed document.
pub fn detect_in_document(
    doc: &Document,
    url: &str,
    page_text: &str,
) -> Option<CaptchaDetection> {
    let mut turnstile: Option<CaptchaDetection> = None;
    let mut hcaptcha: Option<CaptchaDetection> = None;
    let mut recaptcha: Option<CaptchaDetection> = None;
    let mut cloudflare: Option<CaptchaDetection> = None;

    let combined_text = format!(
        "{} {}",
        doc.title().to_ascii_lowercase(),
        page_text.to_ascii_lowercase()
    );
    let text_looks_like_cloudflare = combined_text.contains("just a moment...")
        || combined_text.contains("just a moment")
        || combined_text.contains("attention required! | cloudflare")
        || combined_text.contains("checking your browser")
        || combined_text.contains("verify you are human")
        || combined_text.contains("enable javascript and cookies to continue");

    for node in &doc.nodes {
        let NodeKind::Element { tag, attrs, .. } = &node.kind else {
            continue;
        };
        let tag_l = tag.to_ascii_lowercase();
        let class_attr = attr_value(attrs, "class").unwrap_or("");
        let id_attr = attr_value(attrs, "id").unwrap_or("");
        let src_attr = attr_value(attrs, "src").unwrap_or("");
        let class_l = class_attr.to_ascii_lowercase();
        let id_l = id_attr.to_ascii_lowercase();
        let src_l = src_attr.to_ascii_lowercase();
        let has_class = |needle: &str| class_l.split_whitespace().any(|t| t == needle);
        let sitekey = attr_value(attrs, "data-sitekey")
            .or_else(|| attr_value(attrs, "data-site-key"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let callback = attr_value(attrs, "data-callback")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        // Cloudflare Turnstile
        let is_turnstile_widget = has_class("cf-turnstile")
            || tag_l == "cf-turnstile"
            || id_l == "cf-turnstile"
            || id_l.contains("cf-chl-widget");
        let is_turnstile_script = src_l.contains("challenges.cloudflare.com/turnstile")
            || src_l.contains("turnstile/v0");
        if is_turnstile_widget || is_turnstile_script {
            record_candidate(
                &mut turnstile,
                CaptchaDetection {
                    kind: CaptchaKind::Turnstile,
                    sitekey: sitekey.clone(),
                    page_url: url.to_string(),
                    reason: if is_turnstile_widget {
                        "turnstile widget element found".to_string()
                    } else {
                        "turnstile script found".to_string()
                    },
                    callback: callback.clone(),
                },
            );
        }

        // hCaptcha
        let is_hcaptcha_widget = has_class("h-captcha")
            || tag_l == "h-captcha"
            || id_l == "h-captcha";
        let is_hcaptcha_script =
            src_l.contains("hcaptcha.com") || src_l.contains("js.hcaptcha.com");
        if is_hcaptcha_widget || is_hcaptcha_script {
            record_candidate(
                &mut hcaptcha,
                CaptchaDetection {
                    kind: CaptchaKind::HCaptcha,
                    sitekey: sitekey.clone(),
                    page_url: url.to_string(),
                    reason: if is_hcaptcha_widget {
                        "hCaptcha widget element found".to_string()
                    } else {
                        "hCaptcha script found".to_string()
                    },
                    callback: callback.clone(),
                },
            );
        }

        // Google reCAPTCHA (v2 / v3)
        let is_recaptcha_widget = has_class("g-recaptcha")
            || tag_l == "g-recaptcha"
            || id_l == "g-recaptcha"
            || id_l == "recaptcha";
        let is_recaptcha_script = src_l.contains("google.com/recaptcha")
            || src_l.contains("gstatic.com/recaptcha")
            || src_l.contains("recaptcha.net/recaptcha")
            || (src_l.contains("recaptcha") && src_l.contains("api.js"));
        if is_recaptcha_widget || is_recaptcha_script {
            let is_v3 = src_l.contains("render=") || combined_text.contains("grecaptcha.execute");
            record_candidate(
                &mut recaptcha,
                CaptchaDetection {
                    kind: if is_v3 {
                        CaptchaKind::RecaptchaV3
                    } else {
                        CaptchaKind::RecaptchaV2
                    },
                    sitekey: sitekey.clone(),
                    page_url: url.to_string(),
                    reason: if is_recaptcha_widget {
                        "reCAPTCHA widget element found".to_string()
                    } else if is_v3 {
                        "reCAPTCHA v3 script found".to_string()
                    } else {
                        "reCAPTCHA script found".to_string()
                    },
                    callback: callback.clone(),
                },
            );
        }

        // Cloudflare managed challenge / interstitial
        let is_cf_challenge_script = src_l.contains("/cdn-cgi/challenge-platform")
            || src_l.contains("challenges.cloudflare.com/cdn-cgi");
        if is_cf_challenge_script || text_looks_like_cloudflare {
            record_candidate(
                &mut cloudflare,
                CaptchaDetection {
                    kind: CaptchaKind::CloudflareChallenge,
                    sitekey: sitekey.clone(),
                    page_url: url.to_string(),
                    reason: if is_cf_challenge_script {
                        "Cloudflare challenge script found".to_string()
                    } else {
                        "Cloudflare challenge page text found".to_string()
                    },
                    callback: callback.clone(),
                },
            );
        }
    }

    turnstile.or(hcaptcha).or(recaptcha).or(cloudflare)
}

/// Detect a CAPTCHA on the currently loaded session page.
pub fn detect_in_session(session: &BrowserSession) -> Option<CaptchaDetection> {
    let doc = session.doc.as_ref()?;
    let text = session
        .snapshot
        .as_ref()
        .map(|s| s.text.as_str())
        .unwrap_or("");
    detect_in_document(doc, &session.current_url, text)
}

fn json_http_post(
    client: &mut HttpClient,
    url: &str,
    payload: &JsonValue,
) -> Result<JsonValue, AgentError> {
    let body = stringify(payload).into_bytes();
    let headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "application/json".to_string()),
    ];
    let resp = client.fetch("POST", url, &headers, Some(&body))?;
    let text = resp.text();
    parse_json(&text).map_err(|e| {
        let snippet: String = text.chars().take(200).collect();
        AgentError::InvalidInput(format!(
            "captcha provider returned invalid JSON ({}): {}",
            e, snippet
        ))
    })
}

/// Build the CapSolver task object, switching from `*ProxyLess` to proxy-bound task types
/// and forwarding the same proxy used for page navigation when configured.
fn build_capsolver_task(
    det: &CaptchaDetection,
    sitekey: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<JsonValue, AgentError> {
    let proxy_less = proxy.is_none();
    let task_type = match (det.kind, proxy_less) {
        (CaptchaKind::RecaptchaV2, true) => "ReCaptchaV2TaskProxyLess",
        (CaptchaKind::RecaptchaV2, false) => "ReCaptchaV2Task",
        (CaptchaKind::RecaptchaV3, true) => "ReCaptchaV3TaskProxyLess",
        (CaptchaKind::RecaptchaV3, false) => "ReCaptchaV3Task",
        (CaptchaKind::HCaptcha, true) => "HCaptchaTaskProxyLess",
        (CaptchaKind::HCaptcha, false) => "HCaptchaTask",
        (CaptchaKind::Turnstile, true) => "AntiTurnstileTaskProxyLess",
        (CaptchaKind::Turnstile, false) => "AntiTurnstileTask",
        (other, _) => {
            return Err(AgentError::InvalidInput(format!(
                "captcha kind '{}' is not supported by CapSolver; use a supported kind or pass a manual 'token'",
                other.as_str()
            )));
        }
    };
    let mut task_fields: Vec<(&str, JsonValue)> = vec![
        ("type", JsonValue::string(task_type)),
        ("websiteURL", JsonValue::string(&det.page_url)),
        ("websiteKey", JsonValue::string(sitekey)),
    ];
    if det.kind == CaptchaKind::RecaptchaV3 {
        task_fields.push(("pageAction", JsonValue::string("verify")));
    }
    if let Some(p) = proxy {
        task_fields.push((
            "proxyType",
            JsonValue::string(match p.kind {
                ProxyKind::Http => "http",
                ProxyKind::Socks5 => "socks5",
            }),
        ));
        task_fields.push(("proxyAddress", JsonValue::string(&p.host)));
        task_fields.push(("proxyPort", JsonValue::Number(p.port as f64)));
        if let Some(ref user) = p.username {
            task_fields.push(("proxyLogin", JsonValue::string(user)));
        }
        if let Some(ref pass) = p.password {
            task_fields.push(("proxyPassword", JsonValue::string(pass)));
        }
    }
    Ok(JsonValue::object(task_fields))
}

fn solve_capsolver(
    client: &mut HttpClient,
    cfg: &CaptchaConfig,
    det: &CaptchaDetection,
    sitekey: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<String, AgentError> {
    let task_fields = build_capsolver_task(det, sitekey, proxy)?;
    let create_payload = JsonValue::object(vec![
        ("clientKey", JsonValue::string(&cfg.api_key)),
        ("task", task_fields),
    ]);
    let created = json_http_post(client, "https://api.capsolver.com/createTask", &create_payload)?;
    if created.get_i64("errorId").unwrap_or(0) != 0 {
        let msg = created
            .get_str("errorDescription")
            .or_else(|| created.get_str("errorCode"))
            .unwrap_or("unknown error");
        return Err(AgentError::InvalidInput(format!(
            "CapSolver createTask failed: {}",
            msg
        )));
    }
    let task_id = created
        .get_str("taskId")
        .ok_or_else(|| AgentError::InvalidInput("CapSolver createTask missing taskId".into()))?
        .to_string();

    let poll_payload = JsonValue::object(vec![
        ("clientKey", JsonValue::string(&cfg.api_key)),
        ("taskId", JsonValue::string(&task_id)),
    ]);
    let poll_every = cfg.poll_interval_ms.max(250);
    let deadline = Instant::now() + Duration::from_millis(cfg.timeout_ms.max(5_000));
    loop {
        if Instant::now() >= deadline {
            return Err(AgentError::InvalidInput(
                "CapSolver solve timed out before token was ready".into(),
            ));
        }
        thread::sleep(Duration::from_millis(poll_every));
        let res = json_http_post(client, "https://api.capsolver.com/getTaskResult", &poll_payload)?;
        if res.get_i64("errorId").unwrap_or(0) != 0 {
            let msg = res
                .get_str("errorDescription")
                .or_else(|| res.get_str("errorCode"))
                .unwrap_or("unknown error");
            return Err(AgentError::InvalidInput(format!(
                "CapSolver getTaskResult failed: {}",
                msg
            )));
        }
        match res.get_str("status").unwrap_or("") {
            "ready" => {
                let solution = res.get("solution");
                let token = solution.and_then(|s| {
                    s.get_str("gRecaptchaResponse")
                        .or_else(|| s.get_str("token"))
                        .or_else(|| s.get_str("text"))
                });
                return match token {
                    Some(t) if !t.is_empty() => Ok(t.to_string()),
                    _ => Err(AgentError::InvalidInput(
                        "CapSolver returned ready without a token".into(),
                    )),
                };
            }
            "processing" | "" => continue,
            other => {
                return Err(AgentError::InvalidInput(format!(
                    "CapSolver task failed with status '{}'",
                    other
                )));
            }
        }
    }
}

fn build_twocaptcha_fields(
    cfg: &CaptchaConfig,
    det: &CaptchaDetection,
    sitekey: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<Vec<(String, String)>, AgentError> {
    let method = match det.kind {
        CaptchaKind::RecaptchaV2 | CaptchaKind::RecaptchaV3 => "userrecaptcha",
        CaptchaKind::HCaptcha => "hcaptcha",
        CaptchaKind::Turnstile => "turnstile",
        other => {
            return Err(AgentError::InvalidInput(format!(
                "captcha kind '{}' is not supported by 2Captcha; use a supported kind or pass a manual 'token'",
                other.as_str()
            )));
        }
    };
    let mut fields: Vec<(String, String)> = vec![
        ("key".to_string(), cfg.api_key.clone()),
        ("method".to_string(), method.to_string()),
        ("pageurl".to_string(), det.page_url.clone()),
        ("json".to_string(), "1".to_string()),
    ];
    if matches!(det.kind, CaptchaKind::HCaptcha | CaptchaKind::Turnstile) {
        fields.push(("sitekey".to_string(), sitekey.to_string()));
    } else {
        fields.push(("googlekey".to_string(), sitekey.to_string()));
    }
    if det.kind == CaptchaKind::RecaptchaV3 {
        fields.push(("version".to_string(), "v3".to_string()));
        fields.push(("action".to_string(), "verify".to_string()));
    }
    if let Some(p) = proxy {
        fields.push((
            "proxytype".to_string(),
            match p.kind {
                ProxyKind::Http => "HTTP".to_string(),
                ProxyKind::Socks5 => "SOCKS5".to_string(),
            },
        ));
        fields.push(("proxy".to_string(), p.host_port_with_auth()));
        fields.push(("proxyport".to_string(), p.port.to_string()));
    }
    Ok(fields)
}

fn solve_twocaptcha(
    client: &mut HttpClient,
    cfg: &CaptchaConfig,
    det: &CaptchaDetection,
    sitekey: &str,
    proxy: Option<&ProxyConfig>,
) -> Result<String, AgentError> {
    let fields = build_twocaptcha_fields(cfg, det, sitekey, proxy)?;
    let create_resp = client.post_form("https://2captcha.com/in.php", &fields)?;
    let create_text = create_resp.text();
    let created = parse_json(&create_text).map_err(|e| {
        AgentError::InvalidInput(format!("2Captcha returned invalid JSON ({}): {}", e, create_text))
    })?;
    if created.get_i64("status").unwrap_or(0) != 1 {
        let msg = created.get_str("request").unwrap_or("unknown error");
        return Err(AgentError::InvalidInput(format!(
            "2Captcha create failed: {}",
            msg
        )));
    }
    let task_id = created
        .get_str("request")
        .ok_or_else(|| AgentError::InvalidInput("2Captcha missing task id".into()))?
        .to_string();

    let poll_every = cfg.poll_interval_ms.max(250);
    let deadline = Instant::now() + Duration::from_millis(cfg.timeout_ms.max(5_000));
    let result_url = format!(
        "https://2captcha.com/res.php?key={}&action=get&id={}&json=1",
        percent_encode(&cfg.api_key),
        percent_encode(&task_id)
    );
    loop {
        if Instant::now() >= deadline {
            return Err(AgentError::InvalidInput(
                "2Captcha solve timed out before token was ready".into(),
            ));
        }
        thread::sleep(Duration::from_millis(poll_every));
        let resp = client.get(&result_url)?;
        let text = resp.text();
        let val = parse_json(&text).map_err(|e| {
            AgentError::InvalidInput(format!("2Captcha returned invalid JSON ({}): {}", e, text))
        })?;
        if val.get_i64("status").unwrap_or(0) == 1 {
            let token = val.get_str("request").unwrap_or("");
            if token.is_empty() {
                return Err(AgentError::InvalidInput(
                    "2Captcha returned an empty token".into(),
                ));
            }
            return Ok(token.to_string());
        }
        let msg = val.get_str("request").unwrap_or("");
        if msg == "CAPCHA_NOT_READY" || msg == "CAPTCHA_NOT_READY" {
            continue;
        }
        return Err(AgentError::InvalidInput(format!(
            "2Captcha solve failed: {}",
            msg
        )));
    }
}

/// Inject a solved token into the page's hidden response field(s) and invoke callbacks.
pub fn inject_token(
    session: &mut BrowserSession,
    det: &CaptchaDetection,
    token: &str,
) -> Result<(), AgentError> {
    if session.doc.is_none() {
        return Err(AgentError::NoDocument);
    }
    let token_json = stringify(&JsonValue::string(token));
    let kind = det.kind.as_str();
    let callback_json = det
        .callback
        .as_deref()
        .map(|c| stringify(&JsonValue::string(c)))
        .unwrap_or_else(|| "null".to_string());
    let script = format!(
        r#"(function(){{
  var token = {token};
  var kind = "{kind}";
  var names = (kind === 'recaptcha_v2' || kind === 'recaptcha_v3')
    ? ['g-recaptcha-response', 'grecaptcha-response']
    : (kind === 'hcaptcha'
      ? ['h-captcha-response']
      : (kind === 'turnstile'
        ? ['cf-turnstile-response']
        : ['g-recaptcha-response', 'h-captcha-response', 'cf-turnstile-response']));
  var root = document.body || document.documentElement;
  for (var i = 0; i < names.length; i++) {{
    var name = names[i];
    var el = document.querySelector('textarea[name="' + name + '"]')
      || document.querySelector('input[name="' + name + '"]')
      || document.getElementById(name);
    if (!el && root) {{
      el = document.createElement('textarea');
      el.name = name;
      el.id = name;
      el.style.display = 'none';
      el.setAttribute('aria-hidden', 'true');
      root.appendChild(el);
    }}
    if (el) {{
      el.value = token;
      el.setAttribute('value', token);
      try {{ el.innerHTML = token; }} catch (e) {{}}
      try {{
        el.dispatchEvent(new Event('input', {{ bubbles: true }}));
        el.dispatchEvent(new Event('change', {{ bubbles: true }}));
      }} catch (e) {{}}
    }}
  }}
  var cb = {callback};
  if (!cb) {{
    var sel = kind === 'turnstile'
      ? '.cf-turnstile[data-callback]'
      : (kind === 'hcaptcha' ? '.h-captcha[data-callback]' : '.g-recaptcha[data-callback]');
    try {{
      var w = document.querySelector(sel);
      if (w) cb = w.getAttribute('data-callback');
    }} catch (e) {{}}
  }}
  if (cb && typeof window[cb] === 'function') {{
    try {{ window[cb](token); }} catch (e) {{}}
  }}
  try {{
    if (typeof window.___grecaptcha_cfg !== 'undefined' && window.___grecaptcha_cfg && window.___grecaptcha_cfg.clients) {{
      var clients = window.___grecaptcha_cfg.clients;
      for (var key in clients) {{
        var c = clients[key];
        if (c && c.callback && typeof c.callback === 'function') {{
          try {{ c.callback(token); }} catch (e) {{}}
        }}
      }}
    }}
  }} catch (e) {{}}
  return 'injected';
}})()"#,
        token = token_json,
        kind = kind,
        callback = callback_json,
    );
    session.eval_js(&script)?;
    let _ = session.wait_timers(150);
    Ok(())
}

/// Solve (or manually inject a token for) the CAPTCHA on the current session page.
pub fn solve_in_session(
    session: &mut BrowserSession,
    kind_hint: Option<&str>,
    sitekey_hint: Option<&str>,
    token_override: Option<&str>,
) -> Result<JsonValue, AgentError> {
    let started = Instant::now();
    let mut det = detect_in_session(session).ok_or_else(|| {
        AgentError::InvalidInput("no captcha detected on the current page".to_string())
    })?;
    if let Some(kind_raw) = kind_hint.filter(|s| !s.trim().is_empty()) {
        let kind = CaptchaKind::parse(kind_raw).ok_or_else(|| {
            AgentError::InvalidInput(format!(
                "unsupported captcha kind '{}' (expected recaptcha_v2, recaptcha_v3, hcaptcha, turnstile, or cloudflare_challenge)",
                kind_raw
            ))
        })?;
        det.kind = kind;
    }
    if let Some(sk) = sitekey_hint.filter(|s| !s.trim().is_empty()) {
        det.sitekey = Some(sk.trim().to_string());
    }

    let cfg = session.captcha_config().cloned();
    let provider_label;
    let token = if let Some(tok) = token_override.filter(|s| !s.trim().is_empty()) {
        provider_label = "manual".to_string();
        tok.trim().to_string()
    } else {
        let cfg = cfg.ok_or_else(|| {
            AgentError::InvalidInput(
                "captcha solver is not configured; pass --captcha-key (or set CAPSOLVER_API_KEY / ORVIX_CAPTCHA_KEY), or pass a manual 'token'"
                    .to_string(),
            )
        })?;
        if cfg.api_key.trim().is_empty() {
            return Err(AgentError::InvalidInput(
                "captcha solver API key is empty; pass --captcha-key or set CAPSOLVER_API_KEY / ORVIX_CAPTCHA_KEY"
                    .to_string(),
            ));
        }
        let sitekey = det.sitekey.clone().ok_or_else(|| {
            AgentError::InvalidInput(format!(
                "captcha '{}' detected but no sitekey was found; pass 'sitekey' explicitly",
                det.kind.as_str()
            ))
        })?;
        let provider = cfg.provider.trim().to_ascii_lowercase();
        provider_label = if provider.is_empty() {
            "capsolver".to_string()
        } else {
            provider.clone()
        };
        // Solver API calls use a separate client with no site cookies and no site proxy;
        // only the task payload carries the navigation proxy for IP-matched solving.
        let proxy = session.client.proxy().cloned();
        let mut solver_client = HttpClient::new(session.client.policy.clone());
        solver_client.set_proxy(None);
        let token = match provider.as_str() {
            "" | "capsolver" => {
                solve_capsolver(&mut solver_client, &cfg, &det, &sitekey, proxy.as_ref())?
            }
            "2captcha" | "twocaptcha" => {
                solve_twocaptcha(&mut solver_client, &cfg, &det, &sitekey, proxy.as_ref())?
            }
            other => {
                return Err(AgentError::InvalidInput(format!(
                    "unsupported captcha provider '{}' (expected capsolver or 2captcha)",
                    other
                )));
            }
        };
        token
    };

    inject_token(session, &det, &token)?;

    let result = JsonValue::object(vec![
        ("detected", JsonValue::Bool(true)),
        ("kind", JsonValue::string(det.kind.as_str())),
        (
            "sitekey",
            det.sitekey
                .as_deref()
                .map(JsonValue::string)
                .unwrap_or(JsonValue::Null),
        ),
        ("provider", JsonValue::string(provider_label)),
        ("injected", JsonValue::Bool(true)),
        (
            "elapsed_ms",
            JsonValue::Number(started.elapsed().as_millis() as f64),
        ),
        (
            "message",
            JsonValue::string(
                "captcha token injected into the page; submit the form or call wait_timers to continue",
            ),
        ),
    ]);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use orvix_dom::parse_html;

    #[test]
    fn detects_recaptcha_hcaptcha_turnstile_and_cloudflare() {
        let rec = parse_html(
            r#"<html><body><div class="g-recaptcha" data-sitekey="SITE_REC" data-callback="onOk"></div></body></html>"#,
        );
        let det = detect_in_document(&rec, "https://example.org/login", "").unwrap();
        assert_eq!(det.kind, CaptchaKind::RecaptchaV2);
        assert_eq!(det.sitekey.as_deref(), Some("SITE_REC"));
        assert_eq!(det.callback.as_deref(), Some("onOk"));

        let hcap = parse_html(
            r#"<html><body><div class="h-captcha" data-sitekey="SITE_H"></div></body></html>"#,
        );
        let det = detect_in_document(&hcap, "https://example.org/", "").unwrap();
        assert_eq!(det.kind, CaptchaKind::HCaptcha);
        assert_eq!(det.sitekey.as_deref(), Some("SITE_H"));

        let turn = parse_html(
            r#"<html><body><div class="cf-turnstile" data-sitekey="SITE_T"></div></body></html>"#,
        );
        let det = detect_in_document(&turn, "https://example.org/", "").unwrap();
        assert_eq!(det.kind, CaptchaKind::Turnstile);
        assert_eq!(det.sitekey.as_deref(), Some("SITE_T"));

        let v3 = parse_html(
            r#"<html><head><script src="https://www.google.com/recaptcha/api.js?render=KEY3"></script></head><body></body></html>"#,
        );
        let det = detect_in_document(&v3, "https://example.org/", "").unwrap();
        assert_eq!(det.kind, CaptchaKind::RecaptchaV3);

        let cf = parse_html(
            "<html><head><title>Just a moment...</title></head><body><p>Checking your browser</p></body></html>",
        );
        let det = detect_in_document(&cf, "https://example.org/", "Checking your browser").unwrap();
        assert_eq!(det.kind, CaptchaKind::CloudflareChallenge);

        let plain = parse_html("<html><body><h1>Hello</h1></body></html>");
        assert!(detect_in_document(&plain, "https://example.org/", "Hello").is_none());
    }

    #[test]
    fn parses_captcha_kind_aliases() {
        assert_eq!(CaptchaKind::parse("recaptcha-v2"), Some(CaptchaKind::RecaptchaV2));
        assert_eq!(CaptchaKind::parse("hCaptcha"), Some(CaptchaKind::HCaptcha));
        assert_eq!(CaptchaKind::parse("cf-turnstile"), Some(CaptchaKind::Turnstile));
        assert_eq!(CaptchaKind::parse("none"), None);
    }

    fn sample_detection(kind: CaptchaKind) -> CaptchaDetection {
        CaptchaDetection {
            kind,
            sitekey: Some("SITE_KEY".to_string()),
            page_url: "https://example.org/login".to_string(),
            reason: "test".to_string(),
            callback: None,
        }
    }

    #[test]
    fn capsolver_task_uses_proxy_bound_types_and_proxy_fields() {
        let proxy = ProxyConfig::parse("http://user:s3cret@proxy.example:8080").unwrap();
        let task = build_capsolver_task(
            &sample_detection(CaptchaKind::RecaptchaV2),
            "SITE_KEY",
            Some(&proxy),
        )
        .unwrap();
        assert_eq!(task.get_str("type"), Some("ReCaptchaV2Task"));
        assert_eq!(task.get_str("proxyType"), Some("http"));
        assert_eq!(task.get_str("proxyAddress"), Some("proxy.example"));
        assert_eq!(task.get_i64("proxyPort"), Some(8080));
        assert_eq!(task.get_str("proxyLogin"), Some("user"));
        assert_eq!(task.get_str("proxyPassword"), Some("s3cret"));

        let hcap = build_capsolver_task(
            &sample_detection(CaptchaKind::HCaptcha),
            "SITE_KEY",
            Some(&proxy),
        )
        .unwrap();
        assert_eq!(hcap.get_str("type"), Some("HCaptchaTask"));

        let turn = build_capsolver_task(
            &sample_detection(CaptchaKind::Turnstile),
            "SITE_KEY",
            Some(&proxy),
        )
        .unwrap();
        assert_eq!(turn.get_str("type"), Some("AntiTurnstileTask"));

        let proxyless = build_capsolver_task(
            &sample_detection(CaptchaKind::RecaptchaV3),
            "SITE_KEY",
            None,
        )
        .unwrap();
        assert_eq!(proxyless.get_str("type"), Some("ReCaptchaV3TaskProxyLess"));
        assert!(proxyless.get("proxyAddress").is_none());
        assert_eq!(proxyless.get_str("pageAction"), Some("verify"));

        let socks = ProxyConfig::parse("socks5://user:pass@proxy.example:1080").unwrap();
        let task = build_capsolver_task(
            &sample_detection(CaptchaKind::RecaptchaV3),
            "SITE_KEY",
            Some(&socks),
        )
        .unwrap();
        assert_eq!(task.get_str("type"), Some("ReCaptchaV3Task"));
        assert_eq!(task.get_str("proxyType"), Some("socks5"));

        let unsupported = build_capsolver_task(
            &sample_detection(CaptchaKind::Image),
            "SITE_KEY",
            Some(&proxy),
        );
        assert!(unsupported.is_err());
    }

    #[test]
    fn twocaptcha_fields_include_proxy_when_configured() {
        let cfg = CaptchaConfig::new("2captcha", "api-key", false);
        let det = sample_detection(CaptchaKind::HCaptcha);
        let fields = build_twocaptcha_fields(&cfg, &det, "SITE_KEY", None).unwrap();
        let map = |fields: &[(String, String)], key: &str| {
            fields
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        assert_eq!(map(&fields, "key").as_deref(), Some("api-key"));
        assert_eq!(map(&fields, "method").as_deref(), Some("hcaptcha"));
        assert_eq!(map(&fields, "sitekey").as_deref(), Some("SITE_KEY"));
        assert!(map(&fields, "proxy").is_none());

        let proxy = ProxyConfig::parse("socks5://user:pass@proxy.example:1080").unwrap();
        let fields = build_twocaptcha_fields(&cfg, &det, "SITE_KEY", Some(&proxy)).unwrap();
        assert_eq!(map(&fields, "proxy").as_deref(), Some("user:pass@proxy.example:1080"));
        assert_eq!(map(&fields, "proxytype").as_deref(), Some("SOCKS5"));
        assert_eq!(map(&fields, "proxyport").as_deref(), Some("1080"));
    }
}
