use std::process::Command;

fn ppm_pixel(bytes: &[u8], x: u32, y: u32) -> (u8, u8, u8) {
    assert!(bytes.starts_with(b"P6\n"), "expected PPM P6 screenshot");
    let mut idx = 3usize;
    let parse_u32 = |bytes: &[u8], idx: &mut usize| -> u32 {
        while *idx < bytes.len() && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
        let start = *idx;
        while *idx < bytes.len() && bytes[*idx].is_ascii_digit() {
            *idx += 1;
        }
        std::str::from_utf8(&bytes[start..*idx])
            .unwrap()
            .parse()
            .unwrap()
    };
    let width = parse_u32(bytes, &mut idx);
    let height = parse_u32(bytes, &mut idx);
    let maxval = parse_u32(bytes, &mut idx);
    assert_eq!(maxval, 255);
    assert!(idx < bytes.len() && bytes[idx].is_ascii_whitespace());
    idx += 1;
    assert!(x < width && y < height);
    let offset = idx + ((y * width + x) as usize) * 3;
    (bytes[offset], bytes[offset + 1], bytes[offset + 2])
}

fn unique_tmp_path(name: &str) -> String {
    format!(
        "/tmp/bareweb_cli_shot_{}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        name
    )
}

const RED_PAGE: &str = "data:text/html,<html style='background:red'><body style='margin:0;background:red'><div style='width:160px;height:80px;background:red'></div></body></html>";

#[test]
fn default_screenshot_is_viewport_only_and_chrome_flag_draws_bar() {
    let clean_path = unique_tmp_path("clean.ppm");
    let chrome_path = unique_tmp_path("chrome.ppm");

    let clean = Command::new(env!("CARGO_BIN_EXE_bareweb"))
        .args([
            "--screenshot",
            &clean_path,
            "--viewport",
            "160x100",
            RED_PAGE,
        ])
        .output()
        .expect("run default screenshot");
    assert!(
        clean.status.success(),
        "default screenshot failed: {}",
        String::from_utf8_lossy(&clean.stderr)
    );
    let clean_bytes = std::fs::read(&clean_path).unwrap();
    assert_ne!(
        ppm_pixel(&clean_bytes, 0, 0),
        (240, 242, 245),
        "default --screenshot should start with the page, not the chrome bar"
    );
    assert_eq!(
        ppm_pixel(&clean_bytes, 80, 20),
        (255, 0, 0),
        "default --screenshot should paint page content near y=0"
    );

    let chrome = Command::new(env!("CARGO_BIN_EXE_bareweb"))
        .args([
            "--chrome",
            "--screenshot",
            &chrome_path,
            "--viewport",
            "160x100",
            RED_PAGE,
        ])
        .output()
        .expect("run chrome screenshot");
    assert!(
        chrome.status.success(),
        "chrome screenshot failed: {}",
        String::from_utf8_lossy(&chrome.stderr)
    );
    let chrome_bytes = std::fs::read(&chrome_path).unwrap();
    assert_eq!(
        ppm_pixel(&chrome_bytes, 0, 0),
        (240, 242, 245),
        "--chrome should draw the URL/TLS/blk bar at y=0"
    );
    assert_eq!(
        ppm_pixel(&chrome_bytes, 80, 54),
        (255, 0, 0),
        "page content should start below the 34px chrome bar"
    );

    let _ = std::fs::remove_file(&clean_path);
    let _ = std::fs::remove_file(&chrome_path);
}
