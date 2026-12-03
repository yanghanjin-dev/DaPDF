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
        let Ok(page) = (unsafe { bake::Page::load(self.doc, selection.page_index) }) else { return Vec::new(); };
        // Displayed coordinates, so rotated and cropped pages follow the text.
        let displayed = |r: &PdfRect| unsafe { page.displayed_rect(r) };
        let thickness = 0.5 + f64::from(self.highlight_settings.style.half_points) / 20.0;
        let mut rects: Vec<_> = selection.rects.iter().map(displayed).collect();
        if locked_row {
            let Some(anchor) = self.build_text_selection(selection.page_index, selection.anchor_char, selection.anchor_char)
                .and_then(|selection| selection.rects.into_iter().next()) else { return Vec::new(); };
            let mut line = displayed(&anchor);
            let center = (line[1] + line[3]) / 2.0;
            for r in rects.iter().filter(|r| r[1] <= center && r[3] >= center) {
                line[0] = line[0].min(r[0]);
                line[2] = line[2].max(r[2]);
            }
            rects = vec![line];
        }
        rects.iter().filter_map(|&[left, top, right, bottom]| {
            let center = (top + bottom) / 2.0;
            let half_height = (bottom - top) * thickness / 2.0;
            let (x1, x2) = (left.clamp(0.0, 1.0), right.clamp(0.0, 1.0));
            let (y1, y2) = ((center - half_height).clamp(0.0, 1.0), (center + half_height).clamp(0.0, 1.0));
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
    for (index, bounds) in state.visible_pages() {
        for mark in state.overlays.iter().filter(|mark| state.show_annotations
            && matches!(mark.kind, OverlayKind::Highlight | OverlayKind::AreaHighlight))
            .chain(&preview).filter(|mark| mark.page_index == index) {
            let (a, b) = (state.view_pixel(bounds, mark.x1, mark.y1), state.view_pixel(bounds, mark.x2, mark.y2));
            multiply(hdc, RECT { left: x + a.x.min(b.x), top: y + a.y.min(b.y),
                right: x + a.x.max(b.x), bottom: y + a.y.max(b.y) }, mark.highlight_color);
        }
    }
}
