//! Builds the PDF that leaves the program (save, print, extract, split).
//! The editable document and its overlays are never modified here.
use super::*;
use annotations::PdfDocument;
use std::collections::HashSet;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct Matrix { pub a: f32, pub b: f32, pub c: f32, pub d: f32, pub e: f32, pub f: f32 }

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFPageObj_NewImageObj(doc: *mut c_void) -> *mut c_void;
    fn FPDFImageObj_SetBitmap(pages: *mut *mut c_void, count: c_int, object: *mut c_void, bitmap: *mut c_void) -> c_int;
    fn FPDFPageObj_SetMatrix(object: *mut c_void, matrix: *const Matrix) -> c_int;
    fn FPDFPageObj_Destroy(object: *mut c_void);
    fn FPDFPage_InsertObjectAtIndex(page: *mut c_void, object: *mut c_void, index: usize) -> c_int;
    fn FPDFPage_CountObjects(page: *mut c_void) -> c_int;
    fn FPDFPage_GetObject(page: *mut c_void, index: c_int) -> *mut c_void;
    fn FPDFPage_RemoveObject(page: *mut c_void, object: *mut c_void) -> c_int;
    fn FPDFPage_SetMediaBox(page: *mut c_void, left: f32, bottom: f32, right: f32, top: f32);
    fn FPDFPage_GetAnnotCount(page: *mut c_void) -> c_int;
    fn FPDFPage_GetAnnot(page: *mut c_void, index: c_int) -> *mut c_void;
    fn FPDFPage_CloseAnnot(annot: *mut c_void);
    fn FPDFPage_RemoveAnnot(page: *mut c_void, index: c_int) -> c_int;
    fn FPDFAnnot_GetSubtype(annot: *mut c_void) -> c_int;
    fn FPDF_NewXObjectFromPage(dest: *mut c_void, source: *mut c_void, index: c_int) -> *mut c_void;
    fn FPDF_CloseXObject(xobject: *mut c_void);
    fn FPDF_NewFormObjectFromXObject(xobject: *mut c_void) -> *mut c_void;
}

/// PDFium reads from `bytes` until the document closes; fields drop in order.
pub(super) struct Export { doc: PdfDocument, _bytes: Vec<u8> }
impl Export {
    unsafe fn load(bytes: Vec<u8>, password: Option<&CStr>) -> Result<Self, String> {
        Ok(Self { doc: PdfDocument::from_bytes_with(&bytes, password)?, _bytes: bytes })
    }
    pub fn doc(&self) -> *mut c_void { self.doc.0 }
}

pub(super) struct Page(pub *mut c_void);
impl Page {
    pub unsafe fn load(doc: *mut c_void, index: i32) -> Result<Self, String> {
        let page = FPDF_LoadPage(doc, index);
        if page.is_null() { Err(format!("{}페이지를 열 수 없습니다", index + 1)) } else { Ok(Self(page)) }
    }
    pub unsafe fn size(&self) -> (f64, f64) { (FPDF_GetPageWidth(self.0), FPDF_GetPageHeight(self.0)) }
    // Overlays use the displayed page, normalized from its top-left corner.
    // PDFium resolves /Rotate, CropBox and a shifted page origin.
    unsafe fn point(&self, x: i32, y: i32) -> (f64, f64) {
        const N: c_int = 1 << 20;
        let (mut px, mut py) = (0.0, 0.0);
        FPDF_DeviceToPage(self.0, 0, 0, N, N, 0, x * N, y * N, &mut px, &mut py);
        (px, py)
    }
    unsafe fn basis(&self) -> [(f64, f64); 3] {
        let (o, r, d) = (self.point(0, 0), self.point(1, 0), self.point(0, 1));
        [o, (r.0 - o.0, r.1 - o.1), (d.0 - o.0, d.1 - o.1)]
    }
    /// Displayed position (0..1 from the top-left corner) to PDF coordinates.
    pub unsafe fn to_page(&self, x: f64, y: f64) -> (f64, f64) {
        let [o, u, v] = self.basis();
        (o.0 + u.0 * x + v.0 * y, o.1 + u.1 * x + v.1 * y)
    }
    /// PDF coordinates to the displayed position.
    pub unsafe fn to_displayed(&self, px: f64, py: f64) -> (f64, f64) {
        let [o, u, v] = self.basis();
        let det = u.0 * v.1 - u.1 * v.0;
        if det == 0.0 { return (0.0, 0.0); }
        let (dx, dy) = (px - o.0, py - o.1);
        ((dx * v.1 - dy * v.0) / det, (u.0 * dy - u.1 * dx) / det)
    }
    /// A PDF rectangle as displayed x1, y1, x2, y2.
    pub unsafe fn displayed_rect(&self, r: &PdfRect) -> [f64; 4] {
        let (a, b) = (self.to_displayed(r.left, r.top), self.to_displayed(r.right, r.bottom));
        [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
    }
    /// Unrotated, and starting at the PDF origin.
    pub unsafe fn is_plain(&self) -> bool {
        let ([o, u, v], (w, h)) = (self.basis(), self.size());
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        near(o.0, 0.0) && near(o.1, h) && near(u.0, w) && near(u.1, 0.0) && near(v.0, 0.0) && near(v.1, -h)
    }
    /// Maps the unit square onto a rectangle of the displayed page.
    pub unsafe fn place(&self, x1: f64, y1: f64, x2: f64, y2: f64) -> Matrix {
        let at = |x: f64, y: f64| self.to_page(x, y);
        let (origin, right, up) = (at(x1, y2), at(x2, y2), at(x1, y1));
        Matrix {
            a: (right.0 - origin.0) as f32, b: (right.1 - origin.1) as f32,
            c: (up.0 - origin.0) as f32, d: (up.1 - origin.1) as f32,
            e: origin.0 as f32, f: origin.1 as f32,
        }
    }
    pub unsafe fn finish(&self) -> Result<(), String> {
        if FPDFPage_GenerateContent(self.0) == 0 { Err("페이지 내용 저장 실패".into()) } else { Ok(()) }
    }
}
impl Drop for Page { fn drop(&mut self) { unsafe { FPDF_ClosePage(self.0); } } }

struct Bitmap(*mut c_void);
impl Drop for Bitmap { fn drop(&mut self) { unsafe { FPDFBitmap_Destroy(self.0); } } }
impl Bitmap {
    unsafe fn new(width: i32, height: i32, alpha: bool) -> Result<Self, String> {
        let bitmap = FPDFBitmap_Create(width, height, c_int::from(alpha));
        if bitmap.is_null() { Err("이미지 메모리 할당 실패".into()) } else { Ok(Self(bitmap)) }
    }
    unsafe fn pixels(&mut self, height: i32) -> (&mut [u8], usize) {
        let stride = FPDFBitmap_GetStride(self.0) as usize;
        (std::slice::from_raw_parts_mut(FPDFBitmap_GetBuffer(self.0), stride * height as usize), stride)
    }
    unsafe fn image_object(&self, doc: *mut c_void, matrix: &Matrix) -> Result<*mut c_void, String> {
        let object = FPDFPageObj_NewImageObj(doc);
        if object.is_null() { return Err("이미지 객체 생성 실패".into()); }
        if FPDFImageObj_SetBitmap(null_mut(), 0, object, self.0) == 0 || FPDFPageObj_SetMatrix(object, matrix) == 0 {
            FPDFPageObj_Destroy(object);
            return Err("이미지 객체 저장 실패".into());
        }
        Ok(object)
    }
}

pub(super) unsafe fn image_object(doc: *mut c_void, width: i32, height: i32, bgra: &[u8], matrix: &Matrix) -> Result<*mut c_void, String> {
    let mut bitmap = Bitmap::new(width, height, true)?;
    let (pixels, stride) = bitmap.pixels(height);
    let row = width as usize * 4;
    for (target, source) in pixels.chunks_exact_mut(stride).zip(bgra.chunks_exact(row)) {
        target[..row].copy_from_slice(source);
    }
    bitmap.image_object(doc, matrix)
}

/// Transparent raster from the on-screen text painter, so Korean text is kept.
/// Returns the image and its pixels per point.
pub(super) unsafe fn text_image(text: &str, points: f64) -> Option<(watermark::Image, f64)> {
    const SCALE: f64 = 4.0;
    let settings = watermark::Settings { size: points, color: 0x00141414, ..watermark::Settings::default() };
    watermark::text_stamp(text, &settings, SCALE).map(|image| (image, SCALE))
}

unsafe fn bake_background(doc: *mut c_void, index: i32, tint: (u8, u8, u8)) -> Result<(), String> {
    let page = Page::load(doc, index)?;
    let m = page.place(0.0, 0.0, 1.0, 1.0);
    let (x, y) = (m.e.min(m.e + m.a + m.c), m.f.min(m.f + m.b + m.d));
    let rect = FPDFPageObj_CreateNewRect(x, y, (m.a + m.c).abs(), (m.b + m.d).abs());
    if rect.is_null() { return Err("배경 생성 실패".into()); }
    FPDFPageObj_SetFillColor(rect, tint.0.into(), tint.1.into(), tint.2.into(), 255);
    FPDFPath_SetDrawMode(rect, 1, 0);
    if FPDFPage_InsertObjectAtIndex(page.0, rect, 0) == 0 {
        FPDFPageObj_Destroy(rect);
        return Err("배경 저장 실패".into());
    }
    page.finish()
}

/// One shared form XObject per displayed page size keeps long files small.
unsafe fn bake_watermark(doc: *mut c_void, text: &str, settings: &watermark::Settings) -> Result<(), String> {
    let mut sizes: HashMap<(i64, i64), Vec<i32>> = HashMap::new();
    for index in 0..FPDF_GetPageCount(doc) {
        let (w, h) = Page::load(doc, index)?.size();
        sizes.entry(((w * 100.0).round() as i64, (h * 100.0).round() as i64)).or_default().push(index);
    }
    for ((w, h), indices) in sizes {
        let (w, h) = (w as f64 / 100.0, h as f64 / 100.0);
        let scale = (150.0 / 72.0_f64).min(3000.0 / w.max(h).max(1.0));
        let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
        let mut bitmap = Bitmap::new(pw, ph, true)?;
        FPDFBitmap_FillRect(bitmap.0, 0, 0, pw, ph, 0);
        let (pixels, stride) = bitmap.pixels(ph);
        watermark::paint(pixels, pw, ph, stride, w, text, settings);
        let source = FPDF_CreateNewDocument();
        if source.is_null() { return Err("워터마크 문서 생성 실패".into()); }
        let source = PdfDocument(source);
        {
            let raw = FPDFPage_New(source.0, 0, w, h);
            if raw.is_null() { return Err("워터마크 페이지 생성 실패".into()); }
            let page = Page(raw);
            let matrix = Matrix { a: w as f32, b: 0.0, c: 0.0, d: h as f32, e: 0.0, f: 0.0 };
            FPDFPage_InsertObject(page.0, bitmap.image_object(source.0, &matrix)?);
            page.finish()?;
        }
        let xobject = FPDF_NewXObjectFromPage(doc, source.0, 0);
        if xobject.is_null() { return Err("워터마크 저장 실패".into()); }
        let result = indices.into_iter().try_for_each(|index| {
            let page = Page::load(doc, index)?;
            let object = FPDF_NewFormObjectFromXObject(xobject);
            if object.is_null() { return Err("워터마크 객체 생성 실패".to_string()); }
            let m = page.place(0.0, 0.0, 1.0, 1.0);
            let (w, h) = (w as f32, h as f32);
            let matrix = Matrix { a: m.a / w, b: m.b / w, c: m.c / h, d: m.d / h, e: m.e, f: m.f };
            FPDFPageObj_SetMatrix(object, &matrix);
            let inserted = if settings.behind {
                FPDFPage_InsertObjectAtIndex(page.0, object, 0)
            } else {
                FPDFPage_InsertObject(page.0, object);
                1
            };
            if inserted == 0 {
                FPDFPageObj_Destroy(object);
                return Err("워터마크 객체 저장 실패".into());
            }
            page.finish()
        });
        FPDF_CloseXObject(xobject);
        result?;
    }
    Ok(())
}

unsafe fn bake_signature(doc: *mut c_void, overlay: &UserOverlay, image: &SignatureStampData) -> Result<(), String> {
    let page = Page::load(doc, overlay.page_index)?;
    let (w, h) = page.size();
    let (x1, y1) = (overlay.x1.min(overlay.x2), overlay.y1.min(overlay.y2));
    let x2 = overlay.x1.max(overlay.x2).max(x1 + 24.0 / w.max(1.0));
    let y2 = overlay.y1.max(overlay.y2).max(y1 + 18.0 / h.max(1.0));
    let object = image_object(doc, image.width, image.height, &image.raw_bgra, &page.place(x1, y1, x2, y2))?;
    FPDFPage_InsertObject(page.0, object);
    page.finish()
}

/// Replaces the whole page with a picture that already contains the black
/// boxes. Text, images, vectors, links and annotations of that page are gone.
unsafe fn redact_page(doc: *mut c_void, index: i32, boxes: &[&UserOverlay]) -> Result<(), String> {
    let page = Page::load(doc, index)?;
    for i in 0..FPDFPage_GetAnnotCount(page.0) {
        let annot = FPDFPage_GetAnnot(page.0, i);
        if annot.is_null() { continue; }
        let widget = FPDFAnnot_GetSubtype(annot) == 20;
        FPDFPage_CloseAnnot(annot);
        // Form values also live outside the page, so removal cannot be promised.
        if widget { return Err(format!("{}페이지에 PDF 양식 필드가 있어 마스킹을 안전하게 저장할 수 없습니다", index + 1)); }
    }
    let (w, h) = page.size();
    let scale = (200.0 / 72.0_f64).min(4000.0 / w.max(h).max(1.0));
    let (pw, ph) = ((w * scale).round().max(1.0) as i32, (h * scale).round().max(1.0) as i32);
    let bitmap = Bitmap::new(pw, ph, false)?;
    FPDFBitmap_FillRect(bitmap.0, 0, 0, pw, ph, 0xFFFFFFFF);
    FPDF_RenderPageBitmap(bitmap.0, page.0, 0, 0, pw, ph, 0, FPDF_ANNOT);
    for mark in boxes {
        let (x1, y1) = ((mark.x1.min(mark.x2) * pw as f64).floor() as i32, (mark.y1.min(mark.y2) * ph as f64).floor() as i32);
        let (x2, y2) = ((mark.x1.max(mark.x2) * pw as f64).ceil() as i32, (mark.y1.max(mark.y2) * ph as f64).ceil() as i32);
        FPDFBitmap_FillRect(bitmap.0, x1, y1, (x2 - x1).max(2), (y2 - y1).max(2), 0xFF000000);
    }
    for i in (0..FPDFPage_GetAnnotCount(page.0)).rev() {
        if FPDFPage_RemoveAnnot(page.0, i) == 0 { return Err("마스킹 페이지의 주석 제거 실패".into()); }
    }
    while FPDFPage_CountObjects(page.0) > 0 {
        let object = FPDFPage_GetObject(page.0, 0);
        if object.is_null() || FPDFPage_RemoveObject(page.0, object) == 0 { return Err("마스킹 페이지의 원문 제거 실패".into()); }
        FPDFPageObj_Destroy(object);
    }
    FPDFPage_SetRotation(page.0, 0);
    FPDFPage_SetMediaBox(page.0, 0.0, 0.0, w as f32, h as f32);
    FPDFPage_SetCropBox(page.0, 0.0, 0.0, w as f32, h as f32);
    let matrix = Matrix { a: w as f32, b: 0.0, c: 0.0, d: h as f32, e: 0.0, f: 0.0 };
    FPDFPage_InsertObject(page.0, bitmap.image_object(doc, &matrix)?);
    page.finish()
}

impl AppState {
    pub(super) fn has_redactions(&self) -> bool {
        self.overlays.iter().any(|overlay| overlay.kind == OverlayKind::Redaction)
    }

    /// A finished copy containing everything visible in the editor.
    pub(super) fn export_copy(&self) -> Result<Export, String> {
        if self.doc.is_null() { return Err("열려 있는 문서가 없습니다.".into()); }
        unsafe {
            let copy = Export::load(annotations::serialize_document(self.doc, None)?, self.password.as_deref())?;
            let doc = copy.doc();
            let watermark = self.watermark_text.as_deref();
            if self.watermark_settings.behind {
                if let Some(text) = watermark { bake_watermark(doc, text, &self.watermark_settings)?; }
            }
            // Inserted at index zero afterwards, therefore below the watermark.
            if let Some(tint) = self.page_bg_tint {
                for index in 0..FPDF_GetPageCount(doc) { bake_background(doc, index, tint)?; }
            }
            if !self.watermark_settings.behind {
                if let Some(text) = watermark { bake_watermark(doc, text, &self.watermark_settings)?; }
            }
            for overlay in &self.overlays {
                if let OverlayKind::SignatureImage(index) = overlay.kind {
                    let image = self.signatures.get(index).ok_or("서명 이미지를 찾을 수 없습니다")?;
                    bake_signature(doc, overlay, image)?;
                }
            }
            annotations::write_overlays(doc, &self.overlays)?;
            // Last, so nothing on a redacted page survives as separate data.
            let pages: HashSet<i32> = self.overlays.iter()
                .filter(|o| o.kind == OverlayKind::Redaction).map(|o| o.page_index).collect();
            if pages.is_empty() { return Ok(copy); }
            for index in pages {
                let boxes: Vec<_> = self.overlays.iter()
                    .filter(|o| o.kind == OverlayKind::Redaction && o.page_index == index).collect();
                redact_page(doc, index, &boxes)?;
            }
            // Reloading drops objects that the replaced pages no longer use.
            Export::load(annotations::serialize_document(doc, None)?, self.password.as_deref())
        }
    }
}
