// Win32 side: turns the winit window into a per-pixel-alpha layered window and pushes
// each rendered frame to it with UpdateLayeredWindow. Fully transparent pixels let clicks
// through to the window below, so no hit-testing code is needed.
// Uses windows-sys 0.45 (pre-built import libs; the newer `windows` crate needs dlltool).
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

// Free the bitmap, DC and font with the window (visiting pets come and go all day).
impl Drop for Layered {
    fn drop(&mut self) {
        unsafe {
            if self.mem_dc != 0 {
                SelectObject(self.mem_dc, self.old);
                DeleteObject(self.dib);
                DeleteDC(self.mem_dc);
            }
            DeleteObject(self.font);
        }
    }
}

/// A right-click menu entry: item (id, label, checked), disabled label, separator, or submenu.
pub enum Mi {
    Item(u32, String, bool),
    Off(String),
    Sep,
    Sub(String, Vec<Mi>),
}

pub struct Layered {
    hwnd: HWND,
    mem_dc: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    pub w: i32,
    pub h: i32,
    font: HFONT,
}

/// Menu text: '&' is an accelerator marker in Win32 menus, and GDI menus draw colour emoji as broken boxes.
fn menu_text(s: &str) -> Vec<u16> {
    let t: String = s.chars().filter(|&c| (c as u32) < 0x2600 || c == '×').collect::<String>().replace('&', "&&");
    wide(&t.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Dark context menus: uxtheme's unnamed SetPreferredAppMode(ForceDark) (#135) + FlushMenuThemes (#136), Windows 10 1903+.
pub fn dark_menus() {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let ux = LoadLibraryW(wide("uxtheme.dll").as_ptr());
        if ux == 0 {
            return;
        }
        if let Some(f) = GetProcAddress(ux, 135usize as *const u8) {
            let set_mode: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2);
        }
        if let Some(f) = GetProcAddress(ux, 136usize as *const u8) {
            let flush: extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

impl Layered {
    pub fn new(hwnd: isize, w: i32, h: i32, dpi_scale: f32) -> Self {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST) as isize);
            let face = wide("Segoe UI");
            let font = CreateFontW(
                (-15.0 * dpi_scale) as i32, 0, 0, 0, 600, 0, 0, 0,
                DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, ANTIALIASED_QUALITY as u32,
                0, face.as_ptr(),
            );
            let mut l = Layered { hwnd, mem_dc: 0, dib: 0, old: 0, bits: std::ptr::null_mut(), w: 0, h: 0, font };
            l.resize(w, h);
            l
        }
    }

    pub fn resize(&mut self, w: i32, h: i32) {
        unsafe {
            if self.mem_dc != 0 {
                SelectObject(self.mem_dc, self.old);
                DeleteObject(self.dib);
                DeleteDC(self.mem_dc);
            }
            let screen = GetDC(0);
            self.mem_dc = CreateCompatibleDC(screen);
            ReleaseDC(0, screen);
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = w;
            bmi.bmiHeader.biHeight = h; // bottom-up rows, same as OpenGL, so frames are read straight into it
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB as i32;
            let mut bits = std::ptr::null_mut();
            self.dib = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, 0, 0);
            assert!(self.dib != 0, "CreateDIBSection failed");
            self.bits = bits as *mut u8;
            self.old = SelectObject(self.mem_dc, self.dib);
            SelectObject(self.mem_dc, self.font);
            self.w = w;
            self.h = h;
        }
    }

    /// Premultiplied BGRA pixels, w*h*4, BOTTOM row first.
    pub fn pixels(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h * 4) as usize) }
    }

    /// Speech bubble at the top of the window: drawn opaque so GDI text works on it.
    pub fn draw_bubble(&mut self, text: &str, sub: &str, scale: f32) {
        if text.is_empty() {
            return;
        }
        let pad = (10.0 * scale) as i32;
        let (w, h) = (self.w, self.h);
        let bw = w - pad * 2;
        let bh = (if sub.is_empty() { 44.0 } else { 62.0 } * scale) as i32;
        let (x0, y0) = (pad, pad);
        let r = (14.0 * scale) as i32;
        let border = (2.0 * scale).max(1.0) as i32;
        let px = self.pixels();
        for y in y0..(y0 + bh).min(h) {
            for x in x0..(x0 + bw).min(w) {
                let cx = (x - x0).min(x0 + bw - 1 - x);
                let cy = (y - y0).min(y0 + bh - 1 - y);
                let inside = |d: i32| {
                    if cx >= r || cy >= r {
                        return true;
                    }
                    let (dx, dy) = (r - cx, r - cy);
                    dx * dx + dy * dy <= (r - d) * (r - d)
                };
                if !inside(0) {
                    continue;
                }
                let edge = !inside(border) || cx < border || cy < border;
                let i = (((h - 1 - y) * w + x) * 4) as usize;
                let (b, g, rr) = if edge { (0x2f, 0x26, 0x1d) } else { (0xff, 0xff, 0xff) };
                px[i] = b;
                px[i + 1] = g;
                px[i + 2] = rr;
                px[i + 3] = 255;
            }
        }
        unsafe {
            SetBkMode(self.mem_dc, TRANSPARENT as u32);
            let mut rc = RECT { left: x0 + pad, top: y0 + (6.0 * scale) as i32, right: x0 + bw - pad, bottom: y0 + bh };
            if !sub.is_empty() {
                SetTextColor(self.mem_dc, 0x0080_8080);
                let mut s = wide(sub);
                DrawTextW(self.mem_dc, s.as_mut_ptr(), -1, &mut rc, DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                rc.top += (18.0 * scale) as i32;
            }
            SetTextColor(self.mem_dc, 0x0024_1d1d);
            let mut t = wide(text);
            DrawTextW(self.mem_dc, t.as_mut_ptr(), -1, &mut rc, DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_NOPREFIX);
        }
        // GDI clears alpha where it draws; the bubble is opaque, so restore it.
        let px = self.pixels();
        for y in y0..(y0 + bh).min(h) {
            for x in x0..(x0 + bw).min(w) {
                let i = (((h - 1 - y) * w + x) * 4) as usize;
                if px[i + 3] == 0 && (px[i] | px[i + 1] | px[i + 2]) != 0 {
                    px[i + 3] = 255;
                }
            }
        }
    }

    pub fn present(&self, x: i32, y: i32) {
        unsafe {
            let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let dst = POINT { x, y };
            let size = SIZE { cx: self.w, cy: self.h };
            let src = POINT { x: 0, y: 0 };
            let ok = UpdateLayeredWindow(self.hwnd, 0, &dst, &size, self.mem_dc, &src, 0, &blend, ULW_ALPHA);
            if std::env::var("GIGGLES_DEBUG").is_ok() {
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetWindowRect(self.hwnd, &mut r);
                eprintln!("[present] hwnd {} ok {} wanted {}x{} at {},{} -> window {}x{} at {},{}", self.hwnd, ok, self.w, self.h, x, y, r.right - r.left, r.bottom - r.top, r.left, r.top);
            }
        }
    }

    pub fn show(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// Right-click menu (with submenus). Returns the chosen item id (0 = dismissed).
    pub fn menu(&self, items: &[Mi]) -> u32 {
        unsafe fn fill(menu: HMENU, items: &[Mi]) {
            for it in items {
                match it {
                    Mi::Sep => unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()) },
                    Mi::Off(label) => unsafe { AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, menu_text(label).as_ptr()) },
                    Mi::Item(id, label, checked) => unsafe { AppendMenuW(menu, if *checked { MF_STRING | MF_CHECKED } else { MF_STRING }, *id as usize, menu_text(label).as_ptr()) },
                    Mi::Sub(label, sub) => unsafe {
                        let m = CreatePopupMenu();
                        fill(m, sub);
                        AppendMenuW(menu, MF_STRING | MF_POPUP, m as usize, menu_text(label).as_ptr())
                    },
                };
            }
        }
        unsafe {
            let menu = CreatePopupMenu();
            fill(menu, items);
            let (x, y) = cursor();
            SetForegroundWindow(self.hwnd); // so the menu closes when clicking elsewhere
            let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, self.hwnd, std::ptr::null());
            DestroyMenu(menu); // also destroys the submenus
            id as u32
        }
    }
}

pub fn cursor() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

fn monitor_work(m: HMONITOR) -> Option<RECT> {
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        (GetMonitorInfoW(m, &mut mi) != 0).then_some(mi.rcWork)
    }
}

/// Work area (screen minus taskbar) of the monitor under a point.
pub fn work_area(x: i32, y: i32) -> RECT {
    let m = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_work(m).unwrap_or(RECT { left: 0, top: 0, right: 1920, bottom: 1040 })
}

pub fn dpi_scale(hwnd: isize) -> f32 {
    let d = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
    if d == 0 { 1.0 } else { d as f32 / 96.0 }
}
