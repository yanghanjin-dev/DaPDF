//! Adds text to a page. Text outside ASCII embeds a subset of an installed font.
use super::*;
use bake::Page;
use windows_sys::Win32::Graphics::Gdi::CreateFontW;
use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFText_LoadFont(doc: *mut c_void, data: *const u8, size: u32, kind: c_int, cid: c_int) -> *mut c_void;
    fn FPDFPageObj_CreateTextObj(doc: *mut c_void, font: *mut c_void, size: c_float) -> *mut c_void;
    fn FPDFPageObj_NewTextObj(doc: *mut c_void, font: *const c_char, size: c_float) -> *mut c_void;
    fn FPDFFont_Close(font: *mut c_void);
    fn FPDFPageObj_Destroy(object: *mut c_void);
    fn FPDFTextObj_GetFont(object: *mut c_void) -> *mut c_void;
}

pub(super) unsafe fn replacement(doc: *mut c_void, value: &str, size: f32,
    original: *mut c_void, original_text: &str, fallback: &mut Option<PdfFont>,
    replacement_lines: &[String]) -> Result<*mut c_void,String> {
    let original_font = FPDFTextObj_GetFont(original);
    // Reuse the embedded subset when it already contains the requested characters.
    let known: std::collections::HashSet<_> = original_text.chars().collect();
    let reuse = !original_font.is_null() && value.chars().all(|c| known.contains(&c));
    let font = if reuse { original_font } else {
        if fallback.is_none() { *fallback=Some(embed_font(doc,replacement_lines,false)?); }
        fallback.as_ref().unwrap().0
    };
    let obj = FPDFPageObj_CreateTextObj(doc,font,size);
    if obj.is_null() { return Err("텍스트 객체 생성 실패".into()); }
    if FPDFText_SetText(obj,to_wstring(value).as_ptr()) == 0 {
        FPDFPageObj_Destroy(obj);
        return Err("새 텍스트를 글꼴로 표시할 수 없습니다".into());
    }
    Ok(obj)
}
#[link(name = "gdi32")]
extern "system" {
    fn GetFontData(hdc: *mut c_void, table: u32, offset: u32, buffer: *mut c_void, size: u32) -> u32;
    fn GetGlyphIndicesW(hdc: *mut c_void, text: *const u16, count: i32, glyphs: *mut u16, flags: u32) -> u32;
}
extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn realloc(memory: *mut c_void, size: usize) -> *mut c_void;
    fn free(memory: *mut c_void);
}

const GDI_ERROR: u32 = u32::MAX;
const FONTS: [&str; 4] = ["맑은 고딕", "나눔고딕", "Segoe UI", "Segoe UI Symbol"];

pub(super) struct PdfFont(*mut c_void);
impl Drop for PdfFont { fn drop(&mut self) { unsafe { FPDFFont_Close(self.0); } } }

/// Font program of `name` reduced to `chars`, or None when it cannot show them all.
unsafe fn font_program(name: &str, chars: &[u16], reduce: bool) -> Option<Vec<u8>> {
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() { return None; }
    let font = CreateFontW(-64, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, to_wstring(name).as_ptr());
    let old = SelectObject(dc, font as _);
    let mut glyphs = vec![0u16; chars.len()];
    let known = GetGlyphIndicesW(dc, chars.as_ptr(), chars.len() as i32, glyphs.as_mut_ptr(), 1) != GDI_ERROR
        && !glyphs.contains(&0xFFFF);
    let mut data = Vec::new();
    let mut embedding = [0u8; 2];
    if known {
        GetFontData(dc, u32::from_le_bytes(*b"OS/2"), 8, embedding.as_mut_ptr() as _, 2);
        let size = GetFontData(dc, 0, 0, null_mut(), 0);
        if size != GDI_ERROR {
            data.resize(size as usize, 0);
            if GetFontData(dc, 0, 0, data.as_mut_ptr() as _, size) != size { data.clear(); }
        }
    }
    SelectObject(dc, old);
    DeleteObject(font as _);
    DeleteDC(dc);
    let embedding = u16::from_be_bytes(embedding);
    // Plain TrueType only, and never a font whose license forbids embedding.
    if !data.starts_with(&[0, 1, 0, 0]) || embedding & 0xF == 2 { return None; }
    if !reduce || embedding & 0x100 != 0 { return Some(data); }
    Some(subset(&data, chars).unwrap_or(data))
}

unsafe fn subset(data: &[u8], chars: &[u16]) -> Option<Vec<u8>> {
    type CreateFontPackage = unsafe extern "C" fn(*const u8, u32, *mut *mut u8, *mut u32, *mut u32, u16, u16, u16, u16, u16, u16,
        *const u16, u16, unsafe extern "C" fn(usize) -> *mut c_void,
        unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void, unsafe extern "C" fn(*mut c_void), *mut c_void) -> u32;
    let library = LoadLibraryW(to_wstring("fontsub.dll").as_ptr());
    if library.is_null() { return None; }
    let create: CreateFontPackage = std::mem::transmute(GetProcAddress(library, b"CreateFontPackage\0".as_ptr())?);
    let (mut output, mut size, mut written) = (null_mut(), 0, 0);
    let result = create(data.as_ptr(), data.len() as u32, &mut output, &mut size, &mut written,
        1, 0, 0, 0, 3, 1, chars.as_ptr(), u16::try_from(chars.len()).ok()?, malloc, realloc, free, null_mut());
    let bytes = (result == 0 && !output.is_null() && written > 0)
        .then(|| std::slice::from_raw_parts(output, written as usize).to_vec());
    if !output.is_null() { free(output as _); }
    bytes
}

unsafe fn embed(doc: *mut c_void, lines: &[String]) -> Result<PdfFont, String> {
    embed_font(doc,lines,true)
}

unsafe fn embed_font(doc: *mut c_void, lines: &[String], reduce: bool) -> Result<PdfFont, String> {
    let mut chars: Vec<u16> = Vec::new();
    for c in lines.iter().flat_map(|line| line.chars()) {
        chars.push(u16::try_from(c as u32).map_err(|_| format!("'{c}' 글자는 삽입할 수 없습니다"))?);
    }
    chars.push(0x20);
    chars.sort_unstable();
    chars.dedup();
    let data = FONTS.iter().find_map(|name| font_program(name, &chars,reduce))
        .ok_or("입력한 글자를 모두 표시할 수 있는 글꼴이 없습니다")?;
    let font = FPDFText_LoadFont(doc, data.as_ptr(), data.len() as u32, 2, 1);
    if font.is_null() { Err("글꼴 포함 실패".into()) } else { Ok(PdfFont(font)) }
}

/// Lines are (text, left, baseline) in points from the displayed top-left corner.
pub(super) unsafe fn insert(doc: *mut c_void, page: &Page, lines: &[(&str, f64, f64)], size: f32) -> Result<(), String> {
    let texts: Vec<String> = lines.iter()
        .map(|(text, ..)| text.replace('\t', "    ").chars().filter(|c| !c.is_control()).collect()).collect();
    let font = if texts.iter().all(|text| text.is_ascii()) { None } else { Some(embed(doc, &texts)?) };
    let (w, h) = page.size();
    for (text, &(_, x, y)) in texts.iter().zip(lines) {
        if text.trim().is_empty() { continue; }
        let object = match &font {
            Some(font) => FPDFPageObj_CreateTextObj(doc, font.0, size),
            None => FPDFPageObj_NewTextObj(doc, b"Helvetica\0".as_ptr() as _, size),
        };
        if object.is_null() { return Err("텍스트 객체 생성 실패".into()); }
        if FPDFText_SetText(object, to_wstring(text).as_ptr()) == 0 {
            FPDFPageObj_Destroy(object);
            return Err("텍스트 저장 실패".into());
        }
        FPDFPageObj_SetFillColor(object, 20, 20, 20, 255);
        // One point square, so the text stays upright on rotated pages.
        let m = page.place(x / w, (y - 1.0) / h, (x + 1.0) / w, y / h);
        FPDFPageObj_Transform(object, m.a.into(), m.b.into(), m.c.into(), m.d.into(), m.e.into(), m.f.into());
        FPDFPage_InsertObject(page.0, object);
    }
    page.finish()
}
