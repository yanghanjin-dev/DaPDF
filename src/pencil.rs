use super::*;
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const COLORS: [u32; 30] = [
    0x151515, 0x515151, 0x808080, 0xA4A4A4, 0xD0D0D0, 0xFFFFFF,
    0x67129C, 0x2828D8, 0x1663E8, 0x12A6F0, 0x21C8EE, 0x43E6F5,
    0x30C7A6, 0x2EC66B, 0x578536, 0xBA9936, 0xDC632A, 0xB22C59,
    0xCB3B78, 0xAA00AA, 0xBAD7F3, 0x7097B4, 0x345D8B, 0x3A4F67,
    0xE986E4, 0x8AC7F6, 0x86F4F6, 0xA0F1A0, 0xF4D6A4, 0xECAFC9,
];
const WIDTH: i32 = 290;
const HEIGHT: i32 = 340;
const SLIDER_LEFT: i32 = 22;
const SLIDER_RIGHT: i32 = WIDTH - 22;
const SLIDER_Y: i32 = 292;
const MIN_WIDTH: u8 = 2;
const MAX_WIDTH: u8 = 24;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Style {
    pub color: u32,
    pub half_points: u8,
}

impl Default for Style {
    fn default() -> Self { Self { color: 0x00AA00AA, half_points: 3 } }
}

impl Style {
    pub fn from_saved(color: u32, half_points: u8) -> Option<Self> {
        (color <= 0xFFFFFF && (MIN_WIDTH..=MAX_WIDTH).contains(&half_points))
            .then_some(Self { color, half_points })
    }
}

struct Picker {
    style: Style,
    theme: AppTheme,
    dpi: u32,
    sliding: bool,
    text_only: Option<bool>,
}

impl Picker {
    fn colors(&self) -> &[u32] {
        if self.text_only.is_some() { &highlight::COLORS } else { &COLORS }
    }

    fn swatch(&self, index: usize) -> (i32, i32) {
        if self.text_only.is_some() { (37 + index as i32 * 54, 56) }
        else { (30 + (index % 6) as i32 * 46, 56 + (index / 6) as i32 * 34) }
    }

    fn controls_offset(&self) -> i32 { if self.text_only.is_some() { -126 } else { 0 } }
    fn height(&self) -> i32 { if self.text_only.is_some() { 266 } else { HEIGHT } }
}

fn slider_value(x: i32) -> u8 {
    let offset = x.clamp(SLIDER_LEFT, SLIDER_RIGHT) - SLIDER_LEFT;
    let span = SLIDER_RIGHT - SLIDER_LEFT;
    MIN_WIDTH + ((offset * i32::from(MAX_WIDTH - MIN_WIDTH) + span / 2) / span) as u8
}

unsafe fn paint_picker(hdc: HDC, picker: &Picker) {
    let scale = |n| toolbar_scale(n, picker.dpi);
    let rect = |left, top, right, bottom| RECT { left: scale(left), top: scale(top), right: scale(right), bottom: scale(bottom) };
    let offset = picker.controls_offset();
    let slider_y = SLIDER_Y + offset;
    let bg = CreateSolidBrush(picker.theme.color(0x00F4F4F4, 0x0027272A));
    FillRect(hdc, &rect(0, 0, WIDTH, picker.height()), bg);
    DeleteObject(bg);
    let foreground = picker.theme.color(0x00222222, 0x00F0F0F0);
    let font = CreateFontW(-scale(14), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0,
        to_wstring("맑은 고딕").as_ptr());
    let old_font = SelectObject(hdc, font);
    SetBkMode(hdc, TRANSPARENT as i32);
    SetTextColor(hdc, foreground);
    for (text, mut bounds, align) in [
        ("색", rect(18, 13, WIDTH - 18, 34), 0),
        ("두께", rect(18, 254 + offset, WIDTH - 18, 278 + offset), 0),
        ("가늘게", rect(18, 306 + offset, 100, 330 + offset), 0),
        ("굵게", rect(185, 306 + offset, WIDTH - 18, 330 + offset), 2),
    ] {
        DrawTextW(hdc, to_wstring(text).as_ptr(), -1, &mut bounds, 0x20 | align);
    }
    for (index, &color) in picker.colors().iter().enumerate() {
        let (x, y) = picker.swatch(index);
        let brush = CreateSolidBrush(color);
        let active = color == picker.style.color;
        let pen = CreatePen(PS_SOLID, scale(if active { 2 } else { 1 }),
            if active { picker.theme.color(0x00995924, 0x00FFBE79) } else { 0x00959595 });
        let old_brush = SelectObject(hdc, brush);
        let old_pen = SelectObject(hdc, pen);
        Ellipse(hdc, scale(x - 13), scale(y - 13), scale(x + 13), scale(y + 13));
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(pen);
        DeleteObject(brush);
    }
    let preview: Vec<_> = (0..=64).map(|i| {
        let t = f64::from(i) / 64.0;
        POINT { x: scale(22 + (t * 246.0).round() as i32),
            y: scale(222 + offset - (12.0 * (t * std::f64::consts::TAU).sin()).round() as i32) }
    }).collect();
    draw_polyline(hdc, &preview, picker.style.color,
        (f64::from(picker.style.half_points) * f64::from(picker.dpi) /
            if picker.text_only.is_some() { 80.0 } else { 144.0 }).round() as i32);
    let track = CreateSolidBrush(0x00888888);
    FillRect(hdc, &rect(SLIDER_LEFT, slider_y - 2, SLIDER_RIGHT, slider_y + 2), track);
    DeleteObject(track);
    let thumb = SLIDER_LEFT + (SLIDER_RIGHT - SLIDER_LEFT) * i32::from(picker.style.half_points - MIN_WIDTH)
        / i32::from(MAX_WIDTH - MIN_WIDTH);
    let brush = CreateSolidBrush(foreground);
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
    Ellipse(hdc, scale(thumb - 7), scale(slider_y - 7), scale(thumb + 7), scale(slider_y + 7));
    SelectObject(hdc, old_pen);
    SelectObject(hdc, old_brush);
    DeleteObject(brush);
    if let Some(checked) = picker.text_only {
        let line = CreateSolidBrush(picker.theme.color(0x00CCCCCC, 0x00464649));
        FillRect(hdc, &rect(0, 214, WIDTH, 215), line);
        DeleteObject(line);
        let mut label = rect(18, 232, 214, 252);
        DrawTextW(hdc, to_wstring("텍스트만 강조 표시").as_ptr(), -1, &mut label, 0x20);
        let track = CreateSolidBrush(if checked { 0x00995924 } else { 0x00747477 });
        let old_brush = SelectObject(hdc, track);
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        RoundRect(hdc, scale(228), scale(228), scale(271), scale(251), scale(22), scale(22));
        let knob = CreateSolidBrush(0x00FFFFFF);
        SelectObject(hdc, knob);
        let left = if checked { 250 } else { 232 };
        Ellipse(hdc, scale(left), scale(232), scale(left + 15), scale(247));
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        DeleteObject(knob);
        DeleteObject(track);
    }
    SelectObject(hdc, old_font);
    DeleteObject(font);
}

unsafe extern "system" fn picker_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let create = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        return 1;
    }
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Picker;
    if ptr.is_null() { return DefWindowProcW(hwnd, msg, wparam, lparam); }
    let picker = &mut *ptr;
    let logical = |n: i32| (n * 96 + picker.dpi as i32 / 2) / picker.dpi as i32;
    let x = logical((lparam & 0xFFFF) as i16 as i32);
    let y = logical(((lparam >> 16) & 0xFFFF) as i16 as i32);
    match msg {
        WM_PAINT => {
            let mut paint = zeroed();
            let dc = BeginPaint(hwnd, &mut paint);
            paint_picker(dc, picker);
            EndPaint(hwnd, &paint);
        }
        WM_LBUTTONDOWN => {
            let slider_y = SLIDER_Y + picker.controls_offset();
            if (slider_y - 12..=slider_y + 12).contains(&y) {
                picker.sliding = true;
                picker.style.half_points = slider_value(x);
                SetCapture(hwnd);
            } else if let Some(color) = picker.colors().iter().enumerate().find_map(|(index, color)| {
                let (sx, sy) = picker.swatch(index);
                ((x - sx).pow(2) + (y - sy).pow(2) <= 15 * 15).then_some(*color)
            }) {
                picker.style.color = color;
            } else if (224..=255).contains(&y) && (18..=271).contains(&x) {
                if let Some(checked) = &mut picker.text_only { *checked = !*checked; }
            }
            InvalidateRect(hwnd, null(), 0);
        }
        WM_MOUSEMOVE if picker.sliding => {
            let value = slider_value(x);
            if value != picker.style.half_points {
                picker.style.half_points = value;
                InvalidateRect(hwnd, null(), 0);
            }
        }
        WM_LBUTTONUP if picker.sliding => {
            picker.style.half_points = slider_value(x);
            picker.sliding = false;
            ReleaseCapture();
            InvalidateRect(hwnd, null(), 0);
        }
        WM_CAPTURECHANGED => picker.sliding = false,
        WM_KEYDOWN => match wparam as u16 {
            VK_ESCAPE | VK_RETURN => { DestroyWindow(hwnd); }
            VK_LEFT | VK_RIGHT => {
                picker.style.half_points = if wparam as u16 == VK_LEFT {
                    picker.style.half_points.saturating_sub(1).max(MIN_WIDTH)
                } else { (picker.style.half_points + 1).min(MAX_WIDTH) };
                InvalidateRect(hwnd, null(), 0);
            }
            _ => {}
        },
        WM_ACTIVATE if wparam & 0xFFFF == 0 => { DestroyWindow(hwnd); }
        WM_CLOSE => { DestroyWindow(hwnd); }
        _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
    }
    0
}

pub(super) unsafe fn choose(owner: HWND, anchor: RECT, style: Style, theme: AppTheme, dpi: u32, text_only: Option<bool>) -> (Style, Option<bool>) {
    let class = to_wstring("DaPDFDrawingOptions");
    let instance = GetModuleHandleW(null());
    let wc = WNDCLASSW {
        lpfnWndProc: Some(picker_proc), hInstance: instance, lpszClassName: class.as_ptr(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW), ..zeroed()
    };
    RegisterClassW(&wc);
    let mut picker = Picker { style, theme, dpi: dpi.max(96), sliding: false, text_only };
    let width = toolbar_scale(WIDTH, dpi);
    let height = toolbar_scale(picker.height(), dpi);
    let mut point = POINT { x: anchor.left, y: anchor.bottom };
    ClientToScreen(owner, &mut point);
    let monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
    let mut info: MONITORINFO = zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(monitor, &mut info) != 0 {
        point.x = point.x.min(info.rcWork.right - width).max(info.rcWork.left);
        point.y = point.y.min(info.rcWork.bottom - height).max(info.rcWork.top);
    }
    let title = if text_only.is_some() { "강조 설정" } else { "연필 설정" };
    let window = CreateWindowExW(WS_EX_TOOLWINDOW, class.as_ptr(), to_wstring(title).as_ptr(),
        WS_POPUP | WS_BORDER, point.x, point.y, width + 2, height + 2, owner, null_mut(), instance,
        (&mut picker as *mut Picker).cast());
    if window.is_null() { return (style, text_only); }
    ShowWindow(window, SW_SHOW);
    let mut message: MSG = zeroed();
    while IsWindow(window) != 0 {
        let result = GetMessageW(&mut message, null_mut(), 0, 0);
        if result <= 0 {
            if IsWindow(window) != 0 { DestroyWindow(window); }
            if result == 0 { PostQuitMessage(message.wParam as i32); }
            break;
        }
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    (picker.style, picker.text_only)
}

unsafe fn draw_polyline(hdc: HDC, points: &[POINT], color: u32, width: i32) {
    if points.len() < 2 { return; }
    let brush = LOGBRUSH { lbStyle: BS_SOLID, lbColor: color, lbHatch: 0 };
    let pen = ExtCreatePen((PS_GEOMETRIC | PS_SOLID) as u32, width.max(1) as u32, &brush, 0, null());
    if pen.is_null() { return; }
    let old = SelectObject(hdc, pen);
    Polyline(hdc, points.as_ptr(), points.len() as i32);
    SelectObject(hdc, old);
    DeleteObject(pen);
}

unsafe fn draw_translucent_polyline(hdc: HDC, points: &[POINT], color: u32, width: i32) {
    if points.len() < 2 { return; }
    let brush = LOGBRUSH { lbStyle: BS_SOLID, lbColor: color, lbHatch: 0 };
    let pen = ExtCreatePen((PS_GEOMETRIC | PS_SOLID) as u32, width.max(1) as u32, &brush, 0, null());
    if pen.is_null() { return; }
    let old = SelectObject(hdc, pen);
    if BeginPath(hdc) != 0 {
        Polyline(hdc, points.as_ptr(), points.len() as i32);
        let region = if EndPath(hdc) != 0 && WidenPath(hdc) != 0 { PathToRegion(hdc) } else { null_mut() };
        if !region.is_null() {
            let saved = SaveDC(hdc);
            let mut bounds: RECT = zeroed();
            if saved != 0 && GetRgnBox(region, &mut bounds) != 0 && ExtSelectClipRgn(hdc, region, RGN_AND) != 0 {
                highlight::multiply(hdc, bounds, color);
            }
            if saved != 0 { RestoreDC(hdc, saved); }
            DeleteObject(region);
        } else {
            AbortPath(hdc);
        }
    }
    SelectObject(hdc, old);
    DeleteObject(pen);
}

#[cfg(test)]
#[test]
fn highlight_blending_preserves_black_for_rectangles_and_strokes() {
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, 64, 64);
        assert!(!screen.is_null() && !dc.is_null() && !bitmap.is_null());
        let old = SelectObject(dc, bitmap);
        let bounds = RECT { left: 0, top: 0, right: 64, bottom: 64 };
        for freehand in [false, true] {
            FillRect(dc, &bounds, GetStockObject(WHITE_BRUSH));
            SetPixel(dc, 25, 25, 0);
            SetPixel(dc, 26, 25, 0x00202020);
            if freehand {
                draw_translucent_polyline(dc, &[POINT { x: 10, y: 25 }, POINT { x: 50, y: 25 }], 0x0000FFFF, 10);
            } else {
                highlight::multiply(dc, RECT { left: 10, top: 20, right: 50, bottom: 30 }, 0x0000FFFF);
            }
            assert_eq!(GetPixel(dc, 25, 25), 0);
            assert_eq!(GetPixel(dc, 26, 25), 0x00112020);
            assert_eq!(GetPixel(dc, 27, 25), 0x0087FFFF);
            assert_eq!(GetPixel(dc, 27, 40), 0x00FFFFFF);
        }
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        ReleaseDC(null_mut(), screen);
    }
}

pub(super) unsafe fn draw(hdc: HDC, x: i32, y: i32, state: &AppState) {
    for (page_index, bounds) in [(state.current_page, Some(state.p1_rect_in_bmp)), (state.current_page + 1, state.p2_rect_in_bmp)] {
        let Some(bounds) = bounds else { continue; };
        let strokes = state.overlays.iter().filter(|overlay|
            state.show_annotations && matches!(overlay.kind, OverlayKind::Pencil | OverlayKind::FreehandHighlight)
                && overlay.page_index == page_index)
            .chain(state.pencil_trace.iter().filter(|overlay| overlay.page_index == page_index));
        if strokes.clone().next().is_none() { continue; }
        let page = FPDF_LoadPage(state.doc, page_index);
        if page.is_null() { continue; }
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let (pw, ph) = (FPDF_GetPageWidth(page), FPDF_GetPageHeight(page));
        let px_per_point = if state.rotation % 2 == 0 { f64::from(w) / pw } else { f64::from(w) / ph };
        let saved = SaveDC(hdc);
        IntersectClipRect(hdc, x + bounds.left, y + bounds.top, x + bounds.right, y + bounds.bottom);
        for stroke in strokes {
            let points: Vec<_> = stroke.points.iter().map(|&(nx, ny)| {
                let mut p: POINT = zeroed();
                FPDF_PageToDevice(page, x + bounds.left, y + bounds.top, w, h, state.rotation,
                    nx * pw, (1.0 - ny) * ph, &mut p.x, &mut p.y);
                p
            }).collect();
            let width = (px_per_point * f64::from(stroke.pencil_style.half_points) / 2.0).round() as i32;
            if stroke.kind == OverlayKind::FreehandHighlight {
                draw_translucent_polyline(hdc, &points, stroke.pencil_style.color, width);
            } else {
                draw_polyline(hdc, &points, stroke.pencil_style.color, width);
            }
        }
        RestoreDC(hdc, saved);
        FPDF_ClosePage(page);
    }
}

impl AppState {
    pub(super) fn begin_stroke(&mut self, x: i32, y: i32, kind: OverlayKind, style: Style) -> bool {
        let Some((page_index, ..)) = self.hit_test_page_area(x, y) else { return false; };
        self.pencil_trace = Some(UserOverlay {
            page_index, kind, x1: 1.0, y1: 1.0, x2: 0.0, y2: 0.0,
            points: Vec::new(), label: String::new(), checked: false,
            highlight_color: highlight::LEGACY_COLOR, pencil_style: style,
        });
        self.extend_pencil(x, y);
        true
    }

    pub(super) fn extend_pencil(&mut self, x: i32, y: i32) {
        let Some(stroke) = &mut self.pencil_trace else { return; };
        let bounds = if stroke.page_index == self.current_page { self.p1_rect_in_bmp }
            else if stroke.page_index == self.current_page + 1 {
                let Some(bounds) = self.p2_rect_in_bmp else { return; };
                bounds
            } else { return; };
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if w <= 0 || h <= 0 || stroke.points.len() >= 100_000 { return; }
        unsafe {
            let page = FPDF_LoadPage(self.doc, stroke.page_index);
            if page.is_null() { return; }
            let (mut px, mut py) = (0.0, 0.0);
            FPDF_DeviceToPage(page, 0, 0, w, h, self.rotation,
                (x - self.last_draw_x - bounds.left).clamp(0, w),
                (y - self.last_draw_y - bounds.top).clamp(0, h), &mut px, &mut py);
            let point = ((px / FPDF_GetPageWidth(page)).clamp(0.0, 1.0),
                (1.0 - py / FPDF_GetPageHeight(page)).clamp(0.0, 1.0));
            FPDF_ClosePage(page);
            if stroke.points.last() == Some(&point) { return; }
            stroke.points.push(point);
            stroke.x1 = stroke.x1.min(point.0);
            stroke.y1 = stroke.y1.min(point.1);
            stroke.x2 = stroke.x2.max(point.0);
            stroke.y2 = stroke.y2.max(point.1);
        }
    }
}
