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
    fn FPDFFont_GetBaseFontName(font: *mut c_void, buffer: *mut c_char, length: usize) -> usize;
    fn FPDFFont_GetIsEmbedded(font: *mut c_void) -> c_int;
    fn FPDFFont_GetFontData(font: *mut c_void, buffer: *mut u8, length: usize, written: *mut usize) -> c_int;
    fn FPDFFont_GetWeight(font: *mut c_void) -> c_int;
    fn FPDFFont_GetGlyphWidth(font: *mut c_void, glyph: u32, size: c_float, width: *mut c_float) -> c_int;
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

pub(super) struct PdfFont(pub *mut c_void);
impl Drop for PdfFont { fn drop(&mut self) { unsafe { FPDFFont_Close(self.0); } } }

/// Font program of `name` reduced to the `chars` it can show, with those chars.
/// With `all`, None unless it can show every one of them.
unsafe fn font_program(name: &str, weight: i32, chars: &[u16], reduce: bool, all: bool) -> Option<(Vec<u8>, Vec<u16>)> {
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() { return None; }
    let font = CreateFontW(-64, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, to_wstring(name).as_ptr());
    let old = SelectObject(dc, font as _);
    let mut glyphs = vec![0u16; chars.len()];
    let mapped = GetGlyphIndicesW(dc, chars.as_ptr(), chars.len() as i32, glyphs.as_mut_ptr(), 1) != GDI_ERROR;
    let covered: Vec<u16> = chars.iter().zip(&glyphs).filter(|(_, &g)| g != 0xFFFF).map(|(&c, _)| c).collect();
    let usable = mapped && !covered.iter().all(|&c| c == 0x20) && (!all || covered.len() == chars.len());
    let mut embedding = [0u8; 2];
    let data = if usable {
        GetFontData(dc, u32::from_le_bytes(*b"OS/2"), 8, embedding.as_mut_ptr() as _, 2);
        sfnt(dc)
    } else { None };
    SelectObject(dc, old);
    DeleteObject(font as _);
    DeleteDC(dc);
    let data = data?;
    let embedding = u16::from_be_bytes(embedding);
    // Plain TrueType only, and never a font whose license forbids embedding.
    if !data.starts_with(&[0, 1, 0, 0]) || embedding & 0xF == 2 { return None; }
    if !reduce || embedding & 0x100 != 0 { return Some((data, covered)); }
    Some((subset(&data, &covered).unwrap_or(data), covered))
}

/// The selected font as a standalone font file, also when it is one face of a collection.
unsafe fn sfnt(dc: *mut c_void) -> Option<Vec<u8>> {
    let read = |table: u32, offset: u32, size: u32| -> Option<Vec<u8>> {
        let size = if size == 0 { GetFontData(dc, table, offset, null_mut(), 0) } else { size };
        if size == GDI_ERROR || size == 0 { return None; }
        let mut data = vec![0u8; size as usize];
        (GetFontData(dc, table, offset, data.as_mut_ptr() as _, size) == size).then_some(data)
    };
    if GetFontData(dc, u32::from_le_bytes(*b"ttcf"), 0, null_mut(), 0) == GDI_ERROR { return read(0, 0, 0); }
    // In a collection the table offsets are relative to the collection, so rebuild the face.
    let header = read(0, 0, 12)?;
    let count = u16::from_be_bytes([header[4], header[5]]) as usize;
    let directory = read(0, 12, 16 * count as u32)?;
    let mut tables = Vec::new();
    for entry in directory.chunks_exact(16) {
        let tag = [entry[0], entry[1], entry[2], entry[3]];
        tables.push((tag, read(u32::from_le_bytes(tag), 0, 0)?));
    }
    Some(assemble(&header[..4], &tables))
}

/// An sfnt font file from its tables.
fn assemble(version: &[u8], tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = tables.len();
    let mut out = version.to_vec();
    let selector = (count.max(1) as f64).log2().floor() as u16;
    let range = 16u16 << selector;
    for v in [count as u16, range, selector, (count as u16 * 16).saturating_sub(range)] { out.extend(v.to_be_bytes()); }
    let mut offset = 12 + 16 * count;
    for (tag, data) in tables {
        let mut padded = data.clone();
        padded.resize(data.len().div_ceil(4) * 4, 0);
        let sum = padded.chunks_exact(4).fold(0u32, |s, w| s.wrapping_add(u32::from_be_bytes([w[0], w[1], w[2], w[3]])));
        out.extend(tag);
        out.extend(sum.to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        offset += padded.len();
    }
    for (_, data) in tables {
        out.extend(data);
        out.resize(out.len().div_ceil(4) * 4, 0);
    }
    out
}

/// Loads a TrueType program into the document under a PostScript name no other font has.
/// PDFium's content writer looks fonts up by that name, so two embedded copies of one
/// family (say, from two edits) would otherwise share a resource and garble each other.
unsafe fn load_unique(doc: *mut c_void, data: &[u8]) -> *mut c_void {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let be16 = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let be32 = |i: usize| data.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let mut tables = Vec::new();
    for i in 0..be16(4).unwrap_or(0) {
        let e = 12 + 16 * i;
        let (Some(tag), Some(off), Some(len)) = (data.get(e..e + 4), be32(e + 8), be32(e + 12)) else { break };
        let Some(body) = data.get(off..off + len) else { break };
        tables.push(([tag[0], tag[1], tag[2], tag[3]], body.to_vec()));
    }
    let names = table(data, b"name").map(|_| sfnt_names(data).0).unwrap_or_default();
    let family: String = names.iter().find(|n| n.is_ascii()).cloned()
        .unwrap_or_else(|| "Font".into()).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64)
        ^ NEXT.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let tag: String = (0..6).map(|_| { seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (b'A' + ((seed >> 33) % 26) as u8) as char }).collect();
    let postscript = format!("{tag}+{family}");
    // A minimal name table: family, full name and PostScript name (Windows Unicode).
    let records: Vec<(u16, Vec<u8>)> = [(1u16, family.clone()), (4, family.clone()), (6, postscript)].into_iter()
        .map(|(id, v)| (id, v.encode_utf16().flat_map(u16::to_be_bytes).collect())).collect();
    let mut name = Vec::new();
    for v in [0u16, records.len() as u16, (6 + 12 * records.len()) as u16] { name.extend(v.to_be_bytes()); }
    let mut offset = 0u16;
    for (id, value) in &records {
        for v in [3u16, 1, 0x409, *id, value.len() as u16, offset] { name.extend(v.to_be_bytes()); }
        offset += value.len() as u16;
    }
    for (_, value) in &records { name.extend(value); }
    match tables.iter_mut().find(|(t, _)| t == b"name") {
        Some((_, body)) => *body = name,
        None => { tables.push((*b"name", name)); tables.sort_by_key(|(t, _)| *t); }
    }
    let renamed = if tables.is_empty() { data.to_vec() } else { assemble(&data[..4], &tables) };
    FPDFText_LoadFont(doc, renamed.as_ptr(), renamed.len() as u32, 2, 1)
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

pub(super) unsafe fn embed_font(doc: *mut c_void, lines: &[String], reduce: bool) -> Result<PdfFont, String> {
    let mut chars: Vec<u16> = Vec::new();
    for c in lines.iter().flat_map(|line| line.chars()) {
        chars.push(u16::try_from(c as u32).map_err(|_| format!("'{c}' 글자는 삽입할 수 없습니다"))?);
    }
    chars.push(0x20);
    chars.sort_unstable();
    chars.dedup();
    let (data, _) = FONTS.iter().find_map(|name| font_program(name, 400, &chars, reduce, true))
        .ok_or("입력한 글자를 모두 표시할 수 있는 글꼴이 없습니다")?;
    let font = load_unique(doc, &data);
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

/// A font of the PDF whose own embedded program can draw new text.
/// Type3 and non-embedded fonts are excluded: PDFium cannot write Type3 text,
/// and a non-embedded font would be drawn by whatever font the reader substitutes.
pub(super) unsafe fn reusable(font: *mut c_void) -> bool {
    let mut size = 0;
    !font.is_null() && FPDFFont_GetIsEmbedded(font) == 1
        && FPDFFont_GetFontData(font, null_mut(), 0, &mut size) != 0 && size > 0
}

/// Advance of `c` in text space units at `size`, when the font has the character.
pub(super) unsafe fn advance(font: *mut c_void, c: char, size: f32) -> Option<f32> {
    let mut width = 0.;
    (FPDFFont_GetGlyphWidth(font, c as u32, size, &mut width) != 0).then_some(width)
}

/// PostScript name of a PDF font without its subset prefix.
/// Korean producers often store legacy (CP949) names, which are decoded here.
pub(super) unsafe fn font_name(font: *mut c_void) -> Option<String> {
    let size = FPDFFont_GetBaseFontName(font, null_mut(), 0);
    if size < 2 { return None; }
    let mut buffer = vec![0u8; size];
    FPDFFont_GetBaseFontName(font, buffer.as_mut_ptr() as _, size);
    let mut raw = &buffer[..size - 1];
    if let Some(plus) = raw.iter().position(|&b| b == b'+') {
        if plus == 6 && raw[..6].iter().all(u8::is_ascii_uppercase) { raw = &raw[7..]; }
    }
    // PDFium passes the name's bytes through; non-UTF-8 ones are legacy (CP949) names.
    match std::str::from_utf8(raw) {
        Ok(name) => Some(name.to_owned()),
        Err(_) => {
            let (decoded, _, failed) = encoding_rs::EUC_KR.decode(raw);
            (!failed).then(|| decoded.into_owned())
        }
    }
}

/// The embedded font program of a PDF font.
unsafe fn font_data(font: *mut c_void) -> Option<Vec<u8>> {
    let mut size = 0;
    if FPDFFont_GetFontData(font, null_mut(), 0, &mut size) == 0 || size == 0 { return None; }
    let mut data = vec![0u8; size];
    (FPDFFont_GetFontData(font, data.as_mut_ptr(), size, &mut size) != 0).then_some(data)
}

/// A table of an sfnt (TrueType/OpenType) font program.
fn table<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let be16 = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let be32 = |i: usize| data.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    (0..be16(4)?).find_map(|i| {
        let entry = 12 + 16 * i;
        (data.get(entry..entry + 4)? == tag).then(|| data.get(be32(entry + 8)?..be32(entry + 8)? + be32(entry + 12)?)).flatten()
    })
}

/// Family names (Windows Unicode records) and weight class stored in a font program.
fn sfnt_names(data: &[u8]) -> (Vec<String>, Option<i32>) {
    let mut names = Vec::new();
    if let Some(name) = table(data, b"name") {
        let be16 = |i: usize| name.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
        let (count, strings) = (be16(2).unwrap_or(0) as usize, be16(4).unwrap_or(0) as usize);
        for i in 0..count {
            let r = 6 + 12 * i;
            let (Some(platform), Some(id), Some(len), Some(off)) = (be16(r), be16(r + 6), be16(r + 8), be16(r + 10)) else { break };
            // Typographic family (16) first, then the legacy family (1).
            if platform != 3 || !matches!(id, 1 | 16) { continue; }
            let start = strings + off as usize;
            let Some(raw) = name.get(start..start + len as usize) else { continue };
            let units: Vec<u16> = raw.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
            let value = String::from_utf16_lossy(&units);
            if !value.trim().is_empty() && !names.contains(&value) {
                if id == 16 { names.insert(0, value); } else { names.push(value); }
            }
        }
    }
    let weight = table(data, b"OS/2").and_then(|t| t.get(4..6)).map(|b| i32::from(u16::from_be_bytes([b[0], b[1]])))
        .filter(|w| (100..=900).contains(w));
    (names, weight)
}

/// The installed font family matching a PDF font, with the weight to request.
pub(super) unsafe fn installed_face(font: *mut c_void) -> Option<(String, i32)> {
    let (families, class) = font_data(font).map(|d| sfnt_names(&d)).unwrap_or_default();
    let reported = FPDFFont_GetWeight(font);
    let mut weight = class.unwrap_or(if reported > 0 { reported.clamp(100, 900) } else { 400 });
    let name = font_name(font).unwrap_or_default();
    // Hangul Word Processor embeds its bundled fonts under internal PostScript names.
    const ALIASES: [(&str, &str); 7] = [("H2hdrM", "HY헤드라인M"), ("H2gtrM", "HY중고딕"), ("H2gtrE", "HY견고딕"),
        ("H2mjrE", "HY견명조"), ("H2mjsM", "HY신명조"), ("HCRBatang", "함초롬바탕"), ("HCRDotum", "함초롬돋움")];
    let alias = ALIASES.iter().find(|(ps, _)| name.split(['-', ',']).next() == Some(*ps)).map(|(_, f)| f.to_string());
    let mut base = name.replace(',', "-");
    const STYLES: [(&str, i32); 12] = [("SemiBold", 600), ("ExtraBold", 800), ("Bold", 700), ("Black", 900),
        ("Heavy", 900), ("Medium", 500), ("Light", 300), ("Regular", 0), ("Italic", 0), ("Oblique", 0), ("PSMT", 0), ("MT", 0)];
    'strip: loop {
        for (style, w) in STYLES {
            if let Some(rest) = base.strip_suffix(style).filter(|r| !r.is_empty()) {
                base = rest.trim_end_matches('-').to_owned();
                if class.is_none() { weight = weight.max(w); }
                continue 'strip;
            }
        }
        break;
    }
    // "MalgunGothic" is the family "Malgun Gothic".
    let mut spaced = String::new();
    let chars: Vec<char> = base.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_ascii_uppercase() && chars[i - 1].is_ascii_lowercase() { spaced.push(' '); }
        spaced.push(if c == '-' { ' ' } else { c });
    }
    families.into_iter().chain(alias).chain([base, spaced]).find_map(|candidate| family(&candidate)).map(|face| (face, weight))
}

/// The family name GDI reports for `name`, if such a family is installed.
unsafe fn family(name: &str) -> Option<String> {
    use windows_sys::Win32::Graphics::Gdi::{EnumFontFamiliesExW, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn found(font: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, out: LPARAM) -> i32 {
        let face = &(*font).lfFaceName;
        let end = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        *(out as *mut Option<String>) = Some(String::from_utf16_lossy(&face[..end]));
        0
    }
    let wide: Vec<u16> = name.encode_utf16().collect();
    if name.trim().is_empty() || wide.len() > 31 { return None; }
    let mut query: LOGFONTW = zeroed();
    query.lfCharSet = 1; // DEFAULT_CHARSET
    query.lfFaceName[..wide.len()].copy_from_slice(&wide);
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() { return None; }
    let mut face = None;
    EnumFontFamiliesExW(dc, &query, Some(found), &mut face as *mut _ as LPARAM, 0);
    DeleteDC(dc);
    face
}

/// Embeds the installed `face` reduced to the characters of `chars` it can draw.
pub(super) unsafe fn load_face(doc: *mut c_void, face: &str, weight: i32, chars: &[char]) -> Option<(PdfFont, Vec<char>)> {
    let mut wide: Vec<u16> = chars.iter().filter_map(|&c| u16::try_from(c as u32).ok()).chain([0x20]).collect();
    wide.sort_unstable();
    wide.dedup();
    let (data, covered) = font_program(face, weight, &wide, true, false)?;
    let font = load_unique(doc, &data);
    (!font.is_null()).then(|| (PdfFont(font), covered.iter().filter_map(|&c| char::from_u32(c as u32)).collect()))
}

/// The whole installed `face`, for previews that grow character by character.
pub(super) unsafe fn load_full(doc: *mut c_void, face: &str, weight: i32) -> Option<PdfFont> {
    let probe: Vec<u16> = "Aa가 ".encode_utf16().collect();
    let (data, _) = font_program(face, weight, &probe, false, false)?;
    let font = load_unique(doc, &data);
    (!font.is_null()).then(|| PdfFont(font))
}

/// Characters of `chars` the installed `face` has glyphs for.
pub(super) unsafe fn coverage(face: &str, weight: i32, chars: &[char]) -> Vec<char> {
    let wide: Vec<u16> = chars.iter().filter_map(|&c| u16::try_from(c as u32).ok()).collect();
    if wide.is_empty() { return Vec::new(); }
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() { return Vec::new(); }
    let font = CreateFontW(-64, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 4, 0, to_wstring(face).as_ptr());
    let old = SelectObject(dc, font as _);
    let mut glyphs = vec![0u16; wide.len()];
    let mapped = GetGlyphIndicesW(dc, wide.as_ptr(), wide.len() as i32, glyphs.as_mut_ptr(), 1) != GDI_ERROR;
    SelectObject(dc, old);
    DeleteObject(font as _);
    DeleteDC(dc);
    if !mapped { return Vec::new(); }
    wide.iter().zip(&glyphs).filter(|(_, &g)| g != 0xFFFF).filter_map(|(&c, _)| char::from_u32(c as u32)).collect()
}
