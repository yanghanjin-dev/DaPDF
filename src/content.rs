// Writes DaPDF edits that have no matching standard PDF annotation (watermark,
// background colour, form boxes, signature images, masking) into page content.
// Saved objects carry a "DaPDF" marked-content tag so DaPDF can lift them back
// into editable state on open, while other readers simply see page content.
use super::*;

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFText_LoadFont(doc: *mut c_void, data: *const u8, size: u32, font_type: c_int, cid: c_int) -> *mut c_void;
    fn FPDFText_LoadStandardFont(doc: *mut c_void, font: *const c_char) -> *mut c_void;
    fn FPDFFont_Close(font: *mut c_void);
    fn FPDFPageObj_CreateTextObj(doc: *mut c_void, font: *mut c_void, size: c_float) -> *mut c_void;
    fn FPDFPageObj_GetBounds(obj: *mut c_void, l: *mut c_float, b: *mut c_float, r: *mut c_float, t: *mut c_float) -> c_int;
    fn FPDFPageObj_SetStrokeColor(obj: *mut c_void, r: u32, g: u32, b: u32, a: u32) -> c_int;
    fn FPDFPageObj_SetStrokeWidth(obj: *mut c_void, width: c_float) -> c_int;
    fn FPDFPageObj_CreateNewPath(x: c_float, y: c_float) -> *mut c_void;
    fn FPDFPath_LineTo(path: *mut c_void, x: c_float, y: c_float) -> c_int;
    fn FPDFPage_InsertObjectAtIndex(page: *mut c_void, obj: *mut c_void, index: usize) -> c_int;
    fn FPDFPage_CountObjects(page: *mut c_void) -> c_int;
    fn FPDFPage_GetObject(page: *mut c_void, index: c_int) -> *mut c_void;
    fn FPDFPage_RemoveObject(page: *mut c_void, obj: *mut c_void) -> c_int;
    fn FPDFPageObj_Destroy(obj: *mut c_void);
    fn FPDFPageObj_GetType(obj: *mut c_void) -> c_int;
    fn FPDFPageObj_AddMark(obj: *mut c_void, name: *const c_char) -> *mut c_void;
    fn FPDFPageObj_CountMarks(obj: *mut c_void) -> c_int;
    fn FPDFPageObj_GetMark(obj: *mut c_void, index: c_ulong) -> *mut c_void;
    fn FPDFPageObjMark_GetName(mark: *mut c_void, buffer: *mut u16, buflen: c_ulong, out: *mut c_ulong) -> c_int;
    fn FPDFPageObjMark_SetStringParam(doc: *mut c_void, obj: *mut c_void, mark: *mut c_void, key: *const c_char, value: *const c_char) -> c_int;
    fn FPDFPageObjMark_GetParamStringValue(mark: *mut c_void, key: *const c_char, buffer: *mut u16, buflen: c_ulong, out: *mut c_ulong) -> c_int;
    fn FPDFPageObj_NewImageObj(doc: *mut c_void) -> *mut c_void;
    fn FPDFImageObj_SetBitmap(pages: *mut *mut c_void, count: c_int, obj: *mut c_void, bitmap: *mut c_void) -> c_int;
    fn FPDFImageObj_GetBitmap(obj: *mut c_void) -> *mut c_void;
    fn FPDFBitmap_GetWidth(bitmap: *mut c_void) -> c_int;
    fn FPDFBitmap_GetHeight(bitmap: *mut c_void) -> c_int;
    fn FPDFBitmap_GetFormat(bitmap: *mut c_void) -> c_int;
}

const MARK: &[u8] = b"DaPDF\0";
const KEY_OVERLAY: &[u8] = b"ov\0";
const KEY_WATERMARK: &[u8] = b"wm\0";
const KEY_BACKGROUND: &[u8] = b"bg\0";
const IMAGE_OBJECT: c_int = 3;

/// Edits that live outside the annotation layer.
pub(super) struct Decorations<'a> {
    pub overlays: &'a [UserOverlay],
    pub signatures: &'a [SignatureStampData],
    pub watermark: Option<&'a str>,
    pub tint: Option<(u8, u8, u8)>,
}

/// What DaPDF found when lifting tagged content back out of a document.
#[derive(Default)]
pub(super) struct Restored {
    pub overlays: Vec<(UserOverlay, Option<SignatureStampData>)>,
    pub watermark: Option<String>,
    pub tint: Option<(u8, u8, u8)>,
}

/// Annotation kinds are saved by `annotations`; everything else is page content.
pub(super) fn is_content_kind(kind: OverlayKind) -> bool {
    !matches!(kind, OverlayKind::Highlight | OverlayKind::AreaHighlight | OverlayKind::Underline |
        OverlayKind::Strikeout | OverlayKind::Pencil)
}

fn hex(text: &str) -> String { text.bytes().map(|b| format!("{:02x}", b)).collect() }
fn unhex(text: &str) -> Option<String> {
    if text.len() % 2 != 0 { return None; }
    let bytes: Option<Vec<u8>> = (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

fn kind_code(kind: OverlayKind) -> Option<u8> {
    Some(match kind {
        OverlayKind::Redaction => 10, OverlayKind::FormText => 11, OverlayKind::FormCheck => 12,
        OverlayKind::FormRadio => 13, OverlayKind::FormDropdown => 14, OverlayKind::SignatureImage(_) => 15,
        OverlayKind::RectShape => 20, OverlayKind::LineShape => 21, OverlayKind::StampApproved => 22,
        OverlayKind::StampDraft => 23, OverlayKind::Note => 24,
        _ => return None,
    })
}

pub(super) fn encode_overlay(overlay: &UserOverlay) -> Option<String> {
    let code = kind_code(overlay.kind)?;
    Some(format!("2;{};{};{};{};{};{};{}", code, overlay.x1, overlay.y1, overlay.x2, overlay.y2,
        overlay.checked as u8, hex(&overlay.label)))
}

/// Decodes an overlay. Signature images get index 0; the caller re-points it.
pub(super) fn decode_overlay(value: &str, page: i32) -> Option<UserOverlay> {
    let fields: Vec<&str> = value.split(';').collect();
    if fields.len() != 8 || fields[0] != "2" { return None; }
    let kind = match fields[1] {
        "10" => OverlayKind::Redaction, "11" => OverlayKind::FormText, "12" => OverlayKind::FormCheck,
        "13" => OverlayKind::FormRadio, "14" => OverlayKind::FormDropdown, "15" => OverlayKind::SignatureImage(0),
        "20" => OverlayKind::RectShape, "21" => OverlayKind::LineShape, "22" => OverlayKind::StampApproved,
        "23" => OverlayKind::StampDraft, "24" => OverlayKind::Note, _ => return None,
    };
    let numbers: Vec<f64> = fields[2..6].iter().map(|v| v.parse().ok()).collect::<Option<_>>()?;
    if numbers.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v)) { return None; }
    let checked = match fields[6] { "0" => false, "1" => true, _ => return None };
    Some(UserOverlay { page_index: page, kind, x1: numbers[0], y1: numbers[1], x2: numbers[2], y2: numbers[3],
        points: Vec::new(), label: unhex(fields[7])?, checked })
}

/// Transparency for signature pixels, shared by image loading and reopening.
/// Near-white paper becomes transparent so a scanned signature sits on the page.
pub(super) fn signature_alpha(r: u8, g: u8, b: u8) -> u8 {
    if r >= 242 && g >= 242 && b >= 242 { 0 }
    else if r >= 220 && g >= 220 && b >= 220 {
        let lum = ((r as u32 + g as u32 + b as u32) / 3).saturating_sub(200);
        255u32.saturating_sub(lum * 4).min(255) as u8
    } else { 255 }
}

pub(super) fn signature_from_bgra(width: i32, height: i32, raw_bgra: Vec<u8>) -> SignatureStampData {
    let mut pm_bgra = raw_bgra.clone();
    for px in pm_bgra.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for c in &mut px[..3] { *c = (*c as u32 * a / 255) as u8; }
    }
    SignatureStampData { width, height, pm_bgra, raw_bgra }
}

struct Fonts { doc: *mut c_void, latin: *mut c_void, unicode: *mut c_void, unicode_tried: bool }
impl Fonts {
    unsafe fn new(doc: *mut c_void) -> Self {
        Fonts { doc, latin: FPDFText_LoadStandardFont(doc, b"Helvetica\0".as_ptr() as _), unicode: null_mut(), unicode_tried: false }
    }
    /// Korean and other non-Latin text needs an embedded font; Malgun Gothic
    /// ships with every supported Windows version.
    unsafe fn for_text(&mut self, text: &str) -> Result<*mut c_void, String> {
        if text.is_ascii() {
            return if self.latin.is_null() { Err("기본 글꼴을 불러올 수 없습니다".into()) } else { Ok(self.latin) };
        }
        if !self.unicode_tried {
            self.unicode_tried = true;
            let windows = env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
            for name in ["malgun.ttf", "NanumGothic.ttf", "arialuni.ttf"] {
                if let Ok(data) = fs::read(Path::new(&windows).join("Fonts").join(name)) {
                    let font = FPDFText_LoadFont(self.doc, data.as_ptr(), data.len() as u32, 2, 1);
                    if !font.is_null() { self.unicode = font; break; }
                }
            }
        }
        if self.unicode.is_null() { Err("한글 글꼴(맑은 고딕)을 찾을 수 없어 저장할 수 없습니다".into()) } else { Ok(self.unicode) }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            if !self.latin.is_null() { FPDFFont_Close(self.latin); }
            if !self.unicode.is_null() { FPDFFont_Close(self.unicode); }
        }
    }
}

struct PageWriter<'a> { doc: *mut c_void, page: *mut c_void, w: f64, h: f64, fonts: &'a mut Fonts, tag: bool }
impl PageWriter<'_> {
    /// Tags and inserts an object. `value` is the key/value that restores the edit.
    unsafe fn insert(&mut self, obj: *mut c_void, value: Option<(&[u8], &str)>, index: Option<usize>) -> Result<(), String> {
        if obj.is_null() { return Err("PDF 객체 생성 실패".into()); }
        if self.tag {
            let mark = FPDFPageObj_AddMark(obj, MARK.as_ptr() as _);
            if mark.is_null() { FPDFPageObj_Destroy(obj); return Err("PDF 표시 정보 생성 실패".into()); }
            if let Some((key, text)) = value {
                let text = CString::new(text).map_err(|_| "잘못된 저장 정보")?;
                if FPDFPageObjMark_SetStringParam(self.doc, obj, mark, key.as_ptr() as _, text.as_ptr()) == 0 {
                    FPDFPageObj_Destroy(obj); return Err("PDF 표시 정보 저장 실패".into());
                }
            }
        }
        match index {
            Some(i) => if FPDFPage_InsertObjectAtIndex(self.page, obj, i) == 0 { FPDFPageObj_Destroy(obj); return Err("PDF 객체 삽입 실패".into()); },
            None => FPDFPage_InsertObject(self.page, obj),
        }
        Ok(())
    }
    unsafe fn rect(&mut self, l: f64, b: f64, w: f64, h: f64, fill: Option<(u8, u8, u8, u8)>, stroke: Option<((u8, u8, u8), f32)>) -> *mut c_void {
        let obj = FPDFPageObj_CreateNewRect(l as f32, b as f32, w as f32, h as f32);
        if obj.is_null() { return obj; }
        if let Some((r, g, b, a)) = fill { FPDFPageObj_SetFillColor(obj, r as u32, g as u32, b as u32, a as u32); }
        if let Some(((r, g, b), width)) = stroke { FPDFPageObj_SetStrokeColor(obj, r as u32, g as u32, b as u32, 255); FPDFPageObj_SetStrokeWidth(obj, width); }
        FPDFPath_SetDrawMode(obj, if fill.is_some() { 1 } else { 0 }, stroke.is_some() as c_int);
        obj
    }
    unsafe fn line(&mut self, points: &[(f64, f64)], color: (u8, u8, u8), width: f32) -> *mut c_void {
        let obj = FPDFPageObj_CreateNewPath(points[0].0 as f32, points[0].1 as f32);
        if obj.is_null() { return obj; }
        for (x, y) in &points[1..] { FPDFPath_LineTo(obj, *x as f32, *y as f32); }
        FPDFPageObj_SetStrokeColor(obj, color.0 as u32, color.1 as u32, color.2 as u32, 255);
        FPDFPageObj_SetStrokeWidth(obj, width);
        FPDFPath_SetDrawMode(obj, 0, 1);
        obj
    }
    unsafe fn text(&mut self, text: &str, size: f32, color: (u8, u8, u8, u8)) -> Result<*mut c_void, String> {
        let font = self.fonts.for_text(text)?;
        let obj = FPDFPageObj_CreateTextObj(self.doc, font, size);
        if obj.is_null() { return Err("PDF 텍스트 생성 실패".into()); }
        if FPDFText_SetText(obj, to_wstring(text).as_ptr()) == 0 { FPDFPageObj_Destroy(obj); return Err("PDF 텍스트 설정 실패".into()); }
        FPDFPageObj_SetFillColor(obj, color.0 as u32, color.1 as u32, color.2 as u32, color.3 as u32);
        Ok(obj)
    }
    fn text_width(obj: *mut c_void) -> f64 {
        let (mut l, mut b, mut r, mut t) = (0.0, 0.0, 0.0, 0.0);
        unsafe { FPDFPageObj_GetBounds(obj, &mut l, &mut b, &mut r, &mut t); }
        (r - l).max(0.0) as f64
    }

    unsafe fn background(&mut self, (r, g, b): (u8, u8, u8)) -> Result<(), String> {
        let (mut l, mut bt, mut rt, mut t) = (0.0f32, 0.0f32, self.w as f32, self.h as f32);
        FPDFPage_GetMediaBox(self.page, &mut l, &mut bt, &mut rt, &mut t);
        let obj = self.rect(l as f64, bt as f64, (rt - l) as f64, (t - bt) as f64, Some((r, g, b, 255)), None);
        self.insert(obj, Some((KEY_BACKGROUND, &format!("{},{},{}", r, g, b))), Some(0))
    }

    unsafe fn watermark(&mut self, text: &str) -> Result<(), String> {
        let size = (self.w.min(self.h) / 16.0).clamp(18.0, 48.0) as f32;
        for step in [-0.25, 0.0, 0.25] {
            let obj = self.text(text, size, (208, 144, 144, 110))?;
            let width = Self::text_width(obj);
            let x = (self.w - width) / 2.0;
            let y = self.h * (0.5 - step) - size as f64;
            FPDFPageObj_Transform(obj, 1.0, 0.0, 0.0, 1.0, x, y);
            self.insert(obj, Some((KEY_WATERMARK, &hex(text))), None)?;
        }
        Ok(())
    }

    unsafe fn overlay(&mut self, ov: &UserOverlay, signatures: &[SignatureStampData]) -> Result<(), String> {
        let Some(code) = encode_overlay(ov) else { return Ok(()) };
        let restore = Some((KEY_OVERLAY, code.as_str()));
        let (w, h) = (self.w, self.h);
        let left = ov.x1.min(ov.x2) * w;
        let top = (1.0 - ov.y1.min(ov.y2)) * h;
        let box_w = (ov.x2 - ov.x1).abs() * w;
        let box_h = (ov.y2 - ov.y1).abs() * h;
        // The first inserted object holds the restore data; the rest only carry the tag.
        match ov.kind {
            OverlayKind::Redaction => {
                let (bw, bh) = (box_w.max(4.0), box_h.max(4.0));
                let obj = self.rect(left, top - bh, bw, bh, Some((0, 0, 0, 255)), None);
                self.insert(obj, restore, None)
            }
            OverlayKind::FormText | OverlayKind::FormDropdown => {
                let (bw, bh) = (box_w.max(100.0), box_h.max(20.0));
                let frame = self.rect(left, top - bh, bw, bh, Some((232, 244, 255, 255)), Some(((51, 102, 153), 0.75)));
                self.insert(frame, restore, None)?;
                if !ov.label.is_empty() {
                    let size = (bh * 0.6).min(11.0).max(6.0) as f32;
                    let obj = self.text(&ov.label, size, (0, 34, 68, 255))?;
                    FPDFPageObj_Transform(obj, 1.0, 0.0, 0.0, 1.0, left + 4.0, top - bh / 2.0 - size as f64 * 0.35);
                    self.insert(obj, None, None)?;
                }
                Ok(())
            }
            OverlayKind::FormCheck | OverlayKind::FormRadio => {
                let s = 14.0;
                let frame = self.rect(left, top - s, s, s, Some((255, 255, 255, 255)), Some(((0, 0, 0), 0.75)));
                self.insert(frame, restore, None)?;
                if ov.checked {
                    let mark = if ov.kind == OverlayKind::FormRadio {
                        self.rect(left + 4.0, top - s + 4.0, s - 8.0, s - 8.0, Some((0, 0, 0, 255)), None)
                    } else {
                        self.line(&[(left + 3.0, top - 7.5), (left + 6.0, top - 11.0), (left + 11.5, top - 3.0)], (0, 0, 0), 1.5)
                    };
                    self.insert(mark, None, None)?;
                }
                Ok(())
            }
            OverlayKind::SignatureImage(index) => {
                let sig = signatures.get(index).ok_or("서명 이미지 정보를 찾을 수 없습니다")?;
                let bitmap = FPDFBitmap_Create(sig.width, sig.height, 1);
                if bitmap.is_null() { return Err("서명 이미지 생성 실패".into()); }
                let buffer = FPDFBitmap_GetBuffer(bitmap);
                let stride = FPDFBitmap_GetStride(bitmap) as usize;
                let row = sig.width as usize * 4;
                for y in 0..sig.height as usize {
                    let dst = std::slice::from_raw_parts_mut(buffer.add(y * stride), row);
                    dst.copy_from_slice(&sig.raw_bgra[y * row..(y + 1) * row]);
                    // Transparent pixels become white so reopening can recover the mask.
                    for px in dst.chunks_exact_mut(4) { if px[3] == 0 { px[0] = 255; px[1] = 255; px[2] = 255; } }
                }
                let obj = FPDFPageObj_NewImageObj(self.doc);
                let mut page = self.page;
                if obj.is_null() || FPDFImageObj_SetBitmap(&mut page, 1, obj, bitmap) == 0 {
                    FPDFBitmap_Destroy(bitmap);
                    if !obj.is_null() { FPDFPageObj_Destroy(obj); }
                    return Err("서명 이미지 저장 실패".into());
                }
                FPDFBitmap_Destroy(bitmap);
                let (bw, bh) = (box_w.max(24.0), box_h.max(18.0));
                FPDFPageObj_Transform(obj, bw, 0.0, 0.0, bh, left, top - bh);
                self.insert(obj, restore, None)
            }
            OverlayKind::RectShape => {
                let obj = self.rect(left, top - box_h, box_w, box_h, None, Some(((255, 0, 0), 1.5)));
                self.insert(obj, restore, None)
            }
            OverlayKind::LineShape => {
                let obj = self.line(&[(ov.x1 * w, (1.0 - ov.y1) * h), (ov.x2 * w, (1.0 - ov.y2) * h)], (0, 68, 255), 1.5);
                self.insert(obj, restore, None)
            }
            OverlayKind::StampApproved | OverlayKind::StampDraft | OverlayKind::Note => {
                let (fill, ink) = match ov.kind {
                    OverlayKind::StampApproved => ((34, 136, 34), (255, 255, 255)),
                    OverlayKind::StampDraft => ((0, 68, 170), (255, 255, 255)),
                    _ => ((255, 255, 136), (0, 0, 0)),
                };
                let top = (1.0 - ov.y1) * h;
                let left = ov.x1 * w;
                let frame = self.rect(left, top - 24.0, 112.0, 24.0, Some((fill.0, fill.1, fill.2, 255)), None);
                self.insert(frame, restore, None)?;
                if !ov.label.is_empty() {
                    let obj = self.text(&ov.label, 10.0, (ink.0, ink.1, ink.2, 255))?;
                    FPDFPageObj_Transform(obj, 1.0, 0.0, 0.0, 1.0, left + 6.0, top - 16.0);
                    self.insert(obj, None, None)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFPage_GetMediaBox(page: *mut c_void, l: *mut c_float, b: *mut c_float, r: *mut c_float, t: *mut c_float) -> c_int;
}

/// Draws decorations into `doc`. With `tag`, objects are marked so that
/// `take_restorable` can turn them back into editable state; without it the
/// result is permanent (used by flattening). `only_page` limits the pages.
pub(super) unsafe fn write(doc: *mut c_void, edits: &Decorations, tag: bool, only_page: Option<i32>) -> Result<(), String> {
    let mut fonts = Fonts::new(doc);
    for index in 0..FPDF_GetPageCount(doc) {
        if only_page.is_some_and(|p| p != index) { continue; }
        let page_overlays: Vec<_> = edits.overlays.iter().filter(|o| o.page_index == index && is_content_kind(o.kind)).collect();
        if page_overlays.is_empty() && edits.watermark.is_none() && edits.tint.is_none() { continue; }
        let page = FPDF_LoadPage(doc, index);
        if page.is_null() { return Err("편집 내용을 저장할 페이지를 열 수 없습니다".into()); }
        let mut writer = PageWriter { doc, page, w: FPDF_GetPageWidth(page), h: FPDF_GetPageHeight(page), fonts: &mut fonts, tag };
        let result = (|| {
            if let Some(tint) = edits.tint { writer.background(tint)?; }
            for overlay in &page_overlays { writer.overlay(overlay, edits.signatures)?; }
            if let Some(text) = edits.watermark { writer.watermark(text)?; }
            if FPDFPage_GenerateContent(page) == 0 { return Err("페이지 내용 생성 실패".to_string()); }
            Ok(())
        })();
        FPDF_ClosePage(page);
        result?;
    }
    Ok(())
}

unsafe fn mark_string(mark: *mut c_void, key: &[u8]) -> Option<String> {
    let mut size: c_ulong = 0;
    if FPDFPageObjMark_GetParamStringValue(mark, key.as_ptr() as _, null_mut(), 0, &mut size) == 0 || size < 2 || size > 16_000_000 { return None; }
    let mut buffer = vec![0u16; (size as usize + 1) / 2];
    if FPDFPageObjMark_GetParamStringValue(mark, key.as_ptr() as _, buffer.as_mut_ptr(), size, &mut size) == 0 { return None; }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

unsafe fn dapdf_mark(obj: *mut c_void) -> Option<*mut c_void> {
    for i in 0..FPDFPageObj_CountMarks(obj).max(0) {
        let mark = FPDFPageObj_GetMark(obj, i as c_ulong);
        if mark.is_null() { continue; }
        let mut name = [0u16; 32];
        let mut len: c_ulong = 0;
        if FPDFPageObjMark_GetName(mark, name.as_mut_ptr(), (name.len() * 2) as c_ulong, &mut len) != 0
            && String::from_utf16_lossy(&name[..(len as usize / 2).saturating_sub(1).min(name.len())]) == "DaPDF" {
            return Some(mark);
        }
    }
    None
}

unsafe fn image_to_signature(obj: *mut c_void) -> Option<SignatureStampData> {
    let bitmap = FPDFImageObj_GetBitmap(obj);
    if bitmap.is_null() { return None; }
    let (width, height, format) = (FPDFBitmap_GetWidth(bitmap), FPDFBitmap_GetHeight(bitmap), FPDFBitmap_GetFormat(bitmap));
    let bpp = match format { 1 => 1, 2 => 3, 3 | 4 => 4, _ => 0 };
    let result = if bpp == 0 || width <= 0 || height <= 0 || width > 8192 || height > 8192 { None } else {
        let stride = FPDFBitmap_GetStride(bitmap) as usize;
        let buffer = FPDFBitmap_GetBuffer(bitmap);
        let mut raw = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height as usize {
            let row = std::slice::from_raw_parts(buffer.add(y * stride), width as usize * bpp);
            for px in row.chunks_exact(bpp) {
                let (b, g, r) = if bpp == 1 { (px[0], px[0], px[0]) } else { (px[0], px[1], px[2]) };
                raw.extend_from_slice(&[b, g, r, signature_alpha(r, g, b)]);
            }
        }
        Some(signature_from_bgra(width, height, raw))
    };
    FPDFBitmap_Destroy(bitmap);
    result
}

/// Removes DaPDF-tagged content from `doc` and returns it as editable state.
pub(super) unsafe fn take_restorable(doc: *mut c_void) -> Restored {
    let mut restored = Restored::default();
    for index in 0..FPDF_GetPageCount(doc) {
        let page = FPDF_LoadPage(doc, index);
        if page.is_null() { continue; }
        let mut found = Vec::new();
        let mut removed = false;
        for i in (0..FPDFPage_CountObjects(page)).rev() {
            let obj = FPDFPage_GetObject(page, i);
            if obj.is_null() { continue; }
            let Some(mark) = dapdf_mark(obj) else { continue };
            if let Some(value) = mark_string(mark, KEY_OVERLAY) {
                if let Some(overlay) = decode_overlay(&value, index) {
                    let image = if matches!(overlay.kind, OverlayKind::SignatureImage(_)) {
                        if FPDFPageObj_GetType(obj) != IMAGE_OBJECT { continue; }
                        match image_to_signature(obj) { Some(image) => Some(image), None => continue }
                    } else { None };
                    found.push((overlay, image));
                }
            } else if let Some(value) = mark_string(mark, KEY_WATERMARK) {
                if restored.watermark.is_none() { restored.watermark = unhex(&value); }
            } else if let Some(value) = mark_string(mark, KEY_BACKGROUND) {
                let parts: Vec<u8> = value.split(',').filter_map(|v| v.parse().ok()).collect();
                if restored.tint.is_none() && parts.len() == 3 { restored.tint = Some((parts[0], parts[1], parts[2])); }
            }
            if FPDFPage_RemoveObject(page, obj) != 0 { FPDFPageObj_Destroy(obj); removed = true; }
        }
        if removed { FPDFPage_GenerateContent(page); }
        FPDF_ClosePage(page);
        found.reverse();
        restored.overlays.extend(found);
    }
    restored
}

impl AppState {
    /// Writes every edit (annotations and page content) into a document copy.
    pub(super) unsafe fn write_edits(&self, doc: *mut c_void) -> Result<(), String> {
        annotations::write_overlays(doc, &self.overlays)?;
        write(doc, &Decorations { overlays: &self.overlays, signatures: &self.signatures,
            watermark: self.watermark_text.as_deref(), tint: self.page_bg_tint }, true, None)
    }

    /// Lifts saved DaPDF edits out of the open document. When `adopt_document_settings`
    /// is false (merging), the existing watermark and background win.
    pub(super) unsafe fn restore_edits(&mut self, adopt_document_settings: bool) {
        let restored = take_restorable(self.doc);
        if adopt_document_settings || self.watermark_text.is_none() { if restored.watermark.is_some() { self.watermark_text = restored.watermark; } }
        if adopt_document_settings || self.page_bg_tint.is_none() { if restored.tint.is_some() { self.page_bg_tint = restored.tint; } }
        for (mut overlay, image) in restored.overlays {
            if let Some(image) = image {
                self.signatures.push(image);
                overlay.kind = OverlayKind::SignatureImage(self.signatures.len() - 1);
                self.active_sig_idx = Some(self.signatures.len() - 1);
            }
            self.overlays.push(overlay);
        }
    }
}

#[cfg(test)]
pub(super) unsafe fn object_count(doc: *mut c_void, index: i32) -> i32 {
    let page = FPDF_LoadPage(doc, index);
    let count = FPDFPage_CountObjects(page);
    FPDF_ClosePage(page);
    count
}
