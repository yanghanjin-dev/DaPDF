use super::*;

pub(super) const COLORS: [u32; 5] = [0x0090EFFF, 0x006AEC87, 0x00F4DDA0, 0x00D49BED, 0x006C6CED];
pub(super) const LEGACY_COLOR: u32 = 0x0000DCFF;
pub(super) const ALPHA: u8 = 120;

pub(super) struct Settings {
    pub style: pencil::Style,
    pub text_only: bool,
}

impl Default for Settings {
    fn default() -> Self { Self { style: pencil::Style { color: COLORS[0], half_points: 10 }, text_only: true } }
}

impl AppState {
    fn highlight_marks(&self, selection: &TextSelection, locked_row: bool) -> Vec<UserOverlay> {
        if self.doc.is_null() || selection.text.trim().is_empty() { return Vec::new(); }
        let page = unsafe { FPDF_LoadPage(self.doc, selection.page_index) };
        if page.is_null() { return Vec::new(); }
        let (width, height) = unsafe {
            let dimensions = (FPDF_GetPageWidth(page), FPDF_GetPageHeight(page));
            FPDF_ClosePage(page);
            dimensions
        };
        if width <= 0.0 || height <= 0.0 { return Vec::new(); }
        let thickness = 0.5 + f64::from(self.highlight_settings.style.half_points) / 20.0;
        let mut rects = selection.rects.clone();
        if locked_row {
            let Some(anchor) = self.build_text_selection(selection.page_index, selection.anchor_char, selection.anchor_char)
                .and_then(|selection| selection.rects.into_iter().next()) else { return Vec::new(); };
            let center = (anchor.top + anchor.bottom) / 2.0;
            let mut line = anchor;
            for r in rects.iter().filter(|r| r.bottom <= center && r.top >= center) {
                line.left = line.left.min(r.left);
                line.right = line.right.max(r.right);
            }
            rects = vec![line];
        }
        rects.iter().filter_map(|r| {
            let center = (r.top + r.bottom) / 2.0;
            let half_height = (r.top - r.bottom) * thickness / 2.0;
            let x1 = (r.left / width).clamp(0.0, 1.0);
            let x2 = (r.right / width).clamp(0.0, 1.0);
            let y1 = (1.0 - (center + half_height) / height).clamp(0.0, 1.0);
            let y2 = (1.0 - (center - half_height) / height).clamp(0.0, 1.0);
            (x1 < x2 && y1 < y2).then_some(UserOverlay {
                page_index: selection.page_index, kind: OverlayKind::Highlight,
                x1, y1, x2, y2, points: Vec::new(), label: String::new(), checked: false,
                highlight_color: self.highlight_settings.style.color,
                pencil_style: pencil::Style::default(),
            })
        }).collect()
    }

    pub(super) fn highlight_selection(&mut self, selection: &TextSelection, locked_row: bool) -> bool {
        let highlights = self.highlight_marks(selection, locked_row);
        if highlights.is_empty() || !self.record_edit() { return false; }
        self.overlays.extend(highlights);
        self.status_msg = Some("선택한 텍스트를 강조했습니다.".into());
        true
    }


}

pub(super) unsafe fn multiply(hdc: *mut c_void, bounds: RECT, color: u32) {
    use windows_sys::Win32::Graphics::Gdi::{CreateDIBSection, GdiFlush, GetClipBox};
    let mut clip: RECT = zeroed();
    GetClipBox(hdc, &mut clip);
    let (left, top) = (bounds.left.max(clip.left), bounds.top.max(clip.top));
    let (w, h) = (bounds.right.min(clip.right) - left, bounds.bottom.min(clip.bottom) - top);
    if w <= 0 || h <= 0 { return; }
    let dc = CreateCompatibleDC(hdc);
    if dc.is_null() { return; }
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    let mut bits = null_mut();
    let bitmap = CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !bitmap.is_null() && !bits.is_null() {
        let old = SelectObject(dc, bitmap);
        if BitBlt(dc, 0, 0, w, h, hdc, left, top, SRCCOPY) != 0 {
            GdiFlush();
            let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), w as usize * h as usize * 4);
            let opacity = u32::from(ALPHA);
            let factors = [16, 8, 0].map(|shift| {
                (255 * (255 - opacity) + ((color >> shift) & 255) * opacity + 127) / 255
            });
            for pixel in pixels.chunks_exact_mut(4) {
                for (component, factor) in pixel[..3].iter_mut().zip(factors) {
                    *component = ((u32::from(*component) * factor + 127) / 255) as u8;
                }
            }
            BitBlt(hdc, left, top, w, h, dc, 0, 0, SRCCOPY);
        }
        SelectObject(dc, old);
    }
    if !bitmap.is_null() { DeleteObject(bitmap); }
    DeleteDC(dc);
}

pub(super) unsafe fn draw(hdc: *mut c_void, x: i32, y: i32, state: &AppState) {
    let preview = if state.active_tool == ActiveTool::Highlight && state.is_dragging {
        state.text_selection.as_ref().map_or_else(Vec::new, |selection| state.highlight_marks(selection, true))
    } else { Vec::new() };
    for (index, bounds) in [(state.current_page, Some(state.p1_rect_in_bmp)), (state.current_page + 1, state.p2_rect_in_bmp)] {
        let Some(bounds) = bounds else { continue; };
        let marks = state.overlays.iter().filter(|mark| state.show_annotations
            && matches!(mark.kind, OverlayKind::Highlight | OverlayKind::AreaHighlight))
            .chain(&preview).filter(|mark| mark.page_index == index);
        if marks.clone().next().is_none() { continue; }
        let page = FPDF_LoadPage(state.doc, index);
        if page.is_null() { continue; }
        let (width, height) = (FPDF_GetPageWidth(page), FPDF_GetPageHeight(page));
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let (x, y) = (x + bounds.left, y + bounds.top);
        for mark in marks {
            let mut a: POINT = zeroed();
            let mut b: POINT = zeroed();
            FPDF_PageToDevice(page, 0, 0, w, h, state.rotation, mark.x1 * width, (1.0 - mark.y1) * height, &mut a.x, &mut a.y);
            FPDF_PageToDevice(page, 0, 0, w, h, state.rotation, mark.x2 * width, (1.0 - mark.y2) * height, &mut b.x, &mut b.y);
            multiply(hdc, RECT { left: x + a.x.min(b.x), top: y + a.y.min(b.y),
                right: x + a.x.max(b.x), bottom: y + a.y.max(b.y) }, mark.highlight_color);
        }
        FPDF_ClosePage(page);
    }
}
