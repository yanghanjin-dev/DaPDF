use super::*;
use super::watermark_dialog::{control, dword, string, word};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT;

const TEXT_ID: i32 = 100;
const MAX_PASSWORD_UNITS: usize = 127;
struct DialogState { result: Option<String> }

fn template(file_name: &str, retry: bool) -> Vec<u32> {
    let mut data = Vec::new();
    dword(&mut data, WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME as u32 | DS_SETFONT as u32 | DS_CENTER as u32);
    dword(&mut data, 0); word(&mut data, 5);
    for value in [0, 0, 330, 130] { word(&mut data, value); }
    word(&mut data, 0); word(&mut data, 0);
    string(&mut data, "암호로 보호된 PDF");
    word(&mut data, 10); string(&mut data, "맑은 고딕");
    let name: String = file_name.chars().take(60).collect();
    control(&mut data, 101, 0x82, &format!("'{}' 문서를 열려면 비밀번호를 입력하세요.", name), [14, 10, 302, 22], 0);
    control(&mut data, TEXT_ID as u16, 0x81, "", [14, 36, 302, 16], WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32 | ES_PASSWORD as u32);
    let notice = if retry { "비밀번호가 올바르지 않습니다. 다시 입력하세요." } else { "" };
    control(&mut data, 102, 0x82, notice, [14, 60, 302, 26], 0);
    control(&mut data, IDOK as u16, 0x80, "열기", [170, 100, 68, 20], WS_TABSTOP | BS_DEFPUSHBUTTON as u32);
    control(&mut data, IDCANCEL as u16, 0x80, "취소", [248, 100, 68, 20], WS_TABSTOP);
    // DLGTEMPLATE and each DLGITEMTEMPLATE require DWORD alignment.
    while data.len() % 4 != 0 { data.push(0); }
    data.chunks_exact(4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap())).collect()
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, lparam);
            let edit = GetDlgItem(hwnd, TEXT_ID);
            SendMessageW(edit, EM_SETLIMITTEXT, MAX_PASSWORD_UNITS, 0);
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(edit);
            0 // Focus was explicitly assigned to the native edit control.
        }
        WM_COMMAND => {
            match (wparam & 0xffff) as i32 {
                IDOK => {
                    let mut text = vec![0u16; MAX_PASSWORD_UNITS + 1];
                    let count = GetDlgItemTextW(hwnd, TEXT_ID, text.as_mut_ptr(), text.len() as i32);
                    // Passwords are used verbatim: leading/trailing spaces can be significant.
                    let value = String::from_utf16_lossy(&text[..count as usize]);
                    text.iter_mut().for_each(|unit| *unit = 0);
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
                    if !ptr.is_null() { (*ptr).result = Some(value); }
                    EndDialog(hwnd, IDOK as isize);
                    1
                }
                IDCANCEL => { EndDialog(hwnd, IDCANCEL as isize); 1 }
                _ => 0,
            }
        }
        WM_CLOSE => { EndDialog(hwnd, IDCANCEL as isize); 1 }
        _ => 0,
    }
}

/// Asks for a document password. `Ok(None)` means the user cancelled.
pub(super) fn show(owner: HWND, file_name: &str, retry: bool) -> Result<Option<String>, String> {
    let template = template(file_name, retry);
    let mut state = DialogState { result: None };
    let result = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(null()), template.as_ptr() as _, owner,
        Some(dialog_proc), &mut state as *mut _ as LPARAM) };
    if result == -1 { Err("비밀번호 입력창을 열 수 없습니다.".into()) } else { Ok(state.result) }
}

/// Loads `bytes`, prompting for a password while PDFium reports one is needed
/// or wrong. Returns the opened document and the password that unlocked it,
/// or `Ok(None)` when the user cancelled the prompt.
pub(super) unsafe fn load_interactive(owner: HWND, bytes: &[u8], file_name: &str)
    -> Result<Option<(annotations::PdfDocument, Option<CString>)>, String> {
    let mut password: Option<CString> = None;
    loop {
        match annotations::PdfDocument::load(bytes, password.as_deref()) {
            Ok(doc) => return Ok(Some((doc, password))),
            Err(annotations::FPDF_ERR_PASSWORD) => {
                let Some(input) = show(owner, file_name, password.is_some())? else { return Ok(None) };
                // The edit control cannot produce NUL, so this only guards odd clipboard input.
                password = Some(CString::new(input).map_err(|_| "비밀번호에 사용할 수 없는 문자가 있습니다".to_string())?);
            }
            Err(code) => return Err(annotations::load_error_message(code)),
        }
    }
}
