//! Windows: resize edges for the frameless window that are easy to grab.
//!
//! The web pages fill the whole window, so the window never sees the mouse at its
//! edges and Windows' own resize hit-testing never runs. Here a thin invisible
//! child window sits above the pages, shaped to just the edge strips. Pointing
//! at it shows the resize cursor, and pressing on it starts a native resize of
//! the main window. It is hidden while the window is maximized.
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, CombineRgn, CreateRectRgn, DeleteObject, EndPaint, SetWindowRgn, PAINTSTRUCT, RGN_XOR};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetWindowRect, IsZoomed, LoadCursorW, PostMessageW, RegisterClassExW,
    SetCursor, SetWindowPos, ShowWindow, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
    HTTOPRIGHT, HWND_TOP, IDC_ARROW, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_PAINT,
    WM_SETCURSOR, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_NOACTIVATE,
};

static PARENT: AtomicIsize = AtomicIsize::new(0);
static EDGES: AtomicIsize = AtomicIsize::new(0);

/// Edge thickness in px at 100% scale: sides and bottom, and a thinner top
/// (it lies over the tab strip and the window buttons).
const SIDE: f64 = 6.0;
const TOP: f64 = 4.0;
/// How far along an edge from a corner a diagonal resize starts.
const CORNER: f64 = 16.0;

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut _)
}

fn sizes(parent: HWND) -> (i32, i32, i32) {
    let scale = (unsafe { GetDpiForWindow(parent) } as f64 / 96.0).max(1.0);
    let px = |v: f64| (v * scale).round() as i32;
    (px(SIDE), px(TOP), px(CORNER))
}

/// Create the edges for `parent` (the main window). Call once, after the webviews exist.
pub fn install(parent: isize) {
    unsafe {
        let Ok(module) = GetModuleHandleW(None) else { return };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(edges_proc),
            hInstance: module.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("WolfLiteResizeEdges"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let Ok(edges) = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("WolfLiteResizeEdges"),
            None,
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            hwnd(parent),
            None,
            module,
            None,
        ) else {
            return;
        };
        PARENT.store(parent, Ordering::Relaxed);
        EDGES.store(edges.0 as isize, Ordering::Relaxed);
    }
    update(false);
}

/// Fit the edges to the window's size and keep them above the pages (new tabs
/// are created on top). Hidden while maximized, and while `hidden` (a page is fullscreen).
pub fn update(hidden: bool) {
    let (parent, edges) = (PARENT.load(Ordering::Relaxed), EDGES.load(Ordering::Relaxed));
    if edges == 0 {
        return;
    }
    let (parent, edges) = (hwnd(parent), hwnd(edges));
    unsafe {
        if hidden || IsZoomed(parent).as_bool() {
            let _ = ShowWindow(edges, SW_HIDE);
            return;
        }
        let mut r = RECT::default();
        if GetClientRect(parent, &mut r).is_err() || r.right <= 0 || r.bottom <= 0 {
            return;
        }
        let (w, h) = (r.right, r.bottom);
        let (side, top, _) = sizes(parent);
        // The frame: the whole client area minus its middle.
        let outer = CreateRectRgn(0, 0, w, h);
        let inner = CreateRectRgn(side, top, (w - side).max(side), (h - side).max(top));
        CombineRgn(outer, outer, inner, RGN_XOR);
        let _ = DeleteObject(inner);
        SetWindowRgn(edges, outer, true); // the window owns the region now
        let _ = SetWindowPos(edges, HWND_TOP, 0, 0, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

/// Which resize a point on the edges means (screen coordinates).
fn hit(parent: HWND, x: i32, y: i32) -> u32 {
    let mut r = RECT::default();
    if unsafe { GetWindowRect(parent, &mut r) }.is_err() {
        return HTCLIENT;
    }
    let (side, top, corner) = sizes(parent);
    let (mut left, mut right) = (x < r.left + side, x >= r.right - side);
    let (mut up, mut down) = (y < r.top + top, y >= r.bottom - side);
    // Near a corner, an edge resizes diagonally.
    if left || right {
        up |= y < r.top + corner;
        down |= y >= r.bottom - corner;
    }
    if up || down {
        left |= x < r.left + corner;
        right |= x >= r.right - corner;
    }
    match (left, right, up, down) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    }
}

unsafe extern "system" fn edges_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let parent = hwnd(PARENT.load(Ordering::Relaxed));
    match msg {
        WM_NCHITTEST => {
            let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
            LRESULT(hit(parent, x, y) as isize)
        }
        WM_SETCURSOR => {
            let cursor = match (lp.0 & 0xFFFF) as u32 {
                HTLEFT | HTRIGHT => IDC_SIZEWE,
                HTTOP | HTBOTTOM => IDC_SIZENS,
                HTTOPLEFT | HTBOTTOMRIGHT => IDC_SIZENWSE,
                HTTOPRIGHT | HTBOTTOMLEFT => IDC_SIZENESW,
                _ => IDC_ARROW,
            };
            if let Ok(c) = LoadCursorW(None, cursor) {
                SetCursor(c);
            }
            LRESULT(1)
        }
        // Resize the main window, as if its own border had been pressed.
        WM_NCLBUTTONDOWN => {
            let _ = ReleaseCapture();
            let _ = PostMessageW(parent, WM_NCLBUTTONDOWN, wp, lp);
            LRESULT(0)
        }
        WM_NCLBUTTONDBLCLK => LRESULT(0),
        // Never take focus from the page, and draw nothing.
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(h, &mut ps);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, wp, lp),
    }
}
