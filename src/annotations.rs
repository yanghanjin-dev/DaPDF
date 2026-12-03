use super::*;

#[link(name="kernel32")]
extern "system" {
    fn MoveFileExW(existing: *const u16, destination: *const u16, flags: u32) -> i32;
}
pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(),String> {
    let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_nanos();
    let temporary=path.with_file_name(format!(".dapdf-save-{}-{}.tmp",std::process::id(),stamp));
    let result=(|| {
        let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&temporary).map_err(|e|e.to_string())?;
        file.write_all(bytes).map_err(|e|e.to_string())?; file.sync_all().map_err(|e|e.to_string())?; drop(file);
        let source:Vec<u16>=temporary.as_os_str().encode_wide().chain(Some(0)).collect();
        let dest:Vec<u16>=path.as_os_str().encode_wide().chain(Some(0)).collect();
        // Sync clients and virus scanners hold a fresh file for a moment.
        for attempt in 0.. {
            if unsafe { MoveFileExW(source.as_ptr(),dest.as_ptr(),1|8) }!=0 { break; }
            let err=std::io::Error::last_os_error();
            if attempt==10 || path.is_dir() || !matches!(err.raw_os_error(),Some(5|32)) { return Err(err.to_string()); }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    })();
    if result.is_err() { let _=fs::remove_file(temporary); }
    result
}
use std::os::windows::ffi::OsStrExt;

#[repr(C)]
struct PdfRectF { left: f32, top: f32, right: f32, bottom: f32 }
#[repr(C)]
struct PdfPointF { x: f32, y: f32 }
#[repr(C)]
struct PdfQuad { values: [f32; 8] }

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFPage_CreateAnnot(page: *mut c_void, subtype: c_int) -> *mut c_void;
    fn FPDFPage_GetAnnotCount(page: *mut c_void) -> c_int;
    fn FPDFPage_GetAnnot(page: *mut c_void, index: c_int) -> *mut c_void;
    fn FPDFPage_CloseAnnot(annot: *mut c_void);
    fn FPDFPage_RemoveAnnot(page: *mut c_void, index: c_int) -> c_int;
    fn FPDFAnnot_GetSubtype(annot: *mut c_void) -> c_int;
    fn FPDFAnnot_SetRect(annot: *mut c_void, rect: *const PdfRectF) -> c_int;
    fn FPDFAnnot_SetColor(annot: *mut c_void, kind: c_int, r: u32, g: u32, b: u32, a: u32) -> c_int;
    fn FPDFAnnot_SetBorder(annot: *mut c_void, horizontal: f32, vertical: f32, width: f32) -> c_int;
    fn FPDFAnnot_AppendAttachmentPoints(annot: *mut c_void, quad: *const PdfQuad) -> c_int;
    fn FPDFAnnot_AddInkStroke(annot: *mut c_void, points: *const PdfPointF, count: usize) -> c_int;
    fn FPDFAnnot_SetStringValue(annot: *mut c_void, key: *const c_char, value: *const u16) -> c_int;
    fn FPDFAnnot_GetStringValue(annot: *mut c_void, key: *const c_char, buffer: *mut u16, bytes: c_ulong) -> c_ulong;
    fn FPDFAnnot_AppendObject(annot: *mut c_void, object: *mut c_void) -> c_int;
    fn FPDFAnnot_SetFlags(annot: *mut c_void, flags: c_int) -> c_int;
}

pub(super) struct PdfDocument(pub *mut c_void);
impl PdfDocument {
    pub unsafe fn from_bytes(bytes: &[u8]) -> Result<Self, String> { Self::from_bytes_with(bytes, None) }
    pub unsafe fn from_bytes_with(bytes: &[u8], password: Option<&CStr>) -> Result<Self, String> {
        let size = c_int::try_from(bytes.len()).map_err(|_| "PDF가 너무 큽니다")?;
        let doc = FPDF_LoadMemDocument(bytes.as_ptr() as *const c_void, size, password.map_or(null(), |p| p.as_ptr()));
        if doc.is_null() { Err("PDF 사본 생성 실패".into()) } else { Ok(Self(doc)) }
    }
}
impl Drop for PdfDocument {
    fn drop(&mut self) { unsafe { FPDF_CloseDocument(self.0); } }
}
pub(super) unsafe fn serialize_document(doc: *mut c_void, version: Option<i32>) -> Result<Vec<u8>, String> {
    let mut context = FileWriteContext { fw: FPDF_FILEWRITE { version: 1, WriteBlock: Some(write_block_cb) }, buf: Vec::new() };
    let result = match version {
        Some(version) => FPDF_SaveWithVersion(doc, &mut context.fw, 0, version),
        None => FPDF_SaveAsCopy(doc, &mut context.fw, 0),
    };
    if result == 0 || context.buf.is_empty() { Err("PDF 직렬화 실패".into()) } else { Ok(context.buf) }
}

fn subtype(kind: OverlayKind) -> Option<i32> {
    match kind {
        OverlayKind::Highlight | OverlayKind::AreaHighlight => Some(9),
        OverlayKind::Underline => Some(10),
        OverlayKind::Strikeout => Some(12),
        OverlayKind::Pencil | OverlayKind::FreehandHighlight => Some(15),
        OverlayKind::FormText | OverlayKind::FormCheck | OverlayKind::FormRadio | OverlayKind::FormDropdown => Some(13),
        _ => None,
    }
}

// A versioned private string preserves exact editing coordinates without an
// external sidecar. Other PDF readers still see ordinary PDF annotations.
fn encode(overlay: &UserOverlay) -> String {
    let form = match overlay.kind {
        OverlayKind::FormText => Some(10), OverlayKind::FormCheck => Some(11),
        OverlayKind::FormRadio => Some(12), OverlayKind::FormDropdown => Some(13), _ => None,
    };
    if let Some(form) = form {
        let label: String = overlay.label.bytes().map(|byte| format!("{byte:02x}")).collect();
        return format!("4;{form};{};{};{};{};{};{label}", overlay.x1, overlay.y1, overlay.x2, overlay.y2, u8::from(overlay.checked));
    }
    let kind = match overlay.kind {
        OverlayKind::Highlight => 0, OverlayKind::AreaHighlight => 1,
        OverlayKind::Underline => 2, OverlayKind::Strikeout => 3,
        OverlayKind::FreehandHighlight => 5, _ => 4,
    };
    let mut values = vec!["1".into(), kind.to_string(), overlay.x1.to_string(), overlay.y1.to_string(), overlay.x2.to_string(), overlay.y2.to_string()];
    if overlay.kind == OverlayKind::FreehandHighlight
        || (overlay.kind == OverlayKind::Pencil && overlay.pencil_style != pencil::Style::default()) {
        values[0] = "3".into();
        values.push(format!("{:06x}", overlay.pencil_style.color));
        values.push(overlay.pencil_style.half_points.to_string());
    } else if overlay.highlight_color != highlight::LEGACY_COLOR {
        values[0] = "2".into();
        values.push(format!("{:06x}", overlay.highlight_color));
    }
    for (x, y) in &overlay.points { values.push(x.to_string()); values.push(y.to_string()); }
    values.join(";")
}
fn decode_form(fields: &[&str], page: i32) -> Option<UserOverlay> {
    let &[_, kind, x1, y1, x2, y2, checked, label] = fields else { return None };
    let kind = match kind { "10" => OverlayKind::FormText, "11" => OverlayKind::FormCheck,
        "12" => OverlayKind::FormRadio, "13" => OverlayKind::FormDropdown, _ => return None };
    let mut n = [0.0f64; 4];
    for (target, text) in n.iter_mut().zip([x1, y1, x2, y2]) {
        *target = text.parse().ok()?;
        if !(0.0..=1.0).contains(target) { return None; }
    }
    if !label.is_ascii() || label.len() % 2 != 0 { return None; }
    let bytes: Vec<u8> = (0..label.len()).step_by(2).map(|i| u8::from_str_radix(&label[i..i + 2], 16).ok()).collect::<Option<_>>()?;
    Some(UserOverlay { page_index: page, kind, x1: n[0], y1: n[1], x2: n[2], y2: n[3], points: Vec::new(),
        label: String::from_utf8(bytes).ok()?, checked: checked == "1",
        highlight_color: highlight::LEGACY_COLOR, pencil_style: pencil::Style::default() })
}
fn decode(value: &str, page: i32) -> Option<UserOverlay> {
    let fields: Vec<_> = value.split(';').collect();
    if fields[0] == "4" { return decode_form(&fields, page); }
    let default_style = pencil::Style::default();
    let (points_start, highlight_color, pencil_style) = match fields.first().copied()? {
        "1" => (6, highlight::LEGACY_COLOR, default_style),
        "2" => {
            let color = u32::from_str_radix(fields.get(6)?, 16).ok()?;
            if color > 0xFFFFFF { return None; }
            (7, color, default_style)
        }
        "3" => {
            if !matches!(fields.get(1), Some(&"4" | &"5")) { return None; }
            let color = u32::from_str_radix(fields.get(6)?, 16).ok()?;
            let width = fields.get(7)?.parse().ok()?;
            (8, highlight::LEGACY_COLOR, pencil::Style::from_saved(color, width)?)
        }
        _ => return None,
    };
    if fields.len() < points_start || fields.len() > points_start + 200000 || (fields.len() - points_start) % 2 != 0 { return None; }
    let kind = match fields[1] { "0" => OverlayKind::Highlight, "1" => OverlayKind::AreaHighlight,
        "2" => OverlayKind::Underline, "3" => OverlayKind::Strikeout, "4" => OverlayKind::Pencil,
        "5" if fields[0] == "3" => OverlayKind::FreehandHighlight, _ => return None };
    let numbers: Vec<f64> = fields[2..6].iter().chain(&fields[points_start..]).map(|v| v.parse().ok()).collect::<Option<_>>()?;
    if numbers.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)) { return None; }
    let points = numbers[4..].chunks_exact(2).map(|xy| (xy[0], xy[1])).collect();
    Some(UserOverlay { page_index: page, kind, x1: numbers[0], y1: numbers[1], x2: numbers[2], y2: numbers[3], points, label: String::new(), checked: false, highlight_color, pencil_style })
}

// Older versions stored highlights and strokes in PDF coordinates. Both forms
// agree except on rotated or cropped pages, which are marked with "5".
unsafe fn encode_for(page: &bake::Page, overlay: &UserOverlay) -> String {
    if page.is_plain() { encode(overlay) } else { format!("5;{}", encode(overlay)) }
}
unsafe fn decode_for(page: &bake::Page, value: &str, index: i32) -> Option<UserOverlay> {
    if let Some(current) = value.strip_prefix("5;") { return decode(current, index); }
    let mut overlay = decode(value, index)?;
    if !page.is_plain() && matches!(overlay.kind, OverlayKind::Highlight | OverlayKind::AreaHighlight
        | OverlayKind::Pencil | OverlayKind::FreehandHighlight) {
        let (w, h) = page.size();
        let convert = |x: f64, y: f64| {
            let (x, y) = page.to_displayed(x * w, (1.0 - y) * h);
            (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
        };
        let (a, b) = (convert(overlay.x1, overlay.y1), convert(overlay.x2, overlay.y2));
        (overlay.x1, overlay.x2) = (a.0.min(b.0), a.0.max(b.0));
        (overlay.y1, overlay.y2) = (a.1.min(b.1), a.1.max(b.1));
        for point in &mut overlay.points { *point = convert(point.0, point.1); }
    }
    Some(overlay)
}

pub(super) unsafe fn write_overlays(doc: *mut c_void, overlays: &[UserOverlay]) -> Result<(), String> {
    // Signatures and redactions are part of the page; AppState::export_copy adds them.
    if overlays.iter().any(|overlay| subtype(overlay.kind).is_none()
        && !matches!(overlay.kind, OverlayKind::SignatureImage(_) | OverlayKind::Redaction)) {
        return Err("아직 PDF 저장을 지원하지 않는 도형·스탬프·메모가 있습니다.".into());
    }
    for overlay in overlays {
        let Some(kind) = subtype(overlay.kind) else { continue };
        let page = FPDF_LoadPage(doc, overlay.page_index);
        if page.is_null() { return Err("주석 페이지를 열 수 없습니다".into()); }
        let page = bake::Page(page);
        if kind == 13 { write_form(doc, &page, overlay)?; } else { write_annotation(&page, overlay, kind)?; }
    }
    Ok(())
}
// Saved as a visible stamp plus private editing data, so a reopened file can
// still be edited here while other readers show the entered value.
unsafe fn write_form(doc: *mut c_void, page: &bake::Page, overlay: &UserOverlay) -> Result<(), String> {
    let (w, h) = page.size();
    let (x, y) = (overlay.x1.min(overlay.x2) + 4.0 / w, overlay.y1.min(overlay.y2) + 4.0 / h);
    let text = match overlay.kind {
        OverlayKind::FormCheck => if overlay.checked { "[V]" } else { "[ ]" },
        OverlayKind::FormRadio => if overlay.checked { "(●)" } else { "( )" },
        _ => overlay.label.as_str(),
    };
    let stamp = bake::text_image(text, 11.0);
    let (x2, y2) = match &stamp {
        Some((image, scale)) => (x + f64::from(image.width) / scale / w, y + f64::from(image.height) / scale / h),
        None => (x + 8.0 / w, y + 8.0 / h),
    };
    let m = page.place(x, y, x2, y2);
    let xs = [m.e, m.e + m.a, m.e + m.c, m.e + m.a + m.c];
    let ys = [m.f, m.f + m.b, m.f + m.d, m.f + m.b + m.d];
    let low = |v: [f32; 4]| v.into_iter().fold(f32::INFINITY, f32::min);
    let high = |v: [f32; 4]| v.into_iter().fold(f32::NEG_INFINITY, f32::max);
    let rect = PdfRectF { left: low(xs), top: high(ys), right: high(xs), bottom: low(ys) };
    let annot = FPDFPage_CreateAnnot(page.0, 13);
    if annot.is_null() { return Err("양식 저장 실패".into()); }
    let result = (|| {
        if FPDFAnnot_SetRect(annot, &rect) == 0 { return Err("양식 위치 저장 실패".to_string()); }
        if let Some((image, _)) = &stamp {
            let object = bake::image_object(doc, image.width, image.height, &image.pixels, &m)?;
            if FPDFAnnot_AppendObject(annot, object) == 0 { return Err("양식 값 저장 실패".into()); }
        }
        if FPDFAnnot_SetStringValue(annot, b"DaPDFOverlayV1\0".as_ptr() as _, to_wstring(&encode_for(page, overlay)).as_ptr()) == 0 {
            return Err("양식 편집 정보 저장 실패".into());
        }
        FPDFAnnot_SetStringValue(annot, b"T\0".as_ptr() as _, to_wstring("DaPDF").as_ptr());
        FPDFAnnot_SetStringValue(annot, b"Contents\0".as_ptr() as _, to_wstring(text).as_ptr());
        FPDFAnnot_SetFlags(annot, 4); // printable
        Ok(())
    })();
    FPDFPage_CloseAnnot(annot);
    result
}
unsafe fn write_annotation(page: &bake::Page, overlay: &UserOverlay, kind: i32) -> Result<(), String> {
    let annot = FPDFPage_CreateAnnot(page.0, kind);
    if annot.is_null() { return Err("PDF 주석 생성 실패".into()); }
    let result = (|| {
        let corners = [(overlay.x1, overlay.y1), (overlay.x2, overlay.y1), (overlay.x1, overlay.y2), (overlay.x2, overlay.y2)]
            .map(|(x, y)| page.to_page(x, y));
        let inked: Vec<_> = overlay.points.iter().map(|&(x, y)| page.to_page(x, y)).collect();
        let extent = |pick: fn(&(f64, f64)) -> f64| corners.iter().chain(&inked).map(pick)
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| (low.min(value), high.max(value)));
        let ((left, right), (bottom, top)) = (extent(|p| p.0), extent(|p| p.1));
        let (left, right, bottom, top) = (left as f32, right as f32, bottom as f32, top as f32);
        let ink_width = f32::from(overlay.pencil_style.half_points) / 2.0;
        let padding = if kind == 15 { (ink_width / 2.0).max(1.0) } else { 1.0 };
        let rect = PdfRectF { left: left - padding, top: top + padding, right: right + padding, bottom: bottom - padding };
        if FPDFAnnot_SetRect(annot, &rect) == 0 { return Err("주석 영역 설정 실패".into()); }
        let (r, g, b, a) = if kind == 9 {
            let color = overlay.highlight_color;
            (color & 255, (color >> 8) & 255, (color >> 16) & 255, u32::from(highlight::ALPHA))
        } else if kind == 15 {
            let color = overlay.pencil_style.color;
            let alpha = if overlay.kind == OverlayKind::FreehandHighlight { u32::from(highlight::ALPHA) } else { 255 };
            (color & 255, (color >> 8) & 255, (color >> 16) & 255, alpha)
        } else { (35, 80, 210, 255) };
        if FPDFAnnot_SetColor(annot, 0, r, g, b, a) == 0 { return Err("주석 색상 설정 실패".into()); }
        if kind == 15 {
            let points: Vec<_> = inked.iter().map(|&(x, y)| PdfPointF { x: x as f32, y: y as f32 }).collect();
            if points.len() < 2 || FPDFAnnot_AddInkStroke(annot, points.as_ptr(), points.len()) < 0 { return Err("연필 주석 저장 실패".into()); }
            if FPDFAnnot_SetBorder(annot, 0.0, 0.0, ink_width) == 0 { return Err("연필 두께 저장 실패".into()); }
        } else {
            let mut quad = PdfQuad { values: [0.0; 8] };
            for (target, corner) in quad.values.chunks_exact_mut(2).zip(corners) {
                target[0] = corner.0 as f32;
                target[1] = corner.1 as f32;
            }
            if FPDFAnnot_AppendAttachmentPoints(annot, &quad) == 0 { return Err("텍스트 주석 위치 저장 실패".into()); }
        }
        if FPDFAnnot_SetStringValue(annot, b"DaPDFOverlayV1\0".as_ptr() as _, to_wstring(&encode_for(page, overlay)).as_ptr()) == 0 {
            return Err("주석 편집 정보 저장 실패".into());
        }
        FPDFAnnot_SetStringValue(annot, b"T\0".as_ptr() as _, to_wstring("DaPDF").as_ptr());
        FPDFAnnot_SetFlags(annot, 4); // printable
        Ok(())
    })();
    FPDFPage_CloseAnnot(annot);
    result
}

pub(super) unsafe fn take_managed_overlays(doc: *mut c_void) -> Vec<UserOverlay> {
    let mut overlays = Vec::new();
    for index in 0..FPDF_GetPageCount(doc) {
        let page = FPDF_LoadPage(doc, index);
        if page.is_null() { continue; }
        let page = bake::Page(page);
        for i in (0..FPDFPage_GetAnnotCount(page.0)).rev() {
            let annot = FPDFPage_GetAnnot(page.0, i);
            if annot.is_null() { continue; }
            let key = b"DaPDFOverlayV1\0".as_ptr() as *const c_char;
            let size = FPDFAnnot_GetStringValue(annot, key, null_mut(), 0);
            let value = if size > 2 && size <= 8_000_000 {
                let mut text = vec![0u16; (size as usize + 1) / 2];
                let written = FPDFAnnot_GetStringValue(annot, key, text.as_mut_ptr(), size);
                if written == size { decode_for(&page, &String::from_utf16_lossy(&text[..text.len().saturating_sub(1)]), index) } else { None }
            } else { None };
            FPDFPage_CloseAnnot(annot);
            if let Some(value) = value {
                if FPDFPage_RemoveAnnot(page.0, i) != 0 { overlays.push(value); }
            }
        }
    }
    overlays.reverse();
    overlays
}

pub(super) unsafe fn sidebar_pdf_rows(doc: *mut c_void) -> Vec<(i32, String)> {
    let mut rows = Vec::new();
    if doc.is_null() { return rows; }
    for index in 0..FPDF_GetPageCount(doc) {
        let page = FPDF_LoadPage(doc, index);
        if page.is_null() { continue; }
        for i in 0..FPDFPage_GetAnnotCount(page) {
            let annot = FPDFPage_GetAnnot(page, i);
            if annot.is_null() { continue; }
            // Link, popup and widget are navigation, comment UI and form controls.
            if !matches!(FPDFAnnot_GetSubtype(annot), 2 | 16 | 20) {
                let key = b"Contents\0".as_ptr().cast();
                let bytes = FPDFAnnot_GetStringValue(annot, key, null_mut(), 0);
                let mut label = String::new();
                if (4..=65_536).contains(&bytes) && bytes % 2 == 0 {
                    let mut buffer = vec![0u16; bytes as usize / 2];
                    if FPDFAnnot_GetStringValue(annot, key, buffer.as_mut_ptr(), bytes) == bytes {
                        label = String::from_utf16_lossy(&buffer[..buffer.len() - 1]);
                    }
                }
                let label = label.trim();
                rows.push((index, if label.is_empty() { "PDF 주석".into() } else { label.into() }));
            }
            FPDFPage_CloseAnnot(annot);
        }
        FPDF_ClosePage(page);
    }
    rows
}

pub(super) fn sidebar_row(overlay: &UserOverlay) -> Option<(i32, &str)> {
    let kind = match overlay.kind {
        OverlayKind::Highlight | OverlayKind::AreaHighlight | OverlayKind::FreehandHighlight => "형광펜",
        OverlayKind::Underline => "밑줄",
        OverlayKind::Strikeout => "취소선",
        OverlayKind::RectShape => "사각형",
        OverlayKind::LineShape => "선",
        OverlayKind::Pencil => "연필",
        OverlayKind::StampApproved | OverlayKind::StampDraft => "스탬프",
        OverlayKind::Note => "메모",
        OverlayKind::Redaction => "가리기",
        OverlayKind::SignatureImage(_) => "서명",
        OverlayKind::FormText | OverlayKind::FormCheck | OverlayKind::FormRadio | OverlayKind::FormDropdown => return None,
    };
    let label = overlay.label.trim();
    Some((overlay.page_index, if label.is_empty() { kind } else { label }))
}

#[cfg(test)]
pub(super) unsafe fn annotation_count(doc: *mut c_void, index: i32) -> i32 {
    let page = FPDF_LoadPage(doc, index);
    let count = FPDFPage_GetAnnotCount(page);
    FPDF_ClosePage(page);
    count
}
