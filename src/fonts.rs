//! Embedded Unicode font support for inserted text objects.
//!
//! The PDF standard 14 fonts (e.g. Helvetica) only cover Latin text, so Korean
//! and other non-ASCII text inserted with them renders as broken glyphs. For
//! such text we load a system TrueType font with Korean coverage (Malgun Gothic
//! by default) and embed it into the document as a CID font, which also gives
//! the text a ToUnicode map so it stays searchable and copyable.
//!
//! PDFium copies the whole font file into the document on every
//! `FPDFText_LoadFont` call, so the loaded font is cached per document and
//! released right before the document is closed.

use super::*;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const FPDF_FONT_TRUETYPE: c_int = 2;

/// Font files tried in order. Single-face `.ttf` files only: TrueType
/// collections (`.ttc`) cannot be embedded as a PDF FontFile2 stream.
const FONT_FILE_NAMES: &[&str] = &["malgun.ttf", "NanumGothic.ttf", "NanumBarunGothic.ttf"];

/// Returns true when `text` contains characters the standard Helvetica font
/// cannot show, so an embedded Unicode font is required.
pub(crate) fn needs_unicode_font(text: &str) -> bool {
    !text.is_ascii()
}

fn font_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = env::current_exe().ok().and_then(|exe| exe.parent().map(|p| p.join("fonts"))) {
        dirs.push(dir);
    }
    let windir = env::var_os("WINDIR").or_else(|| env::var_os("SystemRoot")).map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    dirs.push(windir.join("Fonts"));
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
    }
    dirs
}

/// Locates and reads the Unicode font once per process. `DAPDF_TEXT_FONT` can
/// point at a specific `.ttf` file to override the search.
fn unicode_font_bytes() -> Option<&'static [u8]> {
    static FONT: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut candidates: Vec<PathBuf> = env::var_os("DAPDF_TEXT_FONT").map(PathBuf::from).into_iter().collect();
        for dir in font_search_dirs() {
            candidates.extend(FONT_FILE_NAMES.iter().map(|name| dir.join(name)));
        }
        candidates.into_iter().find_map(|path| fs::read(path).ok().filter(|bytes| bytes.len() > 12))
    })
    .as_deref()
}

/// Loaded font handle for each open document, keyed by document pointer.
fn document_fonts() -> &'static Mutex<HashMap<usize, usize>> {
    static FONTS: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    FONTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Returns the embedded Unicode font for `doc`, loading it on first use.
/// Returns null when no suitable font file is available.
pub(crate) unsafe fn unicode_font_for(doc: *mut c_void) -> *mut c_void {
    if doc.is_null() {
        return null_mut();
    }
    let mut fonts = document_fonts().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&font) = fonts.get(&(doc as usize)) {
        return font as *mut c_void;
    }
    let Some(bytes) = unicode_font_bytes() else { return null_mut() };
    let font = FPDFText_LoadFont(doc, bytes.as_ptr(), bytes.len() as u32, FPDF_FONT_TRUETYPE, 1);
    if !font.is_null() {
        fonts.insert(doc as usize, font as usize);
    }
    font
}

/// Releases the cached font of `doc`. Must run before the document closes.
pub(crate) unsafe fn release_document_fonts(doc: *mut c_void) {
    let font = document_fonts().lock().unwrap_or_else(|e| e.into_inner()).remove(&(doc as usize));
    if let Some(font) = font {
        FPDFFont_Close(font as *mut c_void);
    }
}
