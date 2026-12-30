use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::client::HttpClient;
use crate::cookies::{CookieJar, SameSite};
use crate::decompress::{decode_content_encoding, test_support, ACCEPT_ENCODING};
use crate::error::NetError;
use crate::privacy::PrivacyPolicy;
use crate::profile::{ResourceKind, RuntimeProfile, COMPAT_USER_AGENT};
use crate::proxy::{ProxyConfig, ProxyKind};
use crate::rate_limit::{parse_retry_after, RateLimiter};
use crate::url::{encode_form, percent_decode, percent_encode, same_site, Url};

fn spawn_mock_server<F>(handler: F) -> (String, thread::JoinHandle<()>)
where
    F: FnOnce(String) -> Vec<u8> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        let req = read_http_request(&mut sock);
        let resp = handler(req);
        let _ = sock.write_all(&resp);
        let _ = sock.flush();
    });
    (base, handle)
}

fn spawn_multi_mock_server<F>(max_conns: usize, handler: F) -> (String, thread::JoinHandle<()>)
where
    F: Fn(usize, String) -> Vec<u8> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        for i in 0..max_conns {
            let Ok((mut sock, _)) = listener.accept() else {
                break;
            };
            let req = read_http_request(&mut sock);
            let resp = handler(i, req);
            let _ = sock.write_all(&resp);
            let _ = sock.flush();
        }
    });
    (base, handle)
}

fn read_http_request(sock: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut content_len = 0usize;
    let mut header_end = None;
    loop {
        let n = match sock.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => break,
        };
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let hdrs = String::from_utf8_lossy(&buf[..pos]);
                for line in hdrs.lines() {
                    if let Some((k, v)) = line.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
            }
        }
        if let Some(end) = header_end {
            if buf.len() >= end + content_len {
                break;
            }
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn url_parsing_ipv4_ipv6_and_join() {
    let u = Url::parse("https://Example.COM:8443/a/b/c?x=1&y=2#sec").unwrap();
    assert_eq!(u.scheme, "https");
    assert_eq!(u.host, "example.com");
    assert_eq!(u.effective_port(), 8443);
    assert_eq!(u.host_header(), "example.com:8443");
    assert_eq!(u.request_target(), "/a/b/c?x=1&y=2");
    assert_eq!(u.origin(), "https://example.com:8443");
    assert_eq!(u.without_fragment(), "https://example.com:8443/a/b/c?x=1&y=2");

    let joined = u.join("../d/./e?z=3").unwrap();
    assert_eq!(joined.to_string(), "https://example.com:8443/a/d/e?z=3");

    let v6 = Url::parse("http://[::1]:8080/test").unwrap();
    assert!(v6.is_ipv6);
    assert!(v6.is_local_host());
    assert_eq!(v6.host_header(), "[::1]:8080");
    assert_eq!(v6.connect_addr(), "[::1]:8080");

    let v4_local = Url::parse("http://127.0.0.1/hello").unwrap();
    assert!(v4_local.is_local_host());

    let userinfo = Url::parse("https://secret:pass@example.org/path").unwrap();
    assert_eq!(userinfo.host, "example.org");
    assert_eq!(userinfo.to_string(), "https://example.org/path");

    assert!(Url::parse("https://[::1/bad").is_err());
    assert!(Url::parse("https://example.com/\r\nInjected: 1").is_err());
}

#[test]
fn same_site_and_encoding_helpers() {
    assert!(same_site("a.example.com", "b.example.com"));
    assert!(!same_site("example.com", "evil.com"));
    assert!(same_site("news.bbc.co.uk", "static.bbc.co.uk"));
    assert!(!same_site("a.co.uk", "b.co.uk"));

    let encoded = encode_form(&[("q".into(), "hello world&x=1".into())]);
    assert_eq!(encoded, "q=hello%20world%26x%3D1");
    assert_eq!(percent_decode(&percent_encode("a b/c?d")), "a b/c?d");
}

#[test]
fn privacy_blocklist_and_hosts_file() {
    let mut policy = PrivacyPolicy::default();
    assert!(policy.is_blocked_domain("google-analytics.com"));
    assert!(policy.is_blocked_domain("ssl.google-analytics.com"));
    assert!(policy.is_blocked_domain("stats.g.doubleclick.net"));
    assert!(policy.is_blocked_domain("connect.facebook.net"));
    assert!(!policy.is_blocked_domain("notgoogle-analytics.com"));
    assert!(!policy.is_blocked_domain("example.org"));

    let tmp_path = std::env::temp_dir().join(format!(
        "orvix_hosts_test_{}",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::write(
        &tmp_path,
        "# comment\n0.0.0.0 tracker.test\n127.0.0.1 localhost\n127.0.0.1 ads.example.net # inline\nbare-domain.test\n",
    )
    .unwrap();
    let added = policy.load_hosts_file(&tmp_path).unwrap();
    let _ = fs::remove_file(&tmp_path);
    assert_eq!(added, 3);
    assert!(policy.is_blocked_domain("tracker.test"));
    assert!(policy.is_blocked_domain("sub.ads.example.net"));
    assert!(policy.is_blocked_domain("bare-domain.test"));
    assert!(!policy.is_blocked_domain("localhost"));
}

#[test]
fn tracking_param_stripping() {
    let policy = PrivacyPolicy::default();
    let url = Url::parse(
        "https://example.org/page?utm_source=news&keep=1&gclid=abc&fbclid=xyz&utm_medium=email&ref_src=tw&msclkid=99&ok=2#frag",
    )
    .unwrap();
    let (clean, removed) = policy.strip_tracking_params(&url);
    assert_eq!(removed, 6);
    assert_eq!(clean.to_string(), "https://example.org/page?keep=1&ok=2#frag");

    let all_tracking = Url::parse("https://example.org/?utm_campaign=x&fbclid=y").unwrap();
    let (clean2, removed2) = policy.strip_tracking_params(&all_tracking);
    assert_eq!(removed2, 2);
    assert_eq!(clean2.to_string(), "https://example.org/");
}

#[test]
fn cookie_jar_attributes_and_third_party_blocking() {
    let jar = CookieJar::new();
    let site = Url::parse("https://example.org/app/home").unwrap();
    let sub = Url::parse("https://sub.example.org/app/settings").unwrap();
    let third = Url::parse("https://tracker.other/pixel").unwrap();
    let http_site = Url::parse("http://example.org/app/home").unwrap();
    let now = 1_700_000_000i64;

    // First-party accepted
    assert!(jar.set_cookie_at(
        "sid=abc123; Path=/app; Secure; HttpOnly; SameSite=Strict",
        &site,
        "example.org",
        true,
        now,
    ));
    // Domain cookie accepted for subdomain
    assert!(jar.set_cookie_at(
        "theme=dark; Domain=.example.org; Path=/; Max-Age=3600",
        &site,
        "example.org",
        true,
        now,
    ));
    // Third-party rejected
    assert!(!jar.set_cookie_at(
        "uid=999; Path=/",
        &third,
        "example.org",
        true,
        now,
    ));
    // Foreign domain spoofing rejected
    assert!(!jar.set_cookie_at(
        "evil=1; Domain=other.com",
        &site,
        "example.org",
        true,
        now,
    ));

    // HTTPS matching (longer path `/app` comes before `/`)
    assert_eq!(
        jar.cookie_header_for_at(&site, "example.org", true, true, now),
        Some("sid=abc123; theme=dark".to_string())
    );
    // HTTP excludes `Secure` cookie
    assert_eq!(
        jar.cookie_header_for_at(&http_site, "example.org", true, true, now),
        Some("theme=dark".to_string())
    );
    // Subdomain gets Domain cookie, not host-only `sid`
    assert_eq!(
        jar.cookie_header_for_at(&sub, "example.org", true, true, now),
        Some("theme=dark".to_string())
    );
    // Third-party request gets no cookies
    assert_eq!(
        jar.cookie_header_for_at(&third, "example.org", false, true, now),
        None
    );
    // SameSite stored correctly
    assert_eq!(jar.cookies()[0].same_site, SameSite::Strict);
    // Expired after Max-Age
    assert_eq!(
        jar.cookie_header_for_at(&site, "example.org", true, true, now + 4000),
        Some("sid=abc123".to_string())
    );
    // Expires HTTP date parsing & Max-Age=0 deletion
    assert!(jar.set_cookie_at(
        "old=1; Expires=Wed, 21 Oct 2015 07:28:00 GMT",
        &site,
        "example.org",
        true,
        now,
    ));
    assert!(jar.set_cookie_at(
        "sid=; Path=/app; Max-Age=0",
        &site,
        "example.org",
        true,
        now,
    ));
    assert_eq!(jar.len(), 0);
}

#[test]
fn mock_get_privacy_headers_and_param_stripping() {
    let (base, handle) = spawn_mock_server(|req| {
        let lower = req.to_ascii_lowercase();
        assert!(req.starts_with("GET /hello?keep=1 HTTP/1.1\r\n"), "req={}", req);
        assert!(lower.contains("dnt: 1\r\n"));
        assert!(lower.contains("sec-gpc: 1\r\n"));
        assert!(lower.contains("accept-encoding: gzip, deflate, br\r\n"));
        assert!(lower.contains("user-agent: orvix/"));
        assert!(!lower.contains("utm_source"));
        assert!(!lower.contains("gclid"));
        b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: 13\r\n\r\n<h1>Hi!</h1>\n".to_vec()
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let resp = client
        .get(&format!("{}/hello?utm_source=x&keep=1&gclid=y", base))
        .unwrap();
    handle.join().unwrap();
    assert_eq!(resp.status, 200);
    assert_eq!(resp.text(), "<h1>Hi!</h1>\n");
    assert_eq!(resp.content_type, "text/html; charset=utf-8");
    assert_eq!(client.stats.stripped_params, 2);
}

#[test]
fn mock_post_form_and_cookies() {
    let (base, handle) = spawn_multi_mock_server(2, |i, req| {
        if i == 0 {
            assert!(req.starts_with("POST /login HTTP/1.1\r\n"));
            assert!(req.to_ascii_lowercase().contains("content-type: application/x-www-form-urlencoded"));
            assert!(req.ends_with("user=alice&msg=hello%20world"));
            b"HTTP/1.1 200 OK\r\nSet-Cookie: sess=tok42; Path=/; HttpOnly\r\nContent-Length: 2\r\n\r\nok".to_vec()
        } else {
            assert!(req.to_ascii_lowercase().contains("cookie: sess=tok42\r\n"), "req={}", req);
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nauth".to_vec()
        }
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let r1 = client
        .post_form(
            &format!("{}/login", base),
            &[("user".into(), "alice".into()), ("msg".into(), "hello world".into())],
        )
        .unwrap();
    assert_eq!(r1.text(), "ok");
    let r2 = client.get(&format!("{}/dashboard", base)).unwrap();
    assert_eq!(r2.text(), "auth");
    handle.join().unwrap();
}

#[test]
fn mock_chunked_and_eof_bodies() {
    let (base, handle) = spawn_multi_mock_server(2, |i, _| {
        if i == 0 {
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/plain\r\n\r\n5;ext=1\r\nHello\r\n7\r\n World!\r\n0\r\nX-Trailer: ok\r\n\r\n".to_vec()
        } else {
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\neof-body".to_vec()
        }
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let r1 = client.get(&format!("{}/chunked", base)).unwrap();
    assert_eq!(r1.text(), "Hello World!");
    let r2 = client.get(&format!("{}/eof", base)).unwrap();
    assert_eq!(r2.text(), "eof-body");
    handle.join().unwrap();
}

#[test]
fn mock_redirects_post_to_get_and_tracker_blocking() {
    let (base, handle) = spawn_multi_mock_server(2, |i, req| {
        if i == 0 {
            assert!(req.starts_with("POST /submit HTTP/1.1\r\n"));
            b"HTTP/1.1 302 Found\r\nLocation: /done\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else {
            assert!(req.starts_with("GET /done HTTP/1.1\r\n"));
            assert!(req.to_ascii_lowercase().contains("referer:"));
            b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ndone".to_vec()
        }
    });
    let mut client = HttpClient::new(PrivacyPolicy::default());
    let r = client
        .post_form(&format!("{}/submit", base), &[("a".into(), "1".into())])
        .unwrap();
    assert_eq!(r.text(), "done");
    assert!(r.url.ends_with("/done"));
    handle.join().unwrap();

    // Redirect to tracker must be blocked before any DNS/TCP connection.
    let (base2, handle2) = spawn_mock_server(|_| {
        b"HTTP/1.1 302 Found\r\nLocation: https://google-analytics.com/collect\r\nContent-Length: 0\r\n\r\n".to_vec()
    });
    let err = client.get(&format!("{}/redir", base2)).unwrap_err();
    handle2.join().unwrap();
    assert!(matches!(err, NetError::Blocked(_)), "got {:?}", err);
    assert_eq!(client.stats.blocked_requests, 1);
}

#[test]
fn cross_origin_referer_suppression() {
    let (base_a, handle_a) = spawn_mock_server(|_| {
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\na".to_vec()
    });
    let (base_b, handle_b) = spawn_mock_server(|req| {
        // Different port = different origin -> Referer MUST be suppressed.
        assert!(
            !req.to_ascii_lowercase().contains("\r\nreferer:"),
            "cross-origin Referer leaked: {}",
            req
        );
        b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nb".to_vec()
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let _ = client.get(&format!("{}/page-a", base_a)).unwrap();
    handle_a.join().unwrap();
    let _ = client
        .fetch_subresource(&format!("{}/style.css", base_b), Some(&format!("{}/page-a", base_a)))
        .unwrap();
    handle_b.join().unwrap();
}

#[test]
fn response_size_cap_enforced() {
    let (base, handle) = spawn_mock_server(|_| {
        let body = vec![b'x'; 2048];
        let mut resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())
            .into_bytes();
        resp.extend_from_slice(&body);
        resp
    });
    let mut policy = PrivacyPolicy::default();
    policy.max_response_bytes = 512;
    let mut client = HttpClient::new(policy);
    let err = client.get(&format!("{}/big", base)).unwrap_err();
    handle.join().unwrap();
    assert!(matches!(err, NetError::ResponseTooLarge(512)), "got {:?}", err);
}

#[test]
fn https_only_blocks_non_local_http() {
    let mut client = HttpClient::new(PrivacyPolicy::default());
    let err = client.get("http://example.com/").unwrap_err();
    assert!(matches!(err, NetError::DisallowedScheme(_)), "got {:?}", err);
}

#[test]
fn file_and_data_urls() {
    let tmp_path = std::env::temp_dir().join(format!(
        "orvix_file_test_{}.html",
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::write(&tmp_path, "<p>Local File</p>").unwrap();

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let r = client.get(&format!("file://{}", tmp_path.display())).unwrap();
    let _ = fs::remove_file(&tmp_path);
    assert_eq!(r.status, 200);
    assert_eq!(r.text(), "<p>Local File</p>");
    assert!(r.content_type.starts_with("text/html"));

    assert!(client.get("file:///nonexistent/orvix_missing.html").is_err());

    let win_drive = Url::parse(r"file://D:\a\webengine\calculator.html").unwrap();
    assert_eq!(win_drive.scheme, "file");
    assert_eq!(win_drive.path, "D:/a/webengine/calculator.html");
    let win_verbatim = Url::parse(r"file://\\?\D:\a\webengine\calculator.html").unwrap();
    assert_eq!(win_verbatim.scheme, "file");
    assert_eq!(win_verbatim.path, "D:/a/webengine/calculator.html");
    assert!(win_verbatim.query.is_none());

    let d1 = client.get("data:text/html,%3Ch1%3EHello%3C%2Fh1%3E").unwrap();
    assert_eq!(d1.text(), "<h1>Hello</h1>");
    assert_eq!(d1.content_type, "text/html");

    let d2 = client
        .get("data:text/plain;charset=utf-8;base64,T3J2aXg=")
        .unwrap();
    assert_eq!(d2.text(), "Orvix");
    assert_eq!(d2.content_type, "text/plain;charset=utf-8");

    assert!(client.get("data:text/plain;base64,%%%invalid%%%").is_err());
}

#[test]
fn conditional_get_sends_validators_and_returns_304() {
    let (base, handle) = spawn_multi_mock_server(2, |i, req| {
        if i == 0 {
            b"HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nLast-Modified: Mon, 01 Jan 2024 00:00:00 GMT\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec()
        } else {
            let lower = req.to_ascii_lowercase();
            assert!(lower.contains("if-none-match: \"v1\""), "missing If-None-Match: {req}");
            assert!(
                lower.contains("if-modified-since: mon, 01 jan 2024 00:00:00 gmt"),
                "missing If-Modified-Since: {req}"
            );
            b"HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n".to_vec()
        }
    });
    let mut client = HttpClient::new(PrivacyPolicy::default());
    let first = client.get_conditional(&format!("{}/page", base), None, None).unwrap();
    assert_eq!(first.status, 200);
    assert_eq!(first.text(), "hello");

    let second = client
        .get_conditional(
            &format!("{}/page", base),
            Some("\"v1\""),
            Some("Mon, 01 Jan 2024 00:00:00 GMT"),
        )
        .unwrap();
    handle.join().unwrap();
    assert_eq!(second.status, 304);
    assert!(second.body.is_empty());
}

#[test]
fn mock_too_many_redirects_and_no_referrer_policy() {
    let (base, handle) = spawn_multi_mock_server(3, |_, _| {
        b"HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n".to_vec()
    });
    let mut policy = PrivacyPolicy::default();
    policy.max_redirects = 2;
    let mut client = HttpClient::new(policy);
    let err = client.get(&format!("{}/loop", base)).unwrap_err();
    handle.join().unwrap();
    assert!(matches!(err, NetError::TooManyRedirects(2)), "got {:?}", err);

    let (base2, handle2) = spawn_multi_mock_server(2, |i, req| {
        if i == 0 {
            b"HTTP/1.1 302 Found\r\nReferrer-Policy: no-referrer\r\nLocation: /target\r\nContent-Length: 0\r\n\r\n".to_vec()
        } else {
            assert!(!req.to_ascii_lowercase().contains("\r\nreferer:"), "referer leaked: {}", req);
            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec()
        }
    });
    let mut client2 = HttpClient::new(PrivacyPolicy::default());
    let resp = client2.get(&format!("{}/start", base2)).unwrap();
    handle2.join().unwrap();
    assert_eq!(resp.text(), "ok");
}

fn http_response(headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut resp = b"HTTP/1.1 200 OK\r\n".to_vec();
    for (k, v) in headers {
        resp.extend_from_slice(format!("{}: {}\r\n", k, v).as_bytes());
    }
    resp.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    resp.extend_from_slice(body);
    resp
}

#[test]
fn gzip_deflate_and_brotli_responses_are_decoded() {
    let plain = b"<html><body><h1>Compressed Hello</h1></body></html>";
    let gzip_body = test_support::gzip_compress(plain);
    let deflate_body = test_support::zlib_compress_wrapped(plain);
    let raw_deflate_body = test_support::raw_deflate_compress(plain);
    let brotli_body = test_support::brotli_compress(plain);

    assert_eq!(
        decode_content_encoding("gzip", &gzip_body, 1024 * 1024).unwrap(),
        plain
    );
    assert_eq!(
        decode_content_encoding("deflate", &deflate_body, 1024 * 1024).unwrap(),
        plain
    );
    assert_eq!(
        decode_content_encoding("deflate", &raw_deflate_body, 1024 * 1024).unwrap(),
        plain
    );
    assert_eq!(
        decode_content_encoding("br", &brotli_body, 1024 * 1024).unwrap(),
        plain
    );

    let (base, handle) = spawn_multi_mock_server(3, {
        let gzip_body = gzip_body.clone();
        let deflate_body = deflate_body.clone();
        let brotli_body = brotli_body.clone();
        move |i, req| {
            let lower = req.to_ascii_lowercase();
            assert!(
                lower.contains(&format!("accept-encoding: {}\r\n", ACCEPT_ENCODING)),
                "req={}",
                req
            );
            match i {
                0 => http_response(
                    &[
                        ("Content-Type", "text/html; charset=utf-8"),
                        ("Content-Encoding", "gzip"),
                    ],
                    &gzip_body,
                ),
                1 => http_response(
                    &[
                        ("Content-Type", "text/html; charset=utf-8"),
                        ("Content-Encoding", "deflate"),
                    ],
                    &deflate_body,
                ),
                _ => http_response(
                    &[
                        ("Content-Type", "text/html; charset=utf-8"),
                        ("Content-Encoding", "br"),
                    ],
                    &brotli_body,
                ),
            }
        }
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let gzip_resp = client.get(&format!("{}/gzip", base)).unwrap();
    let deflate_resp = client.get(&format!("{}/deflate", base)).unwrap();
    let brotli_resp = client.get(&format!("{}/br", base)).unwrap();
    handle.join().unwrap();
    assert_eq!(gzip_resp.text(), String::from_utf8_lossy(plain));
    assert_eq!(deflate_resp.text(), String::from_utf8_lossy(plain));
    assert_eq!(brotli_resp.text(), String::from_utf8_lossy(plain));
}

#[test]
fn head_response_with_content_encoding_keeps_headers_and_empty_body() {
    let (base, handle) = spawn_mock_server(|req| {
        assert!(req.starts_with("HEAD "), "expected HEAD request, got {req}");
        b"HTTP/1.1 200 OK\r\nDate: Mon, 28 Dec 2026 06:34:04 GMT\r\nContent-Type: text/html\r\nContent-Encoding: br\r\nContent-Length: 123\r\nConnection: close\r\n\r\n".to_vec()
    });
    let mut policy = PrivacyPolicy::default();
    policy.allow_local_http = true;
    policy.https_only = false;
    let mut client = HttpClient::new(policy);
    let resp = client
        .fetch("HEAD", &format!("{}/clock", base), &[], None)
        .expect("HEAD with Content-Encoding should succeed");
    handle.join().unwrap();
    assert_eq!(resp.status, 200);
    assert!(resp.body.is_empty());
    assert_eq!(resp.header("date"), Some("Mon, 28 Dec 2026 06:34:04 GMT"));
}

#[test]
fn gzip_bomb_is_capped_by_max_bytes() {
    let huge = vec![b'A'; 64 * 1024];
    let compressed = test_support::gzip_compress(&huge);
    assert!(compressed.len() < 1024, "gzip bomb fixture should be small");

    let (base, handle) = spawn_mock_server({
        let compressed = compressed.clone();
        move |_| {
            http_response(
                &[
                    ("Content-Type", "text/plain"),
                    ("Content-Encoding", "gzip"),
                ],
                &compressed,
            )
        }
    });
    let mut policy = PrivacyPolicy::default();
    policy.max_response_bytes = 1024;
    let mut client = HttpClient::new(policy);
    let err = client.get(&format!("{}/bomb", base)).unwrap_err();
    handle.join().unwrap();
    assert!(
        matches!(err, NetError::ResponseTooLarge(1024)),
        "got {:?}",
        err
    );
}

#[test]
fn non_utf8_pages_decode_from_header_meta_and_windows_1252() {
    let latin1_body = b"<html><body>caf\xe9 latin1</body></html>";
    let cp1252_body = b"<html><body>\x93quoted\x94 windows</body></html>";
    let meta_body = b"<html><head><meta charset=\"iso-8859-1\"></head><body>caf\xe9 meta</body></html>";

    let (base, handle) = spawn_multi_mock_server(3, move |i, _| match i {
        0 => http_response(
            &[("Content-Type", "text/html; charset=iso-8859-1")],
            latin1_body,
        ),
        1 => http_response(
            &[("Content-Type", "text/html; charset=windows-1252")],
            cp1252_body,
        ),
        _ => http_response(&[("Content-Type", "text/html")], meta_body),
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let latin1 = client.get(&format!("{}/latin1", base)).unwrap();
    let cp1252 = client.get(&format!("{}/cp1252", base)).unwrap();
    let meta = client.get(&format!("{}/meta", base)).unwrap();
    handle.join().unwrap();

    assert!(latin1.text().contains("café latin1"), "got {}", latin1.text());
    assert!(
        cp1252.text().contains('\u{201C}') && cp1252.text().contains("quoted"),
        "got {}",
        cp1252.text()
    );
    assert!(meta.text().contains("café meta"), "got {}", meta.text());
}

#[test]
fn privacy_and_compat_profiles_set_network_policy() {
    let privacy = PrivacyPolicy::for_profile(RuntimeProfile::Privacy);
    assert!(privacy.https_only);
    assert!(!privacy.allow_http);
    assert!(privacy.block_trackers);
    assert!(privacy.strip_tracking_params);
    assert!(privacy.send_dnt_gpc);
    assert!(privacy.user_agent.contains("Minimal Privacy Browser"));

    let compat = PrivacyPolicy::for_profile(RuntimeProfile::Compat);
    assert!(!compat.https_only);
    assert!(compat.allow_http);
    assert!(!compat.block_trackers);
    assert!(!compat.strip_tracking_params);
    assert!(!compat.send_dnt_gpc);
    assert_eq!(compat.user_agent, COMPAT_USER_AGENT);
    assert!(!compat.is_blocked_domain("google-analytics.com"));

    let (base, handle) = spawn_mock_server(|req| {
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("user-agent: mozilla/5.0"), "req={}", req);
        assert!(lower.contains("accept-language: en-us,en;q=0.9\r\n"), "req={}", req);
        assert!(lower.contains("sec-ch-ua:"), "req={}", req);
        assert!(lower.contains("sec-fetch-mode: navigate\r\n"), "req={}", req);
        assert!(lower.contains("sec-fetch-dest: document\r\n"), "req={}", req);
        assert!(lower.contains("upgrade-insecure-requests: 1\r\n"), "req={}", req);
        assert!(!lower.contains("dnt: 1\r\n"), "compat must not send DNT: {}", req);
        assert!(
            lower.contains("accept-encoding: gzip, deflate, br\r\n"),
            "req={}",
            req
        );
        assert!(req.starts_with("GET /hello?utm_source=keep HTTP/1.1\r\n"), "req={}", req);
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok".to_vec()
    });
    let mut client = HttpClient::new(compat);
    let resp = client
        .get(&format!("{}/hello?utm_source=keep", base))
        .unwrap();
    handle.join().unwrap();
    assert_eq!(resp.text(), "ok");
    assert_eq!(client.stats.stripped_params, 0);
}

#[test]
fn http11_keep_alive_reuses_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().unwrap();
    let base = format!("http://127.0.0.1:{}", addr.port());
    let handle = thread::spawn(move || {
        let (mut sock, _) = listener.accept().expect("accept");
        for i in 0..2 {
            let req = read_http_request(&mut sock);
            assert!(
                req.to_ascii_lowercase().contains("connection: keep-alive"),
                "req={}",
                req
            );
            let body = format!("n={i}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).unwrap();
            sock.flush().unwrap();
        }
    });

    let mut policy = PrivacyPolicy::default();
    policy.allow_http = true;
    policy.https_only = false;
    policy.allow_local_http = true;
    let mut client = HttpClient::new(policy);
    let r1 = client.get(&format!("{}/a", base)).unwrap();
    let r2 = client.get(&format!("{}/b", base)).unwrap();
    handle.join().unwrap();
    assert_eq!(r1.text(), "n=0");
    assert_eq!(r2.text(), "n=1");
    assert_eq!(
        client.connections_opened, 1,
        "keep-alive should reuse the first TCP connection"
    );
}

#[test]
fn http_redirect_to_file_or_data_is_rejected() {
    let (base_file, h_file) = spawn_mock_server(|_| {
        b"HTTP/1.1 302 Found\r\nLocation: file:///etc/passwd\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    });
    let mut client = HttpClient::new(PrivacyPolicy::default());
    let err = client.get(&base_file).unwrap_err();
    h_file.join().unwrap();
    assert!(
        matches!(err, NetError::DisallowedScheme(_)),
        "expected DisallowedScheme for file:// redirect, got {err:?}"
    );

    let (base_data, h_data) = spawn_mock_server(|_| {
        b"HTTP/1.1 302 Found\r\nLocation: data:text/html,hi\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            .to_vec()
    });
    let err = client.get(&base_data).unwrap_err();
    h_data.join().unwrap();
    assert!(
        matches!(err, NetError::DisallowedScheme(_)),
        "expected DisallowedScheme for data: redirect, got {err:?}"
    );
}

#[test]
fn cross_origin_redirect_strips_auth_and_cookie_headers() {
    let (base_b, h_b) = spawn_mock_server(|req| {
        let lower = req.to_ascii_lowercase();
        let body = if lower.contains("authorization:")
            || lower.contains("proxy-authorization:")
            || lower.contains("\r\ncookie:")
        {
            "LEAKED"
        } else {
            "CLEAN"
        };
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .into_bytes()
    });
    let base_b_clone = base_b.clone();
    let (base_a, h_a) = spawn_mock_server(move |_| {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {base_b_clone}/dest\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    let resp = client
        .fetch(
            "GET",
            &format!("{base_a}/start"),
            &[
                ("Authorization".to_string(), "Bearer secret".to_string()),
                ("Proxy-Authorization".to_string(), "Basic abc".to_string()),
                ("Cookie".to_string(), "sid=xyz".to_string()),
            ],
            None,
        )
        .unwrap();
    h_a.join().unwrap();
    h_b.join().unwrap();
    assert_eq!(resp.text(), "CLEAN");
}

#[test]
fn http11_keep_alive_pool_reuses_multiple_hosts() {
    let listener_a = TcpListener::bind("127.0.0.1:0").expect("bind a");
    let base_a = format!("http://127.0.0.1:{}", listener_a.local_addr().unwrap().port());
    let h_a = thread::spawn(move || {
        let (mut sock, _) = listener_a.accept().expect("accept a");
        for i in 0..2 {
            let _req = read_http_request(&mut sock);
            let body = format!("a={i}");
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).unwrap();
            sock.flush().unwrap();
        }
    });
    let (base_b, h_b) = spawn_multi_mock_server(1, |_, _| {
        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\nConnection: keep-alive\r\n\r\nb=0"
            .to_vec()
    });

    let mut client = HttpClient::new(PrivacyPolicy::default());
    assert_eq!(client.get(&format!("{base_a}/1")).unwrap().text(), "a=0");
    assert_eq!(client.get(&format!("{base_b}/1")).unwrap().text(), "b=0");
    assert_eq!(client.get(&format!("{base_a}/2")).unwrap().text(), "a=1");
    h_a.join().unwrap();
    h_b.join().unwrap();
    assert_eq!(
        client.connections_opened, 2,
        "interleaved A->B->A requests should reuse A's pooled connection"
    );
}

#[test]
fn cookie_jar_save_and_load_roundtrip() {
    let path = format!(
        "/tmp/orvix_net_cookies_{}_{}.txt",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let site = Url::parse("https://example.org/app").unwrap();
    let jar = CookieJar::new();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(jar.set_cookie_at(
        "sid=abc123; Path=/; HttpOnly; Secure; SameSite=Lax",
        &site,
        "example.org",
        true,
        now,
    ));
    assert!(jar.set_cookie_at(
        "theme=dark; Domain=.example.org; Path=/; Max-Age=3600; SameSite=Strict",
        &site,
        "example.org",
        true,
        now,
    ));
    assert_eq!(jar.save_file(&path).unwrap(), 2);

    let loaded = CookieJar::new();
    assert_eq!(loaded.load_file(&path).unwrap(), 2);
    let header = loaded
        .cookie_header_for_at(&site, "example.org", true, true, now)
        .unwrap();
    assert!(header.contains("sid=abc123"), "header={}", header);
    assert!(header.contains("theme=dark"), "header={}", header);
    let cookies = loaded.cookies();
    let sid = cookies.iter().find(|c| c.name == "sid").unwrap();
    assert!(sid.http_only && sid.secure && sid.host_only);
    let theme = cookies.iter().find(|c| c.name == "theme").unwrap();
    assert!(!theme.host_only && theme.domain == "example.org");
    assert_eq!(theme.same_site, SameSite::Strict);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "cookie file must be owner-only");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn proxy_config_parsing_and_redaction() {
    let p = ProxyConfig::parse("http://user:p%40ss@example.com:8080").unwrap();
    assert_eq!(p.kind, ProxyKind::Http);
    assert_eq!(p.host, "example.com");
    assert_eq!(p.port, 8080);
    assert_eq!(p.username.as_deref(), Some("user"));
    assert_eq!(p.password.as_deref(), Some("p@ss"));
    assert_eq!(p.to_string(), "http://example.com:8080");
    assert!(p.proxy_url_with_auth().starts_with("http://user:p%40ss@"));
    assert_eq!(p.host_port_with_auth(), "user:p@ss@example.com:8080");

    let s = ProxyConfig::parse("socks5h://[::1]").unwrap();
    assert_eq!(s.kind, ProxyKind::Socks5);
    assert_eq!(s.host, "::1");
    assert_eq!(s.port, 1080);
    assert_eq!(s.host_port(), "[::1]:1080");

    assert!(ProxyConfig::parse("https://proxy.example:443").is_err());
    assert!(ProxyConfig::parse("ftp://proxy.example:21").is_err());
    assert!(ProxyConfig::parse("http://proxy.example:0").is_err());
    assert!(ProxyConfig::parse("http://").is_err());
}

#[test]
fn resource_specific_subresource_headers() {
    let (base, handle) = spawn_multi_mock_server(4, |i, req| {
        let lower = req.to_ascii_lowercase();
        match i {
            0 => {
                assert!(req.starts_with("GET /style.css HTTP/1.1\r\n"), "req={req}");
                assert!(lower.contains("accept: text/css,*/*;q=0.1\r\n"), "req={req}");
                assert!(lower.contains("sec-fetch-dest: style\r\n"), "req={req}");
                assert!(lower.contains("sec-fetch-mode: no-cors\r\n"), "req={req}");
                assert!(lower.contains("sec-fetch-site: same-origin\r\n"), "req={req}");
                assert!(!lower.contains("upgrade-insecure-requests"), "req={req}");
            }
            1 => {
                assert!(req.starts_with("GET /app.js HTTP/1.1\r\n"), "req={req}");
                assert!(lower.contains("accept: */*\r\n"), "req={req}");
                assert!(lower.contains("sec-fetch-dest: script\r\n"), "req={req}");
            }
            2 => {
                assert!(req.starts_with("GET /pic.png HTTP/1.1\r\n"), "req={req}");
                assert!(lower.contains("accept: image/avif,image/webp"), "req={req}");
                assert!(lower.contains("sec-fetch-dest: image\r\n"), "req={req}");
            }
            _ => {
                assert!(req.starts_with("GET /doc HTTP/1.1\r\n"), "req={req}");
                assert!(lower.contains("accept: text/html,application/xhtml+xml"), "req={req}");
                assert!(lower.contains("sec-fetch-mode: navigate\r\n"), "req={req}");
                assert!(lower.contains("sec-fetch-dest: document\r\n"), "req={req}");
                assert!(lower.contains("upgrade-insecure-requests: 1\r\n"), "req={req}");
            }
        }
        http_response(
            &[("Content-Type", "text/plain"), ("Connection", "close")],
            b"ok",
        )
    });
    let mut policy = PrivacyPolicy::for_profile(RuntimeProfile::Compat);
    policy.https_only = false;
    policy.allow_http = true;
    let mut client = HttpClient::new(policy);
    let page = format!("{base}/page");
    client
        .fetch_subresource_kind(&format!("{base}/style.css"), Some(&page), ResourceKind::Style)
        .unwrap();
    client
        .fetch_subresource_kind(&format!("{base}/app.js"), Some(&page), ResourceKind::Script)
        .unwrap();
    client
        .fetch_subresource_kind(&format!("{base}/pic.png"), Some(&page), ResourceKind::Image)
        .unwrap();
    client.get(&format!("{base}/doc")).unwrap();
    handle.join().unwrap();
}

#[test]
fn rate_limiter_spacing_retry_after_and_backoff() {
    let limiter = RateLimiter::new(60);
    let start = Instant::now();
    limiter.acquire("example.com");
    let other = Instant::now();
    limiter.acquire("other.example");
    assert!(
        other.duration_since(start) < Duration::from_millis(40),
        "different host must not wait"
    );
    limiter.acquire("example.com");
    let elapsed = start.elapsed();
    assert!(
        elapsed >= Duration::from_millis(50),
        "same host should be spaced ~60ms, elapsed={elapsed:?}"
    );

    assert_eq!(parse_retry_after("2"), Some(Duration::from_secs(2)));
    assert_eq!(parse_retry_after("0"), Some(Duration::from_secs(0)));
    assert_eq!(
        parse_retry_after("Wed, 21 Oct 2015 07:28:00 GMT"),
        Some(Duration::ZERO)
    );
    assert_eq!(parse_retry_after("garbage"), None);

    let penalized = RateLimiter::new(0);
    penalized.observe_response("host.test", 429, Some("1"));
    let wait = penalized.wait_duration("host.test");
    assert!(
        wait > Duration::from_millis(850) && wait <= Duration::from_secs(1),
        "Retry-After: 1 should block for ~1s, got {wait:?}"
    );
    // A successful response resets backoff level but does not shorten an active penalty.
    penalized.observe_response("host.test", 200, None);
    assert!(penalized.wait_duration("host.test") > Duration::from_millis(500));

    let adaptive = RateLimiter::new(0);
    adaptive.observe_response("busy.test", 503, None);
    let first = adaptive.wait_duration("busy.test");
    assert!(first > Duration::from_millis(300), "got {first:?}");
}

#[test]
fn cookie_jar_clones_share_synchronized_store() {
    let jar = CookieJar::new();
    let mut handles = Vec::new();
    for t in 0..4 {
        let clone = jar.clone();
        handles.push(thread::spawn(move || {
            let host = format!("t{}.example.com", t);
            let url = Url::parse(&format!("https://{}/", host)).unwrap();
            for i in 0..50 {
                clone.set_cookie_at(
                    &format!("k{}={}", i, t),
                    &url,
                    &host,
                    true,
                    1_700_000_000,
                );
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(jar.len(), 200);
    let url = Url::parse("https://t2.example.com/").unwrap();
    let header = jar
        .cookie_header_for_at(&url, "t2.example.com", true, true, 1_700_000_000)
        .unwrap();
    assert!(header.contains("k0=2"), "header={header}");
}

#[test]
fn http_connect_proxy_tunnels_plain_http_with_auth() {
    let target_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_handle = thread::spawn(move || {
        let (mut sock, _) = target_listener.accept().unwrap();
        let req = read_http_request(&mut sock);
        assert!(req.starts_with("GET /via-proxy HTTP/1.1\r\n"), "req={req}");
        let _ = sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nvia-proxy",
        );
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let proxy_handle = thread::spawn(move || {
        let (mut client_sock, _) = proxy_listener.accept().unwrap();
        let mut headers = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            client_sock.read_exact(&mut byte).unwrap();
            headers.push(byte[0]);
            if headers.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let text = String::from_utf8_lossy(&headers);
        assert!(
            text.starts_with(&format!(
                "CONNECT 127.0.0.1:{} HTTP/1.1\r\n",
                target_addr.port()
            )),
            "connect headers={text}"
        );
        assert!(
            text.to_ascii_lowercase()
                .contains("proxy-authorization: basic dxnlcjpwyxnz"),
            "auth headers={text}"
        );
        client_sock
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .unwrap();
        let req = read_http_request(&mut client_sock);
        let mut upstream = TcpStream::connect(target_addr).unwrap();
        upstream.write_all(req.as_bytes()).unwrap();
        upstream.flush().unwrap();
        let mut response = Vec::new();
        upstream.read_to_end(&mut response).unwrap();
        client_sock.write_all(&response).unwrap();
    });

    let mut policy = PrivacyPolicy::for_profile(RuntimeProfile::Compat);
    policy.https_only = false;
    policy.allow_http = true;
    policy.proxy = Some(
        ProxyConfig::parse(&format!(
            "http://user:pass@{}:{}",
            proxy_addr.ip(),
            proxy_addr.port()
        ))
        .unwrap(),
    );
    let mut client = HttpClient::new(policy);
    let resp = client
        .get(&format!("http://127.0.0.1:{}/via-proxy", target_addr.port()))
        .unwrap();
    assert_eq!(resp.text(), "via-proxy");
    proxy_handle.join().unwrap();
    target_handle.join().unwrap();
}

#[test]
fn socks5_proxy_tunnels_with_username_password_and_remote_dns() {
    let target_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_handle = thread::spawn(move || {
        let (mut sock, _) = target_listener.accept().unwrap();
        let req = read_http_request(&mut sock);
        assert!(req.starts_with("GET /via-socks HTTP/1.1\r\n"), "req={req}");
        let _ = sock.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 9\r\nConnection: close\r\n\r\nvia-socks",
        );
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let proxy_handle = thread::spawn(move || {
        let (mut client_sock, _) = proxy_listener.accept().unwrap();
        let mut greet = [0u8; 4];
        client_sock.read_exact(&mut greet).unwrap();
        assert_eq!(&greet, &[0x05, 0x02, 0x00, 0x02]);
        client_sock.write_all(&[0x05, 0x02]).unwrap();

        let mut ah = [0u8; 2];
        client_sock.read_exact(&mut ah).unwrap();
        assert_eq!(ah[0], 0x01);
        let mut user = vec![0u8; ah[1] as usize];
        client_sock.read_exact(&mut user).unwrap();
        assert_eq!(&user, b"user");
        let mut plen = [0u8; 1];
        client_sock.read_exact(&mut plen).unwrap();
        let mut pass = vec![0u8; plen[0] as usize];
        client_sock.read_exact(&mut pass).unwrap();
        assert_eq!(&pass, b"pass");
        client_sock.write_all(&[0x01, 0x00]).unwrap();

        let mut head = [0u8; 4];
        client_sock.read_exact(&mut head).unwrap();
        assert_eq!(head, [0x05, 0x01, 0x00, 0x03]);
        let mut dlen = [0u8; 1];
        client_sock.read_exact(&mut dlen).unwrap();
        let mut domain = vec![0u8; dlen[0] as usize];
        client_sock.read_exact(&mut domain).unwrap();
        assert_eq!(&domain, b"localhost");
        let mut port_bytes = [0u8; 2];
        client_sock.read_exact(&mut port_bytes).unwrap();
        let port = u16::from_be_bytes(port_bytes);

        let mut upstream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        client_sock
            .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
            .unwrap();
        let req = read_http_request(&mut client_sock);
        upstream.write_all(req.as_bytes()).unwrap();
        upstream.flush().unwrap();
        let mut response = Vec::new();
        upstream.read_to_end(&mut response).unwrap();
        client_sock.write_all(&response).unwrap();
    });

    let mut policy = PrivacyPolicy::for_profile(RuntimeProfile::Compat);
    policy.https_only = false;
    policy.allow_http = true;
    policy.proxy = Some(
        ProxyConfig::parse(&format!(
            "socks5://user:pass@127.0.0.1:{}",
            proxy_addr.port()
        ))
        .unwrap(),
    );
    let mut client = HttpClient::new(policy);
    let resp = client
        .get(&format!("http://localhost:{}/via-socks", target_addr.port()))
        .unwrap();
    assert_eq!(resp.text(), "via-socks");
    proxy_handle.join().unwrap();
    target_handle.join().unwrap();
}

#[test]
fn http_proxy_rejection_reports_proxy_error() {
    let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        let (mut sock, _) = proxy_listener.accept().unwrap();
        let mut headers = Vec::new();
        let mut byte = [0u8; 1];
        while sock.read_exact(&mut byte).is_ok() {
            headers.push(byte[0]);
            if headers.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let _ = sock.write_all(
            b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n",
        );
    });
    let mut policy = PrivacyPolicy::for_profile(RuntimeProfile::Compat);
    policy.https_only = false;
    policy.allow_http = true;
    policy.proxy = Some(
        ProxyConfig::parse(&format!("http://127.0.0.1:{}", proxy_addr.port())).unwrap(),
    );
    let mut client = HttpClient::new(policy);
    let err = client.get("http://example.invalid/").unwrap_err();
    handle.join().unwrap();
    assert!(matches!(err, NetError::Proxy(_)), "got {err:?}");
    assert!(err.to_string().contains("407"), "err={err}");
}

