use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use orvix_dom::parse_html;
use orvix_net::{HttpClient, PrivacyPolicy};

use crate::{JsConfig, JsError, JsRuntime};

fn make_client(allow_plain_http_localhost: bool) -> HttpClient {
    let mut policy = PrivacyPolicy::default();
    policy.https_only = !allow_plain_http_localhost;
    policy.allow_local_http = true;
    HttpClient::new(policy)
}

#[test]
fn basic_eval_es2023_and_promises() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let sum = rt
        .eval(&mut doc, &mut client, "https://example.com/", "2 + 40")
        .expect("eval arithmetic");
    assert_eq!(sum, "42");

    // ES2023 Array.prototype.findLast / toSorted / optional chaining
    let es2023 = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "([3, 1, 2].toSorted().join(',') + ':' + [10, 20, 30].findLast(x => x < 25))",
        )
        .expect("eval es2023");
    assert_eq!(es2023, "1,2,3:20");

    // Promise microtasks drain automatically before eval returns
    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/",
        "globalThis.resolved = 'pending'; Promise.resolve('ok').then(v => { globalThis.resolved = v; });",
    )
    .expect("eval promise");
    let resolved = rt
        .eval(&mut doc, &mut client, "https://example.com/", "globalThis.resolved")
        .expect("read resolved");
    assert_eq!(resolved, "ok");
}

#[test]
fn dom_queries_mutation_classlist_style_and_inner_html() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><head><title>Old</title></head><body><div id="app" class="root"><span>Hi</span></div></body></html>"#,
    );
    let mut client = make_client(false);

    let out = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            r##"
            document.title = "New Title";
            const app = document.getElementById("app");
            app.classList.add("active", "ready");
            app.classList.remove("root");
            const hasActive = app.classList.contains("active");
            app.style.display = "none";
            app.style.backgroundColor = "red";
            app.dataset.userId = "42";

            const p = document.createElement("p");
            p.id = "note";
            p.textContent = "Dynamic paragraph";
            app.appendChild(p);

            const box = document.createElement("div");
            box.innerHTML = "<b>Bold</b> text";
            app.appendChild(box);

            const sameObj = document.getElementById("app") === app;
            JSON.stringify({
                title: document.title,
                hasActive,
                className: app.className,
                display: app.style.display,
                bg: app.style.backgroundColor,
                dataAttr: app.getAttribute("data-user-id"),
                sameObj,
                noteText: document.querySelector("#note").textContent,
                boxHtml: box.innerHTML,
            });
            "##,
        )
        .expect("dom eval");

    assert_eq!(doc.title(), "New Title");
    assert!(out.contains(r#""title":"New Title""#), "got: {out}");
    assert!(out.contains(r#""hasActive":true"#), "got: {out}");
    assert!(out.contains(r#""className":"active ready""#), "got: {out}");
    assert!(out.contains(r#""display":"none""#), "got: {out}");
    assert!(out.contains(r#""bg":"red""#), "got: {out}");
    assert!(out.contains(r#""dataAttr":"42""#), "got: {out}");
    assert!(out.contains(r#""sameObj":true"#), "got: {out}");
    assert!(out.contains(r#""noteText":"Dynamic paragraph""#), "got: {out}");
    assert!(out.contains(r#""boxHtml":"<b>Bold</b> text""#), "got: {out}");

    let app_id = doc.query_selector("#app").expect("find #app");
    assert_eq!(doc.attr(app_id, "data-user-id"), Some("42"));
    assert_eq!(
        doc.attr(app_id, "style"),
        Some("display: none; background-color: red")
    );
    assert!(doc.query_selector("#note").is_some());
}

#[test]
fn calculator_html_simulation_and_timer_clear() {
    let html = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/calculator.html"
    ));
    let mut doc = parse_html(html);
    let mut client = make_client(false);
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");

    let stats = rt.execute_page_scripts(&mut doc, &mut client, "file:///calculator.html");
    assert_eq!(stats.scripts_run, 1);
    assert_eq!(stats.scripts_failed, 0);

    let find_button = |doc: &orvix_dom::Document, label: &str| {
        doc.find_all_by_tag("button")
            .into_iter()
            .find(|&id| doc.text_content(id).trim() == label)
            .unwrap_or_else(|| panic!("button '{label}' not found"))
    };

    let display_id = doc.query_selector("#display").expect("find #display");
    let btn_7 = find_button(&doc, "7");
    let btn_plus = find_button(&doc, "+");
    let btn_5 = find_button(&doc, "5");
    let btn_eq = find_button(&doc, "=");
    let btn_c = find_button(&doc, "C");

    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_7).unwrap();
    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_plus).unwrap();
    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_5).unwrap();
    assert_eq!(doc.attr(display_id, "value"), Some("7+5"));

    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_eq).unwrap();
    assert_eq!(doc.attr(display_id, "value"), Some("12"));

    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_c).unwrap();
    assert_eq!(doc.attr(display_id, "value"), Some(""));

    // Invalid expression -> "Error" -> clears after 1500ms timer
    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_plus).unwrap();
    rt.dispatch_click(&mut doc, &mut client, "file:///calculator.html", btn_eq).unwrap();
    assert_eq!(doc.attr(display_id, "value"), Some("Error"));
    assert!(rt.has_pending_timers());

    let fired = rt.flush_timers(&mut doc, &mut client, "file:///calculator.html", 1700);
    assert_eq!(fired, 1);
    assert_eq!(doc.attr(display_id, "value"), Some(""));
    assert!(!rt.has_pending_timers());
}

#[test]
fn event_listener_bubbling_and_prevent_default() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><body>
            <div id="outer"><button id="inner">Go</button></div>
            <form id="f"><input id="name" type="text" value=""></form>
        </body></html>"#,
    );
    let mut client = make_client(false);

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/",
        r#"
        globalThis.log = [];
        const outer = document.getElementById("outer");
        const inner = document.getElementById("inner");
        outer.addEventListener("click", (e) => {
            log.push("outer:" + e.target.id);
        });
        inner.addEventListener("click", (e) => {
            log.push("inner:" + e.target.id);
            e.preventDefault();
        });
        const inp = document.getElementById("name");
        inp.addEventListener("input", () => log.push("input:" + inp.value));
        inp.addEventListener("change", () => log.push("change:" + inp.value));
        document.getElementById("f").addEventListener("submit", (e) => {
            log.push("submit");
            e.preventDefault();
        });
        "#,
    )
    .expect("setup listeners");

    let inner = doc.query_selector("#inner").unwrap();
    let prevented = rt.dispatch_click(&mut doc, &mut client, "https://example.com/", inner).unwrap();
    assert!(prevented, "click should report preventDefault()");

    let inp = doc.query_selector("#name").unwrap();
    doc.set_attr(inp, "value", "alice");
    rt.dispatch_input(&mut doc, &mut client, "https://example.com/", inp).unwrap();

    let form = doc.query_selector("#f").unwrap();
    let submit_prevented = rt.dispatch_submit(&mut doc, &mut client, "https://example.com/", form).unwrap();
    assert!(submit_prevented, "submit should report preventDefault()");

    let log = rt
        .eval(&mut doc, &mut client, "https://example.com/", "log.join('|')")
        .expect("read log");
    assert_eq!(
        log,
        "inner:inner|outer:inner|input:alice|change:alice|submit"
    );
}

#[test]
fn fetch_allows_localhost_and_blocks_tracker() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            if req.starts_with("GET /api/data") {
                let body = r#"{"ok":true,"msg":"hello"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            } else if req.starts_with("GET /app.js") {
                let body = "window.extRan = 'from-server';";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let base_url = format!("http://127.0.0.1:{}/", addr.port());
    let mut doc = parse_html(
        r#"<html><body>
            <script type="application/ld+json">{"@type":"Thing"}</script>
            <script src="/app.js" defer></script>
            <script src="https://google-analytics.com/analytics.js"></script>
        </body></html>"#,
    );
    let mut client = make_client(false);
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");

    let stats = rt.execute_page_scripts(&mut doc, &mut client, &base_url);
    assert_eq!(stats.scripts_run, 1, "only /app.js should run");
    assert_eq!(stats.scripts_blocked, 1, "tracker script must be blocked");

    let ext = rt
        .eval(&mut doc, &mut client, &base_url, "window.extRan")
        .expect("check extRan");
    assert_eq!(ext, "from-server");

    rt.eval(
        &mut doc,
        &mut client,
        &base_url,
        r#"
        globalThis.localRes = "";
        globalThis.trackerErr = "";
        fetch("/api/data")
            .then(r => r.json())
            .then(d => { globalThis.localRes = d.msg; });
        fetch("https://google-analytics.com/collect")
            .then(() => { globalThis.trackerErr = "UNEXPECTED_SUCCESS"; })
            .catch(e => { globalThis.trackerErr = String(e.message); });
        "#,
    )
    .expect("eval fetch");

    let local_res = rt
        .eval(&mut doc, &mut client, &base_url, "globalThis.localRes")
        .expect("read localRes");
    let tracker_err = rt
        .eval(&mut doc, &mut client, &base_url, "globalThis.trackerErr")
        .expect("read trackerErr");

    assert_eq!(local_res, "hello");
    assert!(
        tracker_err.to_ascii_lowercase().contains("blocked"),
        "expected tracker block error, got: {tracker_err}"
    );
    assert_eq!(rt.stats().fetch_requests, 2);
    assert_eq!(rt.stats().fetch_blocked, 1);

    let _ = handle.join();
}

#[test]
fn infinite_loop_killed_by_timeout_and_runtime_recovers() {
    let mut cfg = JsConfig::default();
    cfg.timeout_ms = 50;
    let mut rt = JsRuntime::new(cfg).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let err = rt
        .eval(&mut doc, &mut client, "https://example.com/", "while (true) {}")
        .expect_err("infinite loop must time out");
    assert_eq!(err, JsError::Timeout);

    // Runtime remains healthy afterwards
    let ok = rt
        .eval(&mut doc, &mut client, "https://example.com/", "10 + 5")
        .expect("runtime recovers after timeout");
    assert_eq!(ok, "15");
}

#[test]
fn memory_bomb_stopped_by_limit() {
    let mut cfg = JsConfig::default();
    cfg.memory_limit_bytes = 2 * 1024 * 1024; // 2 MiB
    cfg.timeout_ms = 500;
    let mut rt = JsRuntime::new(cfg).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let err = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "const a = []; let s = 'x'.repeat(1024); for (let i = 0; i < 10000; i++) { a.push(s + i); }",
        )
        .expect_err("memory bomb must fail");
    assert!(
        matches!(err, JsError::MemoryLimit | JsError::SyntaxOrRuntime(_)),
        "unexpected error: {err:?}"
    );
}

#[test]
fn no_os_or_std_modules_available() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let check = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "typeof os + ',' + typeof std + ',' + typeof require + ',' + typeof process",
        )
        .expect("check globals");
    assert_eq!(check, "undefined,undefined,undefined,undefined");
}

#[test]
fn local_storage_origin_isolation_and_console_ring_buffer() {
    let mut cfg = JsConfig::default();
    cfg.max_console_entries = 5;
    let mut rt = JsRuntime::new(cfg).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    rt.eval(
        &mut doc,
        &mut client,
        "https://alpha.example/page",
        "localStorage.setItem('token', 'alpha-secret');",
    )
    .expect("set alpha storage");

    // Same origin reads it even after reset()
    rt.reset().expect("reset runtime");
    let alpha_val = rt
        .eval(
            &mut doc,
            &mut client,
            "https://alpha.example/other",
            "localStorage.getItem('token')",
        )
        .expect("read alpha storage");
    assert_eq!(alpha_val, "alpha-secret");

    // Different origin must NOT see alpha's storage
    let beta_val = rt
        .eval(
            &mut doc,
            &mut client,
            "https://beta.example/page",
            "String(localStorage.getItem('token'))",
        )
        .expect("read beta storage");
    assert_eq!(beta_val, "null");

    // Console ring buffer capped at max_console_entries (5)
    rt.eval(
        &mut doc,
        &mut client,
        "https://beta.example/page",
        "for (let i = 0; i < 12; i++) console.log('m' + i);",
    )
    .expect("log 12 messages");
    assert_eq!(rt.console_logs().len(), 5);
    assert_eq!(rt.console_logs()[0], "[log] m7");
    assert_eq!(rt.console_logs()[4], "[log] m11");
}

#[test]
fn utilities_btoa_atob_url_and_search_params() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let res = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/dir/page.html?a=1",
            r#"
            const enc = btoa("hello");
            const dec = atob(enc);
            const u = new URL("../next?x=42&y=hi#top", location.href);
            JSON.stringify({
                enc, dec,
                locHost: location.hostname,
                href: u.href,
                x: u.searchParams.get("x"),
                hash: u.hash,
                ua: navigator.userAgent,
                dnt: navigator.doNotTrack,
            });
            "#,
        )
        .expect("eval utils");

    assert!(res.contains(r#""enc":"aGVsbG8=""#), "got: {res}");
    assert!(res.contains(r#""dec":"hello""#), "got: {res}");
    assert!(res.contains(r#""locHost":"example.com""#), "got: {res}");
    assert!(
        res.contains(r#""href":"https://example.com/next?x=42&y=hi#top""#),
        "got: {res}"
    );
    assert!(res.contains(r#""x":"42""#), "got: {res}");
    assert!(res.contains(r##""hash":"#top""##), "got: {res}");
    assert!(res.contains(r#""ua":"Orvix/0.1""#), "got: {res}");
    assert!(res.contains(r#""dnt":"1""#), "got: {res}");
}

#[test]
fn precompiled_bootstrap_supports_dom_and_reset() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body><p id='x'>one</p></body></html>");
    let mut client = make_client(false);
    let first = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "document.getElementById('x').textContent",
        )
        .expect("eval after bytecode bootstrap");
    assert_eq!(first, "one");

    rt.reset().expect("reset realm");
    let mut doc2 = parse_html("<html><body><p id='x'>two</p></body></html>");
    let second = rt
        .eval(
            &mut doc2,
            &mut client,
            "https://example.com/",
            "document.getElementById('x').textContent",
        )
        .expect("eval after reset");
    assert_eq!(second, "two");
}

#[test]
fn inline_module_script_wires_click_handler() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r##"<html><body>
            <button id="inc" type="button">Go</button>
            <span id="count">0</span>
            <script type="module">
              document.querySelector("#inc").addEventListener("click", () => {
                const el = document.querySelector("#count");
                el.textContent = String(Number(el.textContent) + 1);
              });
            </script>
        </body></html>"##,
    );
    let mut client = make_client(false);
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.com/");
    assert_eq!(stats.scripts_failed, 0, "module failed: {:?}", stats.last_error);
    assert!(stats.scripts_run >= 1);
    let btn = doc.query_selector("#inc").unwrap();
    rt.dispatch_click(&mut doc, &mut client, "https://example.com/", btn)
        .unwrap();
    let count = doc.query_selector("#count").unwrap();
    assert_eq!(doc.text_content(count), "1");
}

#[test]
fn attach_shadow_open_exposes_shadow_root_queries() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(r#"<html><body><div id="host"></div></body></html>"#);
    let mut client = make_client(false);
    let out = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            r##"
            const host = document.getElementById("host");
            const root = host.attachShadow({ mode: "open" });
            root.innerHTML = '<form id="sf"><input name="q"></form>';
            JSON.stringify({
              mode: root.mode,
              hostIsHost: root.host === host,
              openRoot: host.shadowRoot === root,
              form: !!root.querySelector("#sf"),
              byId: !!root.getElementById("sf"),
              lightQuery: document.querySelector("#sf") === null
            });
            "##,
        )
        .expect("shadow eval");
    assert!(out.contains(r#""mode":"open""#), "got {out}");
    assert!(out.contains(r#""openRoot":true"#), "got {out}");
    assert!(out.contains(r#""form":true"#), "got {out}");
    assert!(out.contains(r#""lightQuery":true"#), "got {out}");
}

#[test]
fn storage_local_and_session_are_isolated_by_origin_and_kind() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    rt.eval(
        &mut doc,
        &mut client,
        "https://shop.example:8443/app",
        r#"
        localStorage.setItem("theme", "dark");
        sessionStorage.setItem("tab", "cart");
        localStorage.color = "blue";
        "#,
    )
    .expect("write storage");

    let same = rt
        .eval(
            &mut doc,
            &mut client,
            "https://shop.example:8443/other",
            r#"JSON.stringify({
                local: localStorage.getItem("theme"),
                session: sessionStorage.getItem("tab"),
                named: localStorage.getItem("color"),
                localLen: localStorage.length,
                sessionLen: sessionStorage.length,
                localKey: localStorage.key(0),
                sessionOnlyLocal: sessionStorage.getItem("theme"),
                localOnlySession: localStorage.getItem("tab"),
            })"#,
        )
        .expect("read same origin");
    assert!(same.contains(r#""local":"dark""#), "got {same}");
    assert!(same.contains(r#""session":"cart""#), "got {same}");
    assert!(same.contains(r#""named":"blue""#), "got {same}");
    assert!(same.contains(r#""sessionOnlyLocal":null"#), "got {same}");
    assert!(same.contains(r#""localOnlySession":null"#), "got {same}");

    let other_port = rt
        .eval(
            &mut doc,
            &mut client,
            "https://shop.example/app",
            r#"JSON.stringify({
                local: localStorage.getItem("theme"),
                session: sessionStorage.getItem("tab"),
            })"#,
        )
        .expect("read default port origin");
    assert!(other_port.contains(r#""local":null"#), "got {other_port}");
    assert!(other_port.contains(r#""session":null"#), "got {other_port}");

    rt.eval(
        &mut doc,
        &mut client,
        "https://shop.example:8443/app",
        "localStorage.removeItem('theme'); sessionStorage.clear();",
    )
    .expect("mutate storage");
    let after = rt
        .eval(
            &mut doc,
            &mut client,
            "https://shop.example:8443/app",
            "String(localStorage.getItem('theme')) + ':' + sessionStorage.length + ':' + localStorage.getItem('color')",
        )
        .expect("read after mutate");
    assert_eq!(after, "null:0:blue");

    rt.eval(
        &mut doc,
        &mut client,
        "https://shop.example:8443/app",
        "localStorage.clear();",
    )
    .expect("clear local");
    let cleared = rt
        .eval(
            &mut doc,
            &mut client,
            "https://shop.example:8443/app",
            "String(localStorage.length)",
        )
        .expect("read cleared");
    assert_eq!(cleared, "0");
}

#[test]
fn url_and_search_params_setters_stay_in_sync() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    let res = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/dir/page.html",
            r#"
            const u = new URL("https://alice:secret@example.com:8443/a/b?x=1&x=2&y=hi#top");
            const before = {
                href: u.href,
                origin: u.origin,
                protocol: u.protocol,
                username: u.username,
                password: u.password,
                host: u.host,
                hostname: u.hostname,
                port: u.port,
                pathname: u.pathname,
                search: u.search,
                hash: u.hash,
                xAll: u.searchParams.getAll("x").join(","),
                json: u.toJSON(),
            };
            u.searchParams.set("x", "9");
            u.searchParams.append("z", "3");
            u.searchParams.delete("y");
            const afterParams = { search: u.search, href: u.href, x: u.searchParams.get("x") };
            u.pathname = "/z";
            u.hash = "end";
            u.search = "?q=1";
            const keys = [];
            u.searchParams.forEach((v, k) => keys.push(k + "=" + v));
            const iterated = [];
            for (const pair of new URLSearchParams([["a","1"],["b","2"]])) iterated.push(pair.join(":"));
            const fromObj = new URLSearchParams({ foo: "bar", n: 2 });
            fromObj.sort();
            JSON.stringify({
                before,
                afterParams,
                path: u.pathname,
                hash: u.hash,
                q: u.searchParams.get("q"),
                keys: keys.join("&"),
                iterated: iterated.join(","),
                obj: fromObj.toString(),
                hasQ: u.searchParams.has("q"),
                rel: new URL("../next?x=42#top", "https://example.com/dir/page.html").href,
            });
            "#,
        )
        .expect("url eval");

    assert!(res.contains(r#""username":"alice""#), "got {res}");
    assert!(res.contains(r#""password":"secret""#), "got {res}");
    assert!(res.contains(r#""host":"example.com:8443""#), "got {res}");
    assert!(res.contains(r#""port":"8443""#), "got {res}");
    assert!(res.contains(r#""xAll":"1,2""#), "got {res}");
    assert!(res.contains(r#""x":"9""#), "got {res}");
    assert!(res.contains("z=3"), "got {res}");
    assert!(res.contains(r#""path":"/z""#), "got {res}");
    assert!(res.contains(r##""hash":"#end""##), "got {res}");
    assert!(res.contains(r#""q":"1""#), "got {res}");
    assert!(res.contains(r#""iterated":"a:1,b:2""#), "got {res}");
    assert!(res.contains("foo=bar"), "got {res}");
    assert!(
        res.contains(r#""rel":"https://example.com/next?x=42#top""#),
        "got {res}"
    );
}

#[test]
fn history_push_replace_and_popstate_update_location() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/app",
        r#"
        globalThis.pops = [];
        window.addEventListener("popstate", (e) => {
            pops.push((e.state && e.state.page) || "null");
        });
        history.pushState({ page: "one" }, "", "/one?x=1#a");
        history.pushState({ page: "two" }, "", "/two");
        history.replaceState({ page: "two-b" }, "", "/two-b?y=2");
        "#,
    )
    .expect("history setup");

    let after_push = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/app",
            "JSON.stringify({ href: location.href, path: location.pathname, search: location.search, hash: location.hash, len: history.length, state: history.state })",
        )
        .expect("read after push");
    assert!(after_push.contains(r#""path":"/two-b""#), "got {after_push}");
    assert!(after_push.contains(r#""search":"?y=2""#), "got {after_push}");
    assert!(after_push.contains(r#""len":3"#), "got {after_push}");
    assert!(after_push.contains(r#""page":"two-b""#), "got {after_push}");

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/app",
        "history.back();",
    )
    .expect("history back");
    let after_back = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/app",
            "JSON.stringify({ path: location.pathname, search: location.search, hash: location.hash, state: history.state, pops })",
        )
        .expect("read after back");
    assert!(after_back.contains(r#""path":"/one""#), "got {after_back}");
    assert!(after_back.contains(r#""search":"?x=1""#), "got {after_back}");
    assert!(after_back.contains(r##""hash":"#a""##), "got {after_back}");
    assert!(after_back.contains(r#""page":"one""#), "got {after_back}");
    assert!(after_back.contains(r#""pops":["one"]"#), "got {after_back}");

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/app",
        "history.forward();",
    )
    .expect("history forward");
    let after_fwd = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/app",
            "JSON.stringify({ path: location.pathname, pops })",
        )
        .expect("read after forward");
    assert!(after_fwd.contains(r#""path":"/two-b""#), "got {after_fwd}");
    assert!(after_fwd.contains(r#""pops":["one","two-b"]"#), "got {after_fwd}");

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/app",
        "history.go(-2);",
    )
    .expect("history go");
    let after_go = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/app",
            "location.pathname + '|' + pops.join(',')",
        )
        .expect("read after go");
    assert_eq!(after_go, "/app|one,two-b,null");
}

#[test]
fn animation_frame_performance_microtask_and_base64() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html("<html><body></body></html>");
    let mut client = make_client(false);

    rt.eval(
        &mut doc,
        &mut client,
        "https://example.com/",
        r#"
        globalThis.rafTs = -1;
        globalThis.micro = "no";
        globalThis.cancelled = false;
        queueMicrotask(() => { globalThis.micro = "yes"; });
        const id = requestAnimationFrame((ts) => { globalThis.rafTs = ts; });
        const cancelId = requestAnimationFrame(() => { globalThis.cancelled = true; });
        cancelAnimationFrame(cancelId);
        globalThis.rafId = id;
        "#,
    )
    .expect("schedule raf");

    let micro = rt
        .eval(&mut doc, &mut client, "https://example.com/", "globalThis.micro")
        .expect("microtask");
    assert_eq!(micro, "yes");

    assert!(rt.has_pending_timers());
    let fired = rt.flush_timers(&mut doc, &mut client, "https://example.com/", 50);
    assert!(fired >= 1, "expected rAF timer to fire, fired={fired}");

    let out = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            r#"JSON.stringify({
                rafTs: globalThis.rafTs,
                cancelled: globalThis.cancelled,
                now: performance.now(),
                enc: btoa("hello"),
                dec: atob("aGVsbG8="),
            })"#,
        )
        .expect("read raf");
    assert!(out.contains(r#""cancelled":false"#), "got {out}");
    assert!(out.contains(r#""enc":"aGVsbG8=""#), "got {out}");
    assert!(out.contains(r#""dec":"hello""#), "got {out}");
    assert!(!out.contains(r#""rafTs":-1"#), "rAF should have fired: {out}");
}

#[test]
fn observers_custom_event_classlist_and_dataset() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><body><div id="app" class="root" data-user-id="7" data-role="admin"></div></body></html>"#,
    );
    let mut client = make_client(false);

    let setup = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            r##"
            const app = document.getElementById("app");
            globalThis.muts = [];
            globalThis.resized = 0;
            globalThis.intersected = 0;
            globalThis.customDetail = null;

            const mo = new MutationObserver((records) => {
                for (const rec of records) {
                    globalThis.muts.push(rec.type + ":" + (rec.attributeName || "") + ":" + rec.addedNodes.length);
                }
            });
            mo.observe(app, { childList: true, attributes: true, characterData: true, subtree: true, attributeOldValue: true });

            const child = document.createElement("span");
            child.textContent = "hi";
            app.appendChild(child);
            app.setAttribute("data-role", "user");
            child.data = "hello";
            app.classList.add("active");
            app.classList.toggle("root");
            app.classList.replace("active", "ready");
            const replaced = app.classList.contains("ready") && !app.classList.contains("active");
            app.dataset.userId = "42";
            app.dataset.sessionToken = "abc";
            delete app.dataset.role;

            const ro = new ResizeObserver((entries) => { globalThis.resized = entries.length; globalThis.resizeTarget = entries[0] && entries[0].target === app; });
            ro.observe(app);
            const io = new IntersectionObserver((entries) => { globalThis.intersected = entries.length; globalThis.isect = entries[0] && entries[0].isIntersecting; });
            io.observe(app);

            app.addEventListener("ping", (e) => { globalThis.customDetail = e.detail && e.detail.ok; });
            app.dispatchEvent(new CustomEvent("ping", { detail: { ok: true }, bubbles: true, cancelable: true }));

            JSON.stringify({
                replaced,
                className: app.className,
                classLen: app.classList.length,
                classValue: app.classList.value,
                classStr: app.classList.toString(),
                userId: app.dataset.userId,
                dataAttr: app.getAttribute("data-user-id"),
                tokenAttr: app.getAttribute("data-session-token"),
                roleGone: app.dataset.role === undefined,
            });
            "##,
        )
        .expect("observer setup");

    assert!(setup.contains(r#""replaced":true"#), "got {setup}");
    assert!(setup.contains(r#""className":"ready""#), "got {setup}");
    assert!(setup.contains(r#""userId":"42""#), "got {setup}");
    assert!(setup.contains(r#""dataAttr":"42""#), "got {setup}");
    assert!(setup.contains(r#""tokenAttr":"abc""#), "got {setup}");
    assert!(setup.contains(r#""roleGone":true"#), "got {setup}");

    let delivered = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "JSON.stringify({ muts: globalThis.muts, resized: globalThis.resized, resizeTarget: globalThis.resizeTarget, intersected: globalThis.intersected, isect: globalThis.isect, customDetail: globalThis.customDetail })",
        )
        .expect("read observer delivery");
    assert!(delivered.contains("childList"), "got {delivered}");
    assert!(delivered.contains("attributes"), "got {delivered}");
    assert!(delivered.contains(r#""resized":1"#), "got {delivered}");
    assert!(delivered.contains(r#""resizeTarget":true"#), "got {delivered}");
    assert!(delivered.contains(r#""intersected":1"#), "got {delivered}");
    assert!(delivered.contains(r#""isect":true"#), "got {delivered}");
    assert!(delivered.contains(r#""customDetail":true"#), "got {delivered}");
}

#[test]
fn page_load_fires_request_animation_frame() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><body>
            <script>
              window.rafLoaded = false;
              requestAnimationFrame(() => { window.rafLoaded = true; });
            </script>
        </body></html>"#,
    );
    let mut client = make_client(false);
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.com/");
    assert_eq!(stats.scripts_failed, 0, "script failed: {:?}", stats.last_error);
    let loaded = rt
        .eval(
            &mut doc,
            &mut client,
            "https://example.com/",
            "String(window.rafLoaded)",
        )
        .expect("read rafLoaded");
    assert_eq!(loaded, "true");
}

#[test]
fn xhr_intl_and_dom_ready_populate_table() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost");
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.contains("/api/?f=schedule") {
                r#"{"schedule":[{"title":"PSYREN","time":"14:30"}]}"#
            } else {
                "<html></html>"
            };
            let ctype = if req.contains("/api/") {
                "application/json"
            } else {
                "text/html"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><body><table id="schedule-table"></table></body></html>"#,
    );
    let mut client = make_client(true);
    let base_url = format!("http://127.0.0.1:{}/", addr.port());
    let out = rt
        .eval(
            &mut doc,
            &mut client,
            &base_url,
            r#"
            const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
            const xhr = new XMLHttpRequest();
            xhr.open("GET", "/api/?f=schedule&tz=" + tz);
            xhr.onload = function () {
              const data = JSON.parse(xhr.responseText);
              document.getElementById("schedule-table").innerHTML =
                "<tr><td>" + data.schedule[0].title + "</td><td>" + data.schedule[0].time + "</td></tr>";
            };
            xhr.send();
            document.getElementById("schedule-table").textContent + "|" + xhr.readyState + "|" + xhr.status;
            "#,
        )
        .expect("xhr eval");
    let _ = handle.join();
    assert!(out.contains("PSYREN"), "got {out}");
    assert!(out.contains("14:30"), "got {out}");
    assert!(out.contains("|4|200"), "got {out}");
}

#[test]
fn script_text_document_write_and_html_script_responses() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut doc = parse_html(
        r#"<html><body>
            <script id="cfg" type="application/json">{"ok":true}</script>
            <div id="out"></div>
            <script>
              const cfg = JSON.parse(document.getElementById("cfg").text);
              document.write("<span id='written'>wrote</span>");
              document.getElementById("out").textContent = String(cfg.ok) + ":" + document.getElementById("written").textContent;
            </script>
        </body></html>"#,
    );
    let mut client = make_client(false);
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.com/");
    assert_eq!(stats.scripts_failed, 0, "script failed: {:?}", stats.last_error);
    let out = doc.query_selector("#out").unwrap();
    assert_eq!(doc.text_content(out), "true:wrote");
}

#[test]
fn html_error_pages_are_not_executed_as_scripts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = "<!DOCTYPE html><html><body>missing</body></html>";
            let resp = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let src = format!("http://127.0.0.1:{}/missing.js", addr.port());
    let mut doc = parse_html(&format!(
        r#"<html><body><script src="{src}"></script><p id="ok">ok</p></body></html>"#
    ));
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.com/");
    let _ = handle.join();
    assert_eq!(stats.scripts_failed, 1);
    assert!(
        stats
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("not JavaScript"),
        "got {:?}",
        stats.last_error
    );
}

#[test]
fn js_fetch_blocks_file_data_and_remote_loopback() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body>
        <p id="file">pending</p>
        <p id="data">pending</p>
        <p id="loop">pending</p>
        <script>
            fetch("file:///etc/passwd").catch(e => { document.getElementById("file").textContent = "ERR:" + e.message; });
            fetch("data:text/plain,hi").catch(e => { document.getElementById("data").textContent = "ERR:" + e.message; });
            fetch("http://127.0.0.1:9999/secret").catch(e => { document.getElementById("loop").textContent = "ERR:" + e.message; });
        </script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/");
    assert_eq!(stats.fetch_blocked, 3, "stats={stats:?}");
    let text_of = |id: &str| {
        let nid = doc.get_element_by_id_within(doc.root, id).unwrap();
        doc.text_content(nid)
    };
    assert!(text_of("file").contains("disallowed fetch scheme"), "got {}", text_of("file"));
    assert!(text_of("data").contains("disallowed fetch scheme"), "got {}", text_of("data"));
    assert!(text_of("loop").contains("loopback"), "got {}", text_of("loop"));
}

#[test]
fn module_loader_blocks_data_to_file_and_enforces_max_scripts() {
    // 1. data: page cannot import file://
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body><script type="module">import "file:///etc/passwd";</script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "data:text/html,hi");
    assert!(stats.scripts_blocked >= 1, "expected data:->file:// module block, got {stats:?}");

    // 2. max_scripts is enforced for imported ES modules.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind module test server");
    let addr = listener.local_addr().unwrap();
    let handle = std::thread::spawn(move || {
        for _ in 0..2 {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = "export const v = 1;";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });
    let mut cfg = JsConfig::default();
    cfg.max_scripts = 1;
    let mut rt2 = JsRuntime::new(cfg).expect("init js runtime");
    let mut doc2 = parse_html(
        r#"<html><body><script type="module">import "./m1.js";</script></body></html>"#,
    );
    let stats2 = rt2.execute_page_scripts(
        &mut doc2,
        &mut client,
        &format!("http://127.0.0.1:{}/page.html", addr.port()),
    );
    drop(handle);
    assert!(
        stats2.scripts_blocked >= 1,
        "expected imported module to be blocked once max_scripts=1 reached, got {stats2:?}"
    );
}

#[test]
fn lazy_computed_style_cascades_on_demand_and_tracks_dirty() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><head><style>.box { display: flex; } .hide { display: none; }</style></head>
        <body>
          <div id="b" class="box">hi</div>
          <p id="before"></p>
          <p id="after"></p>
          <script>
            const b = document.getElementById("b");
            document.getElementById("before").textContent = getComputedStyle(b).display;
            b.className = "hide";
            document.getElementById("after").textContent = getComputedStyle(b).display;
          </script>
        </body></html>"#,
    );
    rt.set_compiled_stylesheets(Vec::new(), 1024.0, true);
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/");
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let before = doc.text_content(doc.get_element_by_id_within(doc.root, "before").unwrap());
    let after = doc.text_content(doc.get_element_by_id_within(doc.root, "after").unwrap());
    assert_eq!(before, "flex");
    assert_eq!(after, "none");
    // Final mutation was writing #after textContent, so styles_dirty should be true again.
    assert!(rt.styles_dirty());
}

#[test]
fn text_encoder_decoder_abort_controller_clone_and_canvas() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body>
          <canvas id="c"></canvas>
          <iframe id="f"></iframe>
          <pre id="out"></pre>
          <script>
            const enc = new TextEncoder();
            const dec = new TextDecoder("utf-8", { fatal: true });
            const sample = "ORVIX \u0928\u092e\u0938\u094d\u0924\u0947 \u{1F680}";
            const bytes = enc.encode(sample);
            const roundTrip = dec.decode(bytes);
            const buf = new Uint8Array(6);
            const into = enc.encodeInto("abcdefg", buf);

            const ac = new AbortController();
            let aborted = false;
            ac.signal.addEventListener("abort", () => { aborted = true; });
            ac.abort();

            const cloned = structuredClone({ a: [1, 2], m: new Map([["k", "v"]]) });
            const ctx = document.getElementById("c").getContext("2d");
            ctx.save();
            ctx.beginPath();
            ctx.arc(10, 10, 5, 0, Math.PI * 2);
            ctx.stroke();
            const w = ctx.measureText("hello").width;
            ctx.restore();
            const dataUrl = document.getElementById("c").toDataURL();
            const iframeWin = document.getElementById("f").contentWindow;
            const notIFrame = !(document.getElementById("out") instanceof HTMLIFrameElement);
            const svgCtor = typeof SVGElement === "function";
            const svgEl = document.createElementNS("http://www.w3.org/2000/svg", "svg");
            svgEl.setAttributeNS(null, "viewBox", "0 0 24 24");
            const svgOk = svgEl.namespaceURI === "http://www.w3.org/2000/svg"
              && svgEl.getAttributeNS(null, "viewBox") === "0 0 24 24";

            document.getElementById("out").textContent = JSON.stringify({
              roundTripOk: roundTrip === sample,
              intoRead: into.read,
              intoWritten: into.written,
              aborted,
              signalAborted: ac.signal.aborted,
              cloneOk: cloned.a[1] === 2 && cloned.m.get("k") === "v",
              canvasWidthOk: w > 0,
              pngUrl: dataUrl.startsWith("data:image/png;base64,"),
              iframeSafe: iframeWin === null && notIFrame && svgCtor && svgOk,
              domExc: new DOMException("stop", "AbortError").name,
            });
          </script>
        </body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/");
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let out = doc.text_content(doc.get_element_by_id_within(doc.root, "out").unwrap());
    assert!(out.contains(r#""roundTripOk":true"#), "{out}");
    assert!(out.contains(r#""intoRead":6"#), "{out}");
    assert!(out.contains(r#""intoWritten":6"#), "{out}");
    assert!(out.contains(r#""aborted":true"#), "{out}");
    assert!(out.contains(r#""signalAborted":true"#), "{out}");
    assert!(out.contains(r#""cloneOk":true"#), "{out}");
    assert!(out.contains(r#""canvasWidthOk":true"#), "{out}");
    assert!(out.contains(r#""pngUrl":true"#), "{out}");
    assert!(out.contains(r#""iframeSafe":true"#), "{out}");
    assert!(out.contains(r#""domExc":"AbortError""#), "{out}");
}

#[test]
fn indexed_db_in_memory_roundtrip() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body><pre id="out"></pre><script>
          const req = indexedDB.open("tg_test", 1);
          req.onupgradeneeded = (e) => {
            const db = e.target.result;
            const store = db.createObjectStore("items", { keyPath: "id" });
            store.createIndex("by_name", "name", { unique: false });
          };
          req.onsuccess = (e) => {
            const db = e.target.result;
            const tx = db.transaction("items", "readwrite");
            if (!(db instanceof IDBDatabase) || !(tx instanceof IDBTransaction)) {
              throw new Error("IDB instanceof check failed");
            }
            const store = tx.objectStore("items");
            store.put({ id: 1, name: "alpha" });
            store.put({ id: 2, name: "beta" });
            store.get(2).onsuccess = (ev) => {
              const item = ev.target.result;
              store.getAll(IDBKeyRange.lowerBound(1)).onsuccess = (ev2) => {
                document.getElementById("out").textContent = JSON.stringify({
                  got: item && item.name,
                  count: ev2.target.result.length,
                });
              };
            };
          };
        </script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/");
    rt.flush_timers(&mut doc, &mut client, "https://example.org/", 100);
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let out = doc.text_content(doc.get_element_by_id_within(doc.root, "out").unwrap());
    assert!(out.contains(r#""got":"beta""#), "{out}");
    assert!(out.contains(r#""count":2"#), "{out}");
}

#[test]
fn broadcast_channel_and_ui_event_constructors() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body><pre id="out"></pre><script>
          const a = new BroadcastChannel("sync");
          const b = new BroadcastChannel("sync");
          let got = null;
          b.onmessage = (e) => {
            got = e.data && e.data.msg;
            a.close();
            b.close();
            document.getElementById("out").textContent = JSON.stringify({
              got,
              pe: new PointerEvent("pointerdown", { pointerType: "mouse" }).pointerType,
              ke: new KeyboardEvent("keydown", { key: "Enter" }).key,
              et: typeof EventTarget === "function",
            });
          };
          a.postMessage({ msg: "ok" });
        </script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/");
    rt.flush_timers(&mut doc, &mut client, "https://example.org/", 100);
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let out = doc.text_content(doc.get_element_by_id_within(doc.root, "out").unwrap());
    assert!(out.contains(r#""got":"ok""#), "{out}");
    assert!(out.contains(r#""pe":"mouse""#), "{out}");
    assert!(out.contains(r#""ke":"Enter""#), "{out}");
    assert!(out.contains(r#""et":true"#), "{out}");
}

#[test]
fn import_meta_url_audio_image_and_fonts() {
    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><body><pre id="out"></pre><script type="module">
          const metaUrl = import.meta.url;
          const resolved = new URL("/assets/Login-123.js", metaUrl).href;
          const metaResolved = new URL(import.meta.resolve("/assets/Login-123.js")).href;
          const a = new Audio("ping.mp3");
          await a.play();
          const img = new Image(16, 24);
          await document.fonts.ready;
          document.getElementById("out").textContent = JSON.stringify({
            hasScheme: metaUrl.startsWith("https://example.org/"),
            resolved,
            metaResolved,
            audioPaused: a.paused,
            imgW: img.width,
            fontsOk: document.fonts.check("12px sans-serif"),
          });
        </script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(&mut doc, &mut client, "https://example.org/app/");
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let out = doc.text_content(doc.get_element_by_id_within(doc.root, "out").unwrap());
    assert!(out.contains(r#""hasScheme":true"#), "{out}");
    assert!(out.contains(r#""resolved":"https://example.org/assets/Login-123.js""#), "{out}");
    assert!(out.contains(r#""metaResolved":"https://example.org/assets/Login-123.js""#), "{out}");
    assert!(out.contains(r#""audioPaused":false"#), "{out}");
    assert!(out.contains(r#""imgW":16"#), "{out}");
    assert!(out.contains(r#""fontsOk":true"#), "{out}");

    // Verify console.error formats Error objects instead of JSON.stringify -> "{}".
    let mut err_rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut err_doc = parse_html(r#"<html><body><script>console.error("E:", new TypeError("real_console_err"));</script></body></html>"#);
    let _ = err_rt.execute_page_scripts(&mut err_doc, &mut client, "https://example.org/");
    let logs = err_rt.console_logs().join("\n");
    assert!(logs.contains("TypeError: real_console_err"), "logs={logs:?}");

    // Verify isSameNode / isEqualNode (used by Next.js updateHead on react.dev).
    let mut eq_rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut eq_doc = parse_html(
        r#"<html><body>
          <meta id="m1" name="desc" content="hi">
          <meta id="m2" name="desc" content="hi">
          <meta id="m3" name="desc" content="bye">
          <pre id="out"></pre>
          <script>
            const m1 = document.getElementById("m1");
            const m2 = document.getElementById("m2");
            const m3 = document.getElementById("m3");
            document.getElementById("out").textContent = JSON.stringify({
              same: m1.isSameNode(m1),
              notSame: !m1.isSameNode(m2),
              diffAttr: !m1.isEqualNode(m3),
              cloneEq: m1.isEqualNode(m1.cloneNode(true)),
            });
          </script>
        </body></html>"#,
    );
    let stats = eq_rt.execute_page_scripts(&mut eq_doc, &mut client, "https://example.org/");
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let eq_out = eq_doc.text_content(eq_doc.get_element_by_id_within(eq_doc.root, "out").unwrap());
    assert!(eq_out.contains(r#""same":true"#), "{eq_out}");
    assert!(eq_out.contains(r#""notSame":true"#), "{eq_out}");
    assert!(eq_out.contains(r#""diffAttr":true"#), "{eq_out}");
    assert!(eq_out.contains(r#""cloneEq":true"#), "{eq_out}");
}

#[test]
fn import_map_resolves_bare_and_prefix_specifiers() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let body = if req.contains("/pkg/add.js") {
                "export const add = (a, b) => a + b;"
            } else {
                "export const tag = 'IMPORTMAP_OK';"
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let mut rt = JsRuntime::new(JsConfig::default()).expect("init js runtime");
    let mut client = make_client(true);
    let mut doc = parse_html(
        r#"<html><head><script type="importmap">
          {
            "imports": {
              "my-tag": "/tag.js",
              "pkg/": "/pkg/"
            }
          }
        </script></head><body><pre id="out"></pre>
        <script type="module">
          import { tag } from "my-tag";
          import { add } from "pkg/add.js";
          document.getElementById("out").textContent = tag + ":" + add(20, 22);
        </script></body></html>"#,
    );
    let stats = rt.execute_page_scripts(
        &mut doc,
        &mut client,
        &format!("http://127.0.0.1:{}/index.html", addr.port()),
    );
    let _ = handle.join();
    assert_eq!(stats.scripts_failed, 0, "stats={stats:?}");
    let out = doc.text_content(doc.get_element_by_id_within(doc.root, "out").unwrap());
    assert_eq!(out, "IMPORTMAP_OK:42");
}
