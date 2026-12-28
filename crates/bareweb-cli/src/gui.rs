//! Graphical `--gui` preview: software chrome with Back/Forward, URL bar,
//! loading indicator, wheel scrolling, and text-input editing.
//! X11 is loaded at runtime via `dlopen` so default CI builds stay dependency-free.

#[cfg(target_os = "linux")]
use std::ffi::{CStr, CString};
#[cfg(target_os = "linux")]
use std::os::raw::{c_char, c_int, c_uint, c_ulong, c_void};

use bareweb_agent::BrowserSession;
use bareweb_dom::{set_input_value, Color, NodeId};
use bareweb_layout::{render_layout, Framebuffer, CHROME_BAR_HEIGHT};

const BTN: i32 = 28;
const URL_PAD: i32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeHit {
    Back,
    Forward,
    Url,
    Page,
}

#[derive(Debug, Clone)]
pub struct InputEditor {
    pub node: NodeId,
    pub value: String,
    pub cursor: usize,
}

impl InputEditor {
    pub fn new(node: NodeId, value: String) -> Self {
        let cursor = value.chars().count();
        Self {
            node,
            value,
            cursor,
        }
    }

    pub fn insert(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        let mut chars: Vec<char> = self.value.chars().collect();
        let idx = self.cursor.min(chars.len());
        chars.insert(idx, ch);
        self.cursor = idx + 1;
        self.value = chars.into_iter().collect();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let mut chars: Vec<char> = self.value.chars().collect();
        chars.remove(self.cursor - 1);
        self.cursor -= 1;
        self.value = chars.into_iter().collect();
    }

    pub fn display_with_caret(&self) -> String {
        let mut chars: Vec<char> = self.value.chars().collect();
        let idx = self.cursor.min(chars.len());
        chars.insert(idx, '|');
        chars.into_iter().collect()
    }
}

pub fn clamp_scroll(scroll_y: i32, content_height: u32, viewport_height: u32) -> i32 {
    let max = content_height.saturating_sub(viewport_height) as i32;
    scroll_y.clamp(0, max.max(0))
}

pub fn chrome_hit(x: i32, y: i32, width: i32) -> ChromeHit {
    if y < 0 || y >= CHROME_BAR_HEIGHT as i32 {
        return ChromeHit::Page;
    }
    if x >= 6 && x < 6 + BTN {
        return ChromeHit::Back;
    }
    if x >= 6 + BTN + 4 && x < 6 + BTN + 4 + BTN {
        return ChromeHit::Forward;
    }
    let url_x = 6 + BTN + 4 + BTN + 8;
    if x >= url_x && x < width - 8 {
        return ChromeHit::Url;
    }
    ChromeHit::Page
}

pub fn draw_gui_chrome(
    fb: &mut Framebuffer,
    url: &str,
    status: &str,
    loading: bool,
    can_back: bool,
    can_forward: bool,
) {
    let w = fb.width as i32;
    let bar_h = CHROME_BAR_HEIGHT as i32;
    let bar_bg = Color { r: 240, g: 242, b: 245, a: 255 };
    let border = Color { r: 196, g: 202, b: 210, a: 255 };
    let field_bg = Color { r: 255, g: 255, b: 255, a: 255 };
    let text_fg = Color { r: 30, g: 34, b: 40, a: 255 };
    let muted = Color { r: 120, g: 126, b: 136, a: 255 };
    let btn_bg = Color { r: 226, g: 230, b: 236, a: 255 };

    fb.fill_rect(0, 0, w, bar_h, bar_bg);
    fb.fill_rect(0, bar_h - 1, w, 1, border);

    let back_x = 6;
    let fwd_x = 6 + BTN + 4;
    fb.fill_rect(back_x, 4, BTN, 26, btn_bg);
    fb.draw_rect_outline(back_x, 4, BTN, 26, border);
    fb.draw_text(back_x + 10, 8, "<", if can_back { text_fg } else { muted }, 1);

    fb.fill_rect(fwd_x, 4, BTN, 26, btn_bg);
    fb.draw_rect_outline(fwd_x, 4, BTN, 26, border);
    fb.draw_text(fwd_x + 10, 8, ">", if can_forward { text_fg } else { muted }, 1);

    let url_x = fwd_x + BTN + 8;
    let url_w = (w - url_x - 8).max(16);
    fb.fill_rect(url_x, 4, url_w, 26, field_bg);
    fb.draw_rect_outline(url_x, 4, url_w, 26, border);
    let shown = if loading {
        format!("Loading…  {}", url)
    } else if status.is_empty() {
        url.to_string()
    } else {
        format!("{}  [{}]", url, status)
    };
    let max_chars = ((url_w - URL_PAD * 2) / 8).max(0) as usize;
    let clipped: String = shown.chars().take(max_chars).collect();
    fb.draw_text(url_x + URL_PAD, 8, &clipped, text_fg, 1);

    if loading {
        // Indeterminate bar under the chrome.
        fb.fill_rect(0, bar_h - 3, (w / 3).max(24), 2, Color { r: 16, g: 82, b: 196, a: 255 });
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run_gui(_session: &mut BrowserSession, _initial_url: Option<&str>) -> Result<(), String> {
    Err("--gui (X11) is only supported on Linux builds".to_string())
}

#[cfg(target_os = "linux")]
pub fn run_gui(session: &mut BrowserSession, initial_url: Option<&str>) -> Result<(), String> {
    let mut gui = match X11Gui::open(session.viewport.0, session.viewport.1 + CHROME_BAR_HEIGHT) {
        Ok(g) => g,
        Err(e) => {
            eprintln!(
                "bareweb: --gui could not open an X11 window ({e}).\n\
                 Continuing in interactive terminal mode."
            );
            return Err(e);
        }
    };

    let mut state = GuiState {
        scroll_y: 0,
        url_draft: initial_url.unwrap_or("").to_string(),
        url_focus: false,
        loading: false,
        status: String::new(),
        editor: None,
    };

    if let Some(url) = initial_url {
        state.loading = true;
        gui.present(session, &state)?;
        match session.navigate(url) {
            Ok(_) => {
                state.url_draft = session.current_url.clone();
                state.status = format!("{}", session.current_status);
            }
            Err(e) => state.status = format!("error: {e}"),
        }
        state.loading = false;
        let _ = session.ensure_layout();
    }

    loop {
        gui.present(session, &state)?;
        let Some(ev) = gui.next_event()? else {
            break;
        };
        match ev {
            GuiEvent::Quit => break,
            GuiEvent::Wheel(delta) => {
                let view_h = session.viewport.1;
                let content = session
                    .layout
                    .as_ref()
                    .map(|l| l.content_height)
                    .unwrap_or(view_h);
                state.scroll_y = clamp_scroll(state.scroll_y + delta, content, view_h);
            }
            GuiEvent::Click { x, y } => {
                handle_click(session, &mut state, x, y, gui.width as i32)?;
            }
            GuiEvent::Key(key) => {
                if handle_key(session, &mut state, key)? {
                    break;
                }
            }
            GuiEvent::Resize { w, h } => {
                let page_h = h.saturating_sub(CHROME_BAR_HEIGHT).max(1);
                session.viewport = (w.max(1), page_h);
                session.layout = None;
                let _ = session.ensure_layout();
            }
        }
    }
    Ok(())
}

struct GuiState {
    scroll_y: i32,
    url_draft: String,
    url_focus: bool,
    loading: bool,
    status: String,
    editor: Option<InputEditor>,
}

fn handle_click(
    session: &mut BrowserSession,
    state: &mut GuiState,
    x: i32,
    y: i32,
    width: i32,
) -> Result<(), String> {
    match chrome_hit(x, y, width) {
        ChromeHit::Back => {
            state.url_focus = false;
            state.editor = None;
            state.loading = true;
            if session.back().is_ok() {
                state.url_draft = session.current_url.clone();
                state.status = format!("{}", session.current_status);
                state.scroll_y = 0;
                session.layout = None;
                let _ = session.ensure_layout();
            }
            state.loading = false;
        }
        ChromeHit::Forward => {
            state.url_focus = false;
            state.editor = None;
            state.loading = true;
            if session.forward().is_ok() {
                state.url_draft = session.current_url.clone();
                state.status = format!("{}", session.current_status);
                state.scroll_y = 0;
                session.layout = None;
                let _ = session.ensure_layout();
            }
            state.loading = false;
        }
        ChromeHit::Url => {
            state.url_focus = true;
            state.editor = None;
        }
        ChromeHit::Page => {
            state.url_focus = false;
            let page_y = y - CHROME_BAR_HEIGHT as i32;
            let _ = session.ensure_layout();
            let hit = session
                .layout
                .as_ref()
                .and_then(|l| l.hit_test(x, page_y, state.scroll_y));
            if let Some(node) = hit {
                if is_text_input(session, node) {
                    let value = current_input_value(session, node);
                    state.editor = Some(InputEditor::new(node, value));
                } else {
                    state.editor = None;
                    activate_node(session, node)?;
                    state.url_draft = session.current_url.clone();
                    state.status = format!("{}", session.current_status);
                    state.scroll_y = 0;
                }
            } else {
                state.editor = None;
            }
        }
    }
    Ok(())
}

fn handle_key(session: &mut BrowserSession, state: &mut GuiState, key: GuiKey) -> Result<bool, String> {
    match key {
        GuiKey::Quit => {
            if state.url_focus {
                state.url_draft.push('q');
            } else if let Some(ed) = state.editor.as_mut() {
                ed.insert('q');
                commit_editor(session, ed);
            } else {
                return Ok(true);
            }
        }
        GuiKey::Escape => {
            state.url_focus = false;
            state.editor = None;
        }
        GuiKey::Backspace => {
            if state.url_focus {
                state.url_draft.pop();
            } else if let Some(ed) = state.editor.as_mut() {
                ed.backspace();
                commit_editor(session, ed);
            }
        }
        GuiKey::Enter => {
            if state.url_focus {
                let url = state.url_draft.clone();
                state.loading = true;
                match session.navigate(&url) {
                    Ok(_) => {
                        state.url_draft = session.current_url.clone();
                        state.status = format!("{}", session.current_status);
                        state.scroll_y = 0;
                        session.layout = None;
                        let _ = session.ensure_layout();
                    }
                    Err(e) => state.status = format!("error: {e}"),
                }
                state.loading = false;
                state.url_focus = false;
            } else if let Some(ed) = state.editor.as_ref() {
                commit_editor(session, ed);
                // Enter in a field submits the nearest form when possible.
                if let Some(snap) = session.snapshot.as_ref() {
                    if let Some(el) = snap.elements.iter().find(|e| e.node_id == ed.node) {
                        let _ = session.submit_ref(el.ref_id);
                        state.url_draft = session.current_url.clone();
                        state.scroll_y = 0;
                        session.layout = None;
                        let _ = session.ensure_layout();
                    }
                }
                state.editor = None;
            }
        }
        GuiKey::Char(ch) => {
            if state.url_focus {
                state.url_draft.push(ch);
            } else if let Some(ed) = state.editor.as_mut() {
                ed.insert(ch);
                commit_editor(session, ed);
            }
        }
        GuiKey::Scroll(delta) => {
            let view_h = session.viewport.1;
            let content = session
                .layout
                .as_ref()
                .map(|l| l.content_height)
                .unwrap_or(view_h);
            state.scroll_y = clamp_scroll(state.scroll_y + delta, content, view_h);
        }
    }
    Ok(false)
}

fn commit_editor(session: &mut BrowserSession, ed: &InputEditor) {
    if let Some(doc) = session.doc.as_mut() {
        set_input_value(doc, ed.node, &ed.value);
    }
    session.layout = None;
    let _ = session.ensure_layout();
}

fn is_text_input(session: &BrowserSession, node: NodeId) -> bool {
    let Some(doc) = session.doc.as_ref() else {
        return false;
    };
    match doc.tag(node) {
        Some("textarea") => true,
        Some("input") => {
            let t = doc.attr(node, "type").unwrap_or("text").to_ascii_lowercase();
            !matches!(
                t.as_str(),
                "hidden" | "submit" | "button" | "reset" | "checkbox" | "radio" | "image"
            )
        }
        _ => false,
    }
}

fn current_input_value(session: &BrowserSession, node: NodeId) -> String {
    let Some(doc) = session.doc.as_ref() else {
        return String::new();
    };
    if doc.tag(node) == Some("textarea") {
        doc.text_content(node)
    } else {
        doc.attr(node, "value").unwrap_or("").to_string()
    }
}

fn activate_node(session: &mut BrowserSession, node: NodeId) -> Result<(), String> {
    if let Some(snap) = session.snapshot.as_ref() {
        if let Some(el) = snap.elements.iter().find(|e| e.node_id == node) {
            session
                .click_ref(el.ref_id)
                .map_err(|e| e.to_string())?;
            session.layout = None;
            let _ = session.ensure_layout();
            return Ok(());
        }
    }
    // Walk up to a containing link.
    if let Some(doc) = session.doc.as_ref() {
        let mut cur = Some(node);
        while let Some(id) = cur {
            if doc.tag(id) == Some("a") {
                if let Some(snap) = session.snapshot.as_ref() {
                    if let Some(el) = snap.elements.iter().find(|e| e.node_id == id) {
                        let ref_id = el.ref_id;
                        session.click_ref(ref_id).map_err(|e| e.to_string())?;
                        session.layout = None;
                        let _ = session.ensure_layout();
                        return Ok(());
                    }
                }
                break;
            }
            cur = doc.get(id).and_then(|n| n.parent);
        }
    }
    Ok(())
}

enum GuiEvent {
    Quit,
    Wheel(i32),
    Click { x: i32, y: i32 },
    Key(GuiKey),
    Resize { w: u32, h: u32 },
}

enum GuiKey {
    Quit,
    Escape,
    Backspace,
    Enter,
    Char(char),
    Scroll(i32),
}

#[cfg(target_os = "linux")]
struct X11Gui {
    lib: *mut c_void,
    display: *mut c_void,
    window: c_ulong,
    gc: *mut c_void,
    width: u32,
    height: u32,
    x_close_display: unsafe extern "C" fn(*mut c_void) -> c_int,
    x_default_screen: unsafe extern "C" fn(*mut c_void) -> c_int,
    x_root_window: unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong,
    x_black_pixel: unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong,
    x_white_pixel: unsafe extern "C" fn(*mut c_void, c_int) -> c_ulong,
    x_create_simple_window: unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_uint,
        c_ulong,
        c_ulong,
    ) -> c_ulong,
    x_map_window: unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int,
    x_select_input: unsafe extern "C" fn(*mut c_void, c_ulong, CLong) -> c_int,
    x_store_name: unsafe extern "C" fn(*mut c_void, c_ulong, *const c_char) -> c_int,
    x_create_gc: unsafe extern "C" fn(*mut c_void, c_ulong, c_ulong, *mut c_void) -> *mut c_void,
    x_next_event: unsafe extern "C" fn(*mut c_void, *mut XEvent) -> c_int,
    x_put_image: unsafe extern "C" fn(
        *mut c_void,
        c_ulong,
        *mut c_void,
        *mut XImage,
        c_int,
        c_int,
        c_int,
        c_int,
        c_uint,
        c_uint,
    ) -> c_int,
    x_flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    x_lookup_string: unsafe extern "C" fn(
        *mut XKeyEvent,
        *mut c_char,
        c_int,
        *mut c_ulong,
        *mut c_void,
    ) -> c_int,
    x_default_visual: unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_void,
    x_default_depth: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
}

// XEvent is a large union; 192 bytes is enough for the X11 ABI on LP64.
#[cfg(target_os = "linux")]
#[repr(C)]
struct XEvent {
    type_: c_int,
    pad: [u8; 188],
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct XKeyEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut c_void,
    window: c_ulong,
    root: c_ulong,
    subwindow: c_ulong,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    keycode: c_uint,
    same_screen: c_int,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct XImage {
    width: c_int,
    height: c_int,
    xoffset: c_int,
    format: c_int,
    data: *mut c_char,
    byte_order: c_int,
    bitmap_unit: c_int,
    bitmap_bit_order: c_int,
    bitmap_pad: c_int,
    depth: c_int,
    bytes_per_line: c_int,
    bits_per_pixel: c_int,
    red_mask: c_ulong,
    green_mask: c_ulong,
    blue_mask: c_ulong,
    obdata: *mut c_void,
    f: XImageFuncs,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct XImageFuncs {
    create_image: *mut c_void,
    destroy_image: Option<unsafe extern "C" fn(*mut XImage) -> c_int>,
    get_pixel: *mut c_void,
    put_pixel: *mut c_void,
    sub_image: *mut c_void,
    add_pixel: *mut c_void,
}

#[cfg(target_os = "linux")]
type CLong = i64;

#[cfg(target_os = "linux")]
#[link(name = "dl")]
extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
}

#[cfg(target_os = "linux")]
const RTLD_LAZY: c_int = 1;
#[cfg(target_os = "linux")]
const BUTTON_PRESS: c_int = 4;
#[cfg(target_os = "linux")]
const EXPOSE: c_int = 12;
#[cfg(target_os = "linux")]
const KEY_PRESS: c_int = 2;
#[cfg(target_os = "linux")]
const CONFIGURE_NOTIFY: c_int = 22;
#[cfg(target_os = "linux")]
const CLIENT_MESSAGE: c_int = 33;

#[cfg(target_os = "linux")]
impl X11Gui {
    fn open(width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let lib_name = CString::new("libX11.so.6").unwrap();
            let lib = dlopen(lib_name.as_ptr(), RTLD_LAZY);
            if lib.is_null() {
                return Err("libX11.so.6 not found".into());
            }
            macro_rules! sym {
                ($name:expr) => {{
                    let cname = CString::new($name).unwrap();
                    let p = dlsym(lib, cname.as_ptr());
                    if p.is_null() {
                        dlclose(lib);
                        return Err(format!("missing X11 symbol {}", $name));
                    }
                    std::mem::transmute(p)
                }};
            }
            let x_open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void =
                sym!("XOpenDisplay");
            let display = x_open_display(std::ptr::null());
            if display.is_null() {
                dlclose(lib);
                return Err("XOpenDisplay failed (is DISPLAY set?)".into());
            }
            let mut gui = Self {
                lib,
                display,
                window: 0,
                gc: std::ptr::null_mut(),
                width: width.max(320),
                height: height.max(240),
                x_close_display: sym!("XCloseDisplay"),
                x_default_screen: sym!("XDefaultScreen"),
                x_root_window: sym!("XRootWindow"),
                x_black_pixel: sym!("XBlackPixel"),
                x_white_pixel: sym!("XWhitePixel"),
                x_create_simple_window: sym!("XCreateSimpleWindow"),
                x_map_window: sym!("XMapWindow"),
                x_select_input: sym!("XSelectInput"),
                x_store_name: sym!("XStoreName"),
                x_create_gc: sym!("XCreateGC"),
                x_next_event: sym!("XNextEvent"),
                x_put_image: sym!("XPutImage"),
                x_flush: sym!("XFlush"),
                x_lookup_string: sym!("XLookupString"),
                x_default_visual: sym!("XDefaultVisual"),
                x_default_depth: sym!("XDefaultDepth"),
            };
            let screen = (gui.x_default_screen)(gui.display);
            let root = (gui.x_root_window)(gui.display, screen);
            let black = (gui.x_black_pixel)(gui.display, screen);
            let white = (gui.x_white_pixel)(gui.display, screen);
            gui.window = (gui.x_create_simple_window)(
                gui.display,
                root,
                40,
                40,
                gui.width,
                gui.height,
                1,
                black,
                white,
            );
            let mask: CLong = (1 << 0) // KeyPress
                | (1 << 2) // ButtonPress
                | (1 << 15) // Exposure
                | (1 << 17); // StructureNotify
            (gui.x_select_input)(gui.display, gui.window, mask);
            let title = CString::new("bareweb").unwrap();
            (gui.x_store_name)(gui.display, gui.window, title.as_ptr());
            (gui.x_map_window)(gui.display, gui.window);
            gui.gc = (gui.x_create_gc)(gui.display, gui.window, 0, std::ptr::null_mut());
            (gui.x_flush)(gui.display);
            Ok(gui)
        }
    }

    fn present(&mut self, session: &mut BrowserSession, state: &GuiState) -> Result<(), String> {
        let _ = session.ensure_layout();
        let page_h = self.height.saturating_sub(CHROME_BAR_HEIGHT).max(1);
        let white = Color {
            r: 255,
            g: 255,
            b: 255,
            a: 255,
        };
        let mut fb = if let Some(layout) = session.layout.as_ref() {
            let page = render_layout(layout, state.scroll_y, white);
            // Composite page under chrome.
            let mut full = Framebuffer::new(self.width, self.height);
            full.clear(white);
            blit_into(&mut full, &page, 0, CHROME_BAR_HEIGHT as i32);
            let _ = page_h;
            full
        } else {
            let mut full = Framebuffer::new(self.width, self.height);
            full.clear(white);
            full
        };
        let can_back = session.history_idx.map(|i| i > 0).unwrap_or(false);
        let can_forward = session
            .history_idx
            .map(|i| i + 1 < session.history.len())
            .unwrap_or(false);
        let url = if state.url_focus {
            format!("{}|", state.url_draft)
        } else if let Some(ed) = &state.editor {
            format!("{}   [{}]", state.url_draft, ed.display_with_caret())
        } else {
            state.url_draft.clone()
        };
        draw_gui_chrome(
            &mut fb,
            &url,
            &state.status,
            state.loading,
            can_back,
            can_forward,
        );
        self.blit_framebuffer(&fb);
        Ok(())
    }

    fn blit_framebuffer(&mut self, fb: &Framebuffer) {
        unsafe {
            let screen = (self.x_default_screen)(self.display);
            let depth = (self.x_default_depth)(self.display, screen);
            let visual = (self.x_default_visual)(self.display, screen);
            // Convert RGBA to 32-bit BGRA/XRGB which most TrueColor visuals use.
            let mut buf = vec![0u8; (fb.width * fb.height * 4) as usize];
            for i in 0..(fb.width * fb.height) as usize {
                let s = i * 4;
                buf[s] = fb.pixels[s + 2];
                buf[s + 1] = fb.pixels[s + 1];
                buf[s + 2] = fb.pixels[s];
                buf[s + 3] = 0;
            }
            let xcreate: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                c_uint,
                c_int,
                c_int,
                *mut c_char,
                c_uint,
                c_uint,
                c_int,
                c_int,
            ) -> *mut XImage = {
                let cname = CString::new("XCreateImage").unwrap();
                let p = dlsym(self.lib, cname.as_ptr());
                if p.is_null() {
                    return;
                }
                std::mem::transmute(p)
            };
            let image = xcreate(
                self.display,
                visual,
                depth as c_uint,
                2, // ZPixmap
                0,
                buf.as_mut_ptr() as *mut c_char,
                fb.width,
                fb.height,
                32,
                0,
            );
            if image.is_null() {
                return;
            }
            (self.x_put_image)(
                self.display,
                self.window,
                self.gc,
                image,
                0,
                0,
                0,
                0,
                fb.width,
                fb.height,
            );
            // Prevent XDestroyImage from freeing our buffer.
            (*image).data = std::ptr::null_mut();
            if let Some(destroy) = (*image).f.destroy_image {
                destroy(image);
            }
            (self.x_flush)(self.display);
        }
    }

    fn next_event(&mut self) -> Result<Option<GuiEvent>, String> {
        unsafe {
            let mut ev = XEvent {
                type_: 0,
                pad: [0; 188],
            };
            (self.x_next_event)(self.display, &mut ev);
            match ev.type_ {
                EXPOSE | CONFIGURE_NOTIFY => {
                    if ev.type_ == CONFIGURE_NOTIFY {
                        // width/height sit at a stable offset in XConfigureEvent on LP64.
                        let ptr = &ev as *const XEvent as *const u8;
                        let w = *(ptr.add(56) as *const c_int);
                        let h = *(ptr.add(60) as *const c_int);
                        if w > 0 && h > 0 {
                            self.width = w as u32;
                            self.height = h as u32;
                            return Ok(Some(GuiEvent::Resize {
                                w: self.width,
                                h: self.height,
                            }));
                        }
                    }
                    Ok(Some(GuiEvent::Resize {
                        w: self.width,
                        h: self.height,
                    }))
                }
                BUTTON_PRESS => {
                    let ptr = &ev as *const XEvent as *const u8;
                    let button = *(ptr.add(84) as *const c_uint);
                    let x = *(ptr.add(64) as *const c_int);
                    let y = *(ptr.add(68) as *const c_int);
                    if button == 4 {
                        Ok(Some(GuiEvent::Wheel(-48)))
                    } else if button == 5 {
                        Ok(Some(GuiEvent::Wheel(48)))
                    } else {
                        Ok(Some(GuiEvent::Click { x, y }))
                    }
                }
                KEY_PRESS => {
                    let mut key_ev = std::ptr::read(&ev as *const XEvent as *const XKeyEvent);
                    let mut buf = [0 as c_char; 8];
                    let mut keysym: c_ulong = 0;
                    let n = (self.x_lookup_string)(
                        &mut key_ev,
                        buf.as_mut_ptr(),
                        8,
                        &mut keysym,
                        std::ptr::null_mut(),
                    );
                    // XK_BackSpace 0xff08, Return 0xff0d, Escape 0xff1b, q handled as char
                    if keysym == 0xff08 {
                        return Ok(Some(GuiEvent::Key(GuiKey::Backspace)));
                    }
                    if keysym == 0xff0d {
                        return Ok(Some(GuiEvent::Key(GuiKey::Enter)));
                    }
                    if keysym == 0xff1b {
                        return Ok(Some(GuiEvent::Key(GuiKey::Escape)));
                    }
                    if keysym == 0xff52 {
                        return Ok(Some(GuiEvent::Key(GuiKey::Scroll(-48))));
                    }
                    if keysym == 0xff54 {
                        return Ok(Some(GuiEvent::Key(GuiKey::Scroll(48))));
                    }
                    if n > 0 {
                        let s = CStr::from_ptr(buf.as_ptr()).to_string_lossy();
                        if let Some(ch) = s.chars().next() {
                            if ch == 'q' && key_ev.state == 0 {
                                return Ok(Some(GuiEvent::Key(GuiKey::Quit)));
                            }
                            return Ok(Some(GuiEvent::Key(GuiKey::Char(ch))));
                        }
                    }
                    Ok(Some(GuiEvent::Resize {
                        w: self.width,
                        h: self.height,
                    }))
                }
                CLIENT_MESSAGE => Ok(Some(GuiEvent::Quit)),
                _ => Ok(Some(GuiEvent::Resize {
                    w: self.width,
                    h: self.height,
                })),
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for X11Gui {
    fn drop(&mut self) {
        unsafe {
            if !self.display.is_null() {
                (self.x_close_display)(self.display);
            }
            if !self.lib.is_null() {
                dlclose(self.lib);
            }
        }
    }
}

fn blit_into(dst: &mut Framebuffer, src: &Framebuffer, dx: i32, dy: i32) {
    for y in 0..src.height as i32 {
        for x in 0..src.width as i32 {
            if let Some(px) = src.get_pixel(x, y) {
                dst.set_pixel(dx + x, dy + y, px);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bareweb_dom::NodeId;

    #[test]
    fn chrome_hit_targets_back_forward_and_url() {
        assert_eq!(chrome_hit(10, 10, 800), ChromeHit::Back);
        assert_eq!(chrome_hit(42, 10, 800), ChromeHit::Forward);
        assert_eq!(chrome_hit(120, 10, 800), ChromeHit::Url);
        assert_eq!(chrome_hit(20, 80, 800), ChromeHit::Page);
    }

    #[test]
    fn wheel_scroll_clamps_to_document_height() {
        assert_eq!(clamp_scroll(-20, 1000, 400), 0);
        assert_eq!(clamp_scroll(50, 1000, 400), 50);
        assert_eq!(clamp_scroll(900, 1000, 400), 600);
        assert_eq!(clamp_scroll(10, 200, 400), 0);
    }

    #[test]
    fn input_editor_insert_backspace_and_caret() {
        let mut ed = InputEditor::new(NodeId(1), "ab".into());
        ed.insert('c');
        assert_eq!(ed.value, "abc");
        ed.backspace();
        assert_eq!(ed.value, "ab");
        assert!(ed.display_with_caret().ends_with('|'));
        ed.insert('\n');
        assert_eq!(ed.value, "ab");
    }

    #[test]
    fn gui_chrome_draws_back_forward_and_loading() {
        let mut fb = Framebuffer::new(640, 80);
        draw_gui_chrome(&mut fb, "https://example.org", "200", true, true, false);
        // Back button fill is non-white.
        let p = fb.get_pixel(10, 10).unwrap();
        assert!(p.r < 250 || p.g < 250);
        // Loading bar near the bottom of the chrome.
        let bar = fb.get_pixel(8, CHROME_BAR_HEIGHT as i32 - 3).unwrap();
        assert!(bar.b > bar.r, "loading indicator should be blue-ish, got {:?}", bar);
    }
}
