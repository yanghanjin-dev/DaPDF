//! Opening documents, including the password prompt.
use super::*;
use watermark_dialog::{control, dword, string, text, word};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDF_GetSecurityHandlerRevision(doc: *mut c_void) -> c_int;
}

pub(super) enum OpenError { Password, Other(String) }
impl From<OpenError> for String {
    fn from(error: OpenError) -> Self {
        match error { OpenError::Password => "암호가 필요하거나 암호가 맞지 않습니다.".into(), OpenError::Other(text) => text }
    }
}

/// PDFium keeps reading `bytes` until the document is closed.
pub(super) unsafe fn open_document(bytes: &[u8], password: Option<&CStr>) -> Result<*mut c_void, OpenError> {
    let size = c_int::try_from(bytes.len()).map_err(|_| OpenError::Other("파일이 너무 큽니다.".into()))?;
    let doc = FPDF_LoadMemDocument(bytes.as_ptr() as _, size, password.map_or(null(), |p| p.as_ptr()));
    if !doc.is_null() { return Ok(doc); }
    Err(match FPDF_GetLastError() {
        4 => OpenError::Password,
        3 => OpenError::Other("PDF 형식이 아니거나 손상된 파일입니다.".into()),
        5 => OpenError::Other("지원하지 않는 암호화 방식입니다.".into()),
        code => OpenError::Other(format!("PDF를 열 수 없습니다 (코드: {code}).")),
    })
}

fn template(message: &str) -> Vec<u32> {
    let mut d = Vec::new();
    dword(&mut d, WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_MODALFRAME | DS_SETFONT | DS_CENTER) as u32);
    dword(&mut d, 0);
    word(&mut d, 4);
    for n in [0, 0, 240, 88] { word(&mut d, n); }
    word(&mut d, 0);
    word(&mut d, 0);
    string(&mut d, "암호 입력");
    word(&mut d, 9);
    string(&mut d, "맑은 고딕");
    control(&mut d, 200, 0x82, message, [10, 8, 220, 28], 0x80);
    control(&mut d, 100, 0x81, "", [10, 40, 220, 14], WS_BORDER | WS_TABSTOP | (ES_AUTOHSCROLL | ES_PASSWORD) as u32);
    control(&mut d, IDOK as u16, 0x80, "열기", [126, 64, 50, 16], WS_TABSTOP | BS_DEFPUSHBUTTON as u32);
    control(&mut d, IDCANCEL as u16, 0x80, "취소", [180, 64, 50, 16], WS_TABSTOP);
    while d.len() % 4 != 0 { d.push(0); }
    d.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam);
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(GetDlgItem(hwnd, 100));
            0
        }
        WM_COMMAND => match (wparam & 0xFFFF) as i32 {
            IDOK => {
                let target = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut String;
                if !target.is_null() { *target = text(hwnd, 100); }
                EndDialog(hwnd, IDOK as isize);
                1
            }
            IDCANCEL => { EndDialog(hwnd, IDCANCEL as isize); 1 }
            _ => 0,
        },
        WM_CLOSE => { EndDialog(hwnd, IDCANCEL as isize); 1 }
        _ => 0,
    }
}

unsafe fn ask(owner: HWND, path: &str, wrong: bool) -> Option<CString> {
    let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or(path);
    let name: String = if name.chars().count() > 40 { name.chars().take(38).chain(['…']).collect() } else { name.into() };
    let template = template(&format!("{name}\n{}", if wrong { "암호가 맞지 않습니다. 다시 입력하세요." } else { "문서를 열려면 암호를 입력하세요." }));
    let mut value = String::new();
    let result = DialogBoxIndirectParamW(GetModuleHandleW(null()), template.as_ptr() as _, owner, Some(dialog_proc), &mut value as *mut _ as LPARAM);
    if result != IDOK as isize { return None; }
    CString::new(value).ok()
}

unsafe fn report(owner: HWND, text: &str) {
    MessageBoxW(owner, to_wstring(text).as_ptr(), to_wstring("DaPDF - 열기 실패").as_ptr(), MB_OK | MB_ICONWARNING);
}

/// Another document for merging or comparing. Keep the bytes as long as the document.
pub(super) unsafe fn open_other(owner: HWND, path: &str) -> Option<(annotations::PdfDocument, Vec<u8>)> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => { report(owner, &format!("파일 읽기 실패: {err}")); return None; }
    };
    let mut password: Option<CString> = None;
    loop {
        match open_document(&bytes, password.as_deref()) {
            Ok(doc) => return Some((annotations::PdfDocument(doc), bytes)),
            Err(OpenError::Password) => password = Some(ask(owner, path, password.is_some())?),
            Err(OpenError::Other(text)) => { report(owner, &text); return None; }
        }
    }
}

impl AppState {
    /// Opens `path`, asking for a password when needed. The current document
    /// stays open when this fails or the user cancels.
    pub(super) unsafe fn open_path(&mut self, hwnd: HWND, path: &str) -> bool {
        let mut password: Option<CString> = None;
        loop {
            match self.load_file_with(path, password.clone()) {
                Ok(()) => { self.refresh_view(hwnd, true); return true; }
                Err(OpenError::Password) => match ask(hwnd, path, password.is_some()) {
                    Some(value) => password = Some(value),
                    None => return false,
                },
                Err(OpenError::Other(text)) => {
                    report(hwnd, &format!("{path}\n\n{text}"));
                    self.status_msg = Some(format!("열기 실패: {text}"));
                    self.refresh_view(hwnd, false);
                    return false;
                }
            }
        }
    }

    pub(super) fn is_protected(&self) -> bool {
        !self.doc.is_null() && unsafe { FPDF_GetSecurityHandlerRevision(self.doc) } >= 0
    }

    /// Extracted pages form a new, unprotected document.
    pub(super) unsafe fn confirm_unprotected(&self, hwnd: HWND) -> bool {
        if !self.is_protected() { return true; }
        let text = to_wstring("보호된 문서입니다. 추출·분할한 파일에는 암호와 사용 제한이 적용되지 않습니다.\n\n계속하시겠습니까?");
        MessageBoxW(hwnd, text.as_ptr(), to_wstring("DaPDF - 암호 없이 저장").as_ptr(), MB_YESNO | MB_ICONWARNING) == IDYES
    }
}
