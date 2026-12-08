//! The properties panel beside the page: font, character style, alignment, spacing, size
//! and turns of the text being edited. Its controls send `Command`s to the edit session and
//! show the style at the caret or the start of the selection.
use super::*;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows_sys::Win32::UI::Controls::Dialogs::{ChooseColorW, CHOOSECOLORW, CC_FULLOPEN, CC_RGBINIT};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus, VK_ESCAPE, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;
use std::cell::Cell;

/// A change asked for in the panel.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Command {
    Font(String), Size(f32), Grow(f32), Color(u32),
    Bold, Italic, Underline, Strike, Superscript, Subscript,
    Align(Align), Line(Option<f64>), Paragraph(f64), Tracking(Option<f64>),
    Width(f64), Height(f64), Turn(bool), Flip(bool),
    /// Moves the box to an edge or the middle of the page's text area:
    /// 0 left, 1 centre, 2 right, 3 top, 4 middle, 5 bottom.
    Place(u8),
}

/// What the panel shows for the edited text.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct View {
    pub family: String,
    pub size: f32,
    pub color: u32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub script: i8,
    pub align: Option<Align>,
    /// Line pitch as a multiple of the font size, None when it cannot be measured.
    pub line: Option<f64>,
    pub paragraph: f64,
    pub tracking: Option<f64>,
    /// Size of the box in centimetres.
    pub width: f64,
    pub height: f64,
}

pub(crate) struct Panel {
    pub hwnd: HWND,
    pub open: bool,
    dpi: u32,
    shown: Option<Option<View>>,
    fonts: Vec<isize>,
    brush: isize,
}

impl Default for Panel {
    fn default() -> Self { Self { hwnd:null_mut(), open:false, dpi:0, shown:None, fonts:Vec::new(), brush:0 } }
}

impl Drop for Panel {
    fn drop(&mut self) { unsafe { self.destroy(); } }
}

const WIDTH: i32 = 292;
const CLOSE: i32 = 1001;
const FONT: i32 = 1010;
const SIZE: i32 = 1011;
const GROW: i32 = 1012;
const SHRINK: i32 = 1013;
const COLOR: i32 = 1014;
const BOLD: i32 = 1020;
const ITALIC: i32 = 1021;
const UNDERLINE: i32 = 1022;
const STRIKE: i32 = 1023;
const SUPER: i32 = 1024;
const SUB: i32 = 1025;
const ALIGN: i32 = 1030;
const LINE: i32 = 1040;
const PARAGRAPH: i32 = 1043;
const TRACKING: i32 = 1046;
const HEIGHT: i32 = 1050;
const WIDTH_CM: i32 = 1053;
const TURN_LEFT: i32 = 1060;
const TURN_RIGHT: i32 = 1061;
const FLIP_H: i32 = 1062;
const FLIP_V: i32 = 1063;
const CROP: i32 = 1064;
const SWAP: i32 = 1065;
const PLACE: i32 = 1066;
const SPREAD: i32 = 1067;

/// Numeric fields: value id, then its − and + buttons at id+1 and id+2.
const FIELDS: [(i32,&str); 5] = [(LINE,"줄 간격(배)"),(PARAGRAPH,"단락 간격(pt)"),(TRACKING,"자간(pt)"),(HEIGHT,"높이(cm)"),(WIDTH_CM,"너비(cm)")];
const SIZES: [&str; 16] = ["8","9","10","10.5","11","12","14","16","18","20","24","28","32","36","48","72"];

thread_local! {
    static EDIT_PROC: Cell<isize> = const { Cell::new(0) };
    static CANCELLED: Cell<bool> = const { Cell::new(false) };
    static CUSTOM: Cell<[u32;16]> = const { Cell::new([0x00ffffff;16]) };
}

fn number(v:f64) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn parse(s:&str) -> Option<f64> { s.trim().replace(',',".").parse::<f64>().ok().filter(|v| v.is_finite()) }

unsafe fn window_text(hwnd:HWND) -> String {
    let len = wm::GetWindowTextLengthW(hwnd).clamp(0,4096) as usize;
    let mut b = vec![0u16;len+1];
    let n = wm::GetWindowTextW(hwnd,b.as_mut_ptr(),b.len() as i32);
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

unsafe fn set_text(hwnd:HWND,text:&str) {
    if window_text(hwnd) != text { wm::SetWindowTextW(hwnd,to_wstring(text).as_ptr()); }
}

/// Installed TrueType families, which can be embedded in the PDF.
unsafe fn families() -> Vec<String> {
    use windows_sys::Win32::Graphics::Gdi::{EnumFontFamiliesExW, LOGFONTW, TEXTMETRICW};
    unsafe extern "system" fn found(font:*const LOGFONTW,_:*const TEXTMETRICW,kind:u32,out:LPARAM) -> i32 {
        if kind & 4 != 0 {
            let face = &(*font).lfFaceName;
            let end = face.iter().position(|&c| c==0).unwrap_or(face.len());
            let name = String::from_utf16_lossy(&face[..end]);
            if !name.starts_with('@') { (*(out as *mut Vec<String>)).push(name); }
        }
        1
    }
    let mut query:LOGFONTW = zeroed();
    query.lfCharSet = 1;
    let dc = gdi::CreateCompatibleDC(null_mut());
    let mut names:Vec<String> = Vec::new();
    if !dc.is_null() {
        EnumFontFamiliesExW(dc,&query,Some(found),&mut names as *mut _ as LPARAM,0);
        gdi::DeleteDC(dc);
    }
    names.sort_by_key(|n| (n.is_ascii(),n.to_lowercase()));
    names.dedup();
    names
}

/// Edit fields apply their value when Enter moves the focus back to the page.
unsafe extern "system" fn edit_proc(hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM) -> LRESULT {
    let original:wm::WNDPROC = std::mem::transmute(EDIT_PROC.with(Cell::get));
    match msg {
        wm::WM_KEYDOWN if wparam as u16 == VK_RETURN || wparam as u16 == VK_ESCAPE => {
            CANCELLED.with(|c| c.set(wparam as u16 == VK_ESCAPE));
            SetFocus(wm::GetAncestor(hwnd,wm::GA_ROOT));
            0
        }
        wm::WM_CHAR if wparam == 13 || wparam == 27 => 0,
        _ => wm::CallWindowProcW(original,hwnd,msg,wparam,lparam),
    }
}

impl Panel {
    pub fn width(&self,dpi:u32) -> i32 { if self.open { toolbar_scale(WIDTH,dpi) } else { 0 } }

    unsafe fn destroy(&mut self) {
        if !self.hwnd.is_null() { wm::DestroyWindow(self.hwnd); self.hwnd = null_mut(); }
        for f in self.fonts.drain(..) { gdi::DeleteObject(f as _); }
        if self.brush != 0 { gdi::DeleteObject(self.brush as _); self.brush = 0; }
        self.shown = None;
    }

    unsafe fn create(&mut self,owner:HWND,dpi:u32) {
        self.destroy();
        self.dpi = dpi;
        let instance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
        let class = to_wstring("DaPDFProperties");
        let mut wc:wm::WNDCLASSW = zeroed();
        wc.lpfnWndProc = Some(panel_proc);
        wc.hInstance = instance;
        wc.hCursor = wm::LoadCursorW(null_mut(),wm::IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        wm::RegisterClassW(&wc);
        self.hwnd = wm::CreateWindowExW(0,class.as_ptr(),null(),wm::WS_CHILD|wm::WS_CLIPCHILDREN|wm::WS_CLIPSIBLINGS,
            0,0,10,10,owner,null_mut(),instance,null());
        if self.hwnd.is_null() { return; }
        self.brush = gdi::CreateSolidBrush(0x00ffffff) as isize;
        let s = |v:i32| toolbar_scale(v,dpi);
        let font = |weight:i32,italic:u32,underline:u32,strike:u32,size:i32| gdi::CreateFontW(-s(size),0,0,0,weight,italic,underline,strike,
            1,0,0,5,0,to_wstring("맑은 고딕").as_ptr()) as isize;
        // Plain, heading, bold, italic, underline, strike.
        self.fonts = vec![font(400,0,0,0,12),font(700,0,0,0,13),font(800,0,0,0,13),font(400,1,0,0,13),font(400,0,1,0,13),font(400,0,0,1,13)];
        let add = |class:&str,text:&str,style:u32,id:i32,x:i32,y:i32,w:i32,h:i32,font:usize| {
            let c = wm::CreateWindowExW(0,to_wstring(class).as_ptr(),to_wstring(text).as_ptr(),wm::WS_CHILD|wm::WS_VISIBLE|style,
                s(x),s(y),s(w),s(h),self.hwnd,id as isize as _,instance,null());
            wm::SendMessageW(c,wm::WM_SETFONT,self.fonts[font] as usize,0);
            c
        };
        const BS_CHECKBOX:u32 = 2;
        const BS_RADIOBUTTON:u32 = 4;
        const BS_OWNERDRAW:u32 = 11;
        const BS_PUSHLIKE:u32 = 0x1000;
        const CBS_DROPDOWN:u32 = 2;
        const CBS_DROPDOWNLIST:u32 = 3;
        const ES_AUTOHSCROLL:u32 = 0x80;
        let toggle = BS_CHECKBOX|BS_PUSHLIKE|wm::WS_TABSTOP;
        add("STATIC","속성",0,0,14,12,200,22,1);
        add("BUTTON","✕",wm::WS_TABSTOP,CLOSE,WIDTH-40,10,26,24,0);
        add("STATIC","종류",0,0,14,44,100,18,0);
        add("STATIC","텍스트",0,0,14,64,200,18,0);
        add("STATIC","▾ 폰트",0,0,14,94,200,20,1);
        let fonts = add("COMBOBOX","",CBS_DROPDOWNLIST|wm::WS_VSCROLL|wm::WS_TABSTOP,FONT,14,120,WIDTH-28,320,0);
        for name in families() { wm::SendMessageW(fonts,wm::CB_ADDSTRING,0,to_wstring(&name).as_ptr() as LPARAM); }
        let sizes = add("COMBOBOX","",CBS_DROPDOWN|wm::WS_VSCROLL|wm::WS_TABSTOP,SIZE,14,156,90,300,0);
        for v in SIZES { wm::SendMessageW(sizes,wm::CB_ADDSTRING,0,to_wstring(v).as_ptr() as LPARAM); }
        let edit = wm::GetWindow(sizes,wm::GW_CHILD);
        add("BUTTON","A+",wm::WS_TABSTOP,GROW,112,155,40,28,0);
        add("BUTTON","A−",wm::WS_TABSTOP,SHRINK,156,155,40,28,0);
        add("BUTTON","",BS_OWNERDRAW|wm::WS_TABSTOP,COLOR,200,155,WIDTH-214,28,0);
        for (k,(id,label,font)) in [(BOLD,"B",2),(ITALIC,"I",3),(UNDERLINE,"U",4),(STRIKE,"S",5),(SUPER,"X²",0),(SUB,"X₂",0)].into_iter().enumerate() {
            add("BUTTON",label,toggle,id,14+k as i32*44,194,40,30,font);
        }
        for (k,label) in ["왼쪽","가운데","오른쪽","양쪽"].into_iter().enumerate() {
            add("BUTTON",label,BS_RADIOBUTTON|BS_PUSHLIKE|wm::WS_TABSTOP,ALIGN+k as i32,14+k as i32*66,232,62,28,0);
        }
        add("STATIC","▾ 간격",0,0,14,274,200,20,1);
        add("STATIC","▾ 디자인",0,0,14,406,200,20,1);
        let mut edits = vec![edit];
        for (k,(id,label)) in FIELDS.into_iter().enumerate() {
            let y = if k < 3 { 300+k as i32*34 } else { 432+(k as i32-3)*34 };
            add("STATIC",label,0,0,14,y+5,104,18,0);
            edits.push(add("EDIT","",wm::WS_BORDER|ES_AUTOHSCROLL|wm::WS_TABSTOP,id,120,y,100,26,0));
            add("BUTTON","−",wm::WS_TABSTOP,id+1,224,y,26,26,0);
            add("BUTTON","+",wm::WS_TABSTOP,id+2,252,y,26,26,0);
        }
        add("STATIC","▾ 동작",0,0,14,508,200,20,1);
        for (k,(id,label)) in [(TURN_LEFT,"↺ 왼쪽"),(TURN_RIGHT,"↻ 오른쪽"),(FLIP_H,"⇋ 좌우"),(FLIP_V,"⇅ 상하")].into_iter().enumerate() {
            add("BUTTON",label,wm::WS_TABSTOP,id,14+k as i32*66,534,62,28,0);
        }
        for (k,(id,label)) in [(CROP,"자르기"),(SWAP,"바꾸기"),(PLACE,"정렬 ▾"),(SPREAD,"분배")].into_iter().enumerate() {
            let c = add("BUTTON",label,wm::WS_TABSTOP,id,14+k as i32*66,568,62,28,0);
            // Cropping, replacing and spreading apply to images and several objects.
            if id != PLACE { EnableWindow(c,0); }
        }
        for e in edits {
            let previous = wm::SetWindowLongPtrW(e,wm::GWLP_WNDPROC,edit_proc as *const () as usize as isize);
            EDIT_PROC.with(|p| p.set(previous));
        }
    }

    /// Opens the panel beside the page.
    pub unsafe fn show(&mut self,owner:HWND,dpi:u32) {
        if self.hwnd.is_null() || self.dpi != dpi { self.create(owner,dpi); }
        self.open = true;
        self.shown = None;
        wm::ShowWindow(self.hwnd,wm::SW_SHOW);
    }

    pub unsafe fn hide(&mut self) {
        self.open = false;
        if !self.hwnd.is_null() { wm::ShowWindow(self.hwnd,wm::SW_HIDE); }
    }

    /// Fits the panel between the tool bar and the status bar at the right edge.
    pub unsafe fn place(&mut self,owner:HWND,top:i32,bottom:i32,dpi:u32) {
        if !self.open { return; }
        if self.dpi != dpi { self.show(owner,dpi); }
        let mut rc:RECT = zeroed();
        GetClientRect(owner,&mut rc);
        let w = self.width(dpi);
        let (x,h) = (rc.right-w,(rc.bottom-top-bottom).max(0));
        let mut now:RECT = zeroed();
        wm::GetWindowRect(self.hwnd,&mut now);
        let mut origin = POINT { x:now.left, y:now.top };
        gdi::ScreenToClient(owner,&mut origin);
        if (origin.x,origin.y,now.right-now.left,now.bottom-now.top) != (x,top,w,h) {
            wm::MoveWindow(self.hwnd,x,top,w,h,1);
        }
    }

    /// Shows `view`, or disables the controls when no text is being edited.
    pub unsafe fn sync(&mut self,view:Option<View>) {
        if !self.open || self.hwnd.is_null() || self.shown.as_ref()==Some(&view) { return; }
        let item = |id:i32| wm::GetDlgItem(self.hwnd,id);
        let focus = GetFocus();
        let on = i32::from(view.is_some());
        for id in [FONT,SIZE,GROW,SHRINK,COLOR,BOLD,ITALIC,UNDERLINE,STRIKE,SUPER,SUB,TURN_LEFT,TURN_RIGHT,FLIP_H,FLIP_V,PLACE]
            .into_iter().chain(ALIGN..ALIGN+4).chain(FIELDS.iter().flat_map(|&(id,_)| id..id+3)) {
            EnableWindow(item(id),on);
        }
        let v = view.clone().unwrap_or_default();
        let fonts = item(FONT);
        let name = to_wstring(&v.family);
        let mut found = wm::SendMessageW(fonts,wm::CB_FINDSTRINGEXACT,usize::MAX,name.as_ptr() as LPARAM);
        if found < 0 && !v.family.is_empty() {
            // The original font is not installed: list it first under its own name.
            found = wm::SendMessageW(fonts,wm::CB_INSERTSTRING,0,name.as_ptr() as LPARAM);
        }
        wm::SendMessageW(fonts,wm::CB_SETCURSEL,found.max(-1) as usize,0);
        let sizes = item(SIZE);
        if wm::GetWindow(sizes,wm::GW_CHILD) != focus { set_text(sizes,&if view.is_some() { number(v.size.into()) } else { String::new() }); }
        let check = |id:i32,on:bool| { wm::SendMessageW(item(id),wm::BM_SETCHECK,if on {BST_CHECKED} else {BST_UNCHECKED} as usize,0); };
        check(BOLD,v.bold);
        check(ITALIC,v.italic);
        check(UNDERLINE,v.underline);
        check(STRIKE,v.strike);
        check(SUPER,v.script==1);
        check(SUB,v.script==-1);
        for (k,a) in [Align::Left,Align::Center,Align::Right,Align::Justify].into_iter().enumerate() { check(ALIGN+k as i32,v.align==Some(a)); }
        let auto = |x:Option<f64>| x.map_or_else(|| "자동".to_owned(),number);
        let values = [auto(v.line),number(v.paragraph),auto(v.tracking),number(v.height),number(v.width)];
        for ((id,_),value) in FIELDS.into_iter().zip(values) {
            let field = item(id);
            if field != focus { set_text(field,if view.is_some() { &value } else { "" }); }
        }
        gdi::InvalidateRect(item(COLOR),null(),0);
        self.shown = Some(view);
    }

    fn view(&self) -> Option<&View> { self.shown.as_ref().and_then(Option::as_ref) }
}

unsafe fn state_of(panel:HWND) -> Option<(HWND,&'static mut AppState)> {
    let owner = wm::GetParent(panel);
    let state = wm::GetWindowLongPtrW(owner,wm::GWLP_USERDATA) as *mut AppState;
    (!state.is_null()).then(|| (owner,&mut *state))
}

/// The command a control asks for, reading the panel's fields.
unsafe fn command(panel:HWND,id:i32,code:u32,view:&View) -> Option<Command> {
    const BN_CLICKED:u32 = 0;
    const CBN_SELCHANGE:u32 = 1;
    const CBN_KILLFOCUS:u32 = 4;
    const EN_KILLFOCUS:u32 = 0x200;
    let item = |id:i32| wm::GetDlgItem(panel,id);
    let field = |id:i32| window_text(item(id));
    let differs = |a:f64,b:f64| (a-b).abs() > 0.004;
    let step = |id:i32,sign:f64| -> Option<Command> {
        let current = parse(&field(id));
        Some(match id {
            LINE => Command::Line(Some((current.or(view.line).unwrap_or(1.6)+0.1*sign).max(0.5))),
            PARAGRAPH => Command::Paragraph((current.unwrap_or(view.paragraph)+sign).max(0.)),
            TRACKING => Command::Tracking(Some(current.or(view.tracking).unwrap_or(0.)+0.1*sign)),
            HEIGHT => Command::Height((current.unwrap_or(view.height)+0.1*sign).max(0.1)),
            _ => Command::Width((current.unwrap_or(view.width)+0.1*sign).max(0.1)),
        })
    };
    match (id,code) {
        (FONT,CBN_SELCHANGE) => {
            let at = wm::SendMessageW(item(FONT),wm::CB_GETCURSEL,0,0);
            let len = wm::SendMessageW(item(FONT),wm::CB_GETLBTEXTLEN,at as usize,0);
            if at < 0 || len <= 0 { return None; }
            let mut b = vec![0u16;len as usize+1];
            wm::SendMessageW(item(FONT),wm::CB_GETLBTEXT,at as usize,b.as_mut_ptr() as LPARAM);
            let name = String::from_utf16_lossy(&b[..len as usize]);
            (name != view.family).then_some(Command::Font(name))
        }
        (SIZE,CBN_SELCHANGE) => {
            let at = wm::SendMessageW(item(SIZE),wm::CB_GETCURSEL,0,0);
            SIZES.get(usize::try_from(at).ok()?).and_then(|v| parse(v)).map(|v| Command::Size(v as f32))
        }
        (SIZE,CBN_KILLFOCUS) => parse(&field(SIZE)).filter(|&v| v >= 1. && v <= 500. && differs(v,view.size.into()))
            .map(|v| Command::Size(v as f32)),
        (GROW,BN_CLICKED) => Some(Command::Grow(1.)),
        (SHRINK,BN_CLICKED) => Some(Command::Grow(-1.)),
        (COLOR,BN_CLICKED) => {
            let mut custom = CUSTOM.with(Cell::get);
            let mut cc:CHOOSECOLORW = zeroed();
            cc.lStructSize = size_of::<CHOOSECOLORW>() as u32;
            cc.hwndOwner = wm::GetParent(panel);
            let rgb = view.color;
            cc.rgbResult = ((rgb>>16)&0xff)|(rgb&0xff00)|((rgb&0xff)<<16);
            cc.lpCustColors = custom.as_mut_ptr();
            cc.Flags = CC_RGBINIT|CC_FULLOPEN;
            let picked = ChooseColorW(&mut cc) != 0;
            CUSTOM.with(|c| c.set(custom));
            let bgr = cc.rgbResult;
            picked.then(|| Command::Color(((bgr&0xff)<<16)|(bgr&0xff00)|((bgr>>16)&0xff)))
        }
        (BOLD,BN_CLICKED) => Some(Command::Bold),
        (ITALIC,BN_CLICKED) => Some(Command::Italic),
        (UNDERLINE,BN_CLICKED) => Some(Command::Underline),
        (STRIKE,BN_CLICKED) => Some(Command::Strike),
        (SUPER,BN_CLICKED) => Some(Command::Superscript),
        (SUB,BN_CLICKED) => Some(Command::Subscript),
        (a,BN_CLICKED) if (ALIGN..ALIGN+4).contains(&a) =>
            Some(Command::Align([Align::Left,Align::Center,Align::Right,Align::Justify][(a-ALIGN) as usize])),
        (TURN_LEFT,BN_CLICKED) => Some(Command::Turn(false)),
        (TURN_RIGHT,BN_CLICKED) => Some(Command::Turn(true)),
        (FLIP_H,BN_CLICKED) => Some(Command::Flip(true)),
        (FLIP_V,BN_CLICKED) => Some(Command::Flip(false)),
        (PLACE,BN_CLICKED) => {
            let menu = wm::CreatePopupMenu();
            for (k,label) in ["왼쪽 맞춤","가운데 맞춤","오른쪽 맞춤","위쪽 맞춤","중간 맞춤","아래쪽 맞춤"].into_iter().enumerate() {
                if k == 3 { wm::AppendMenuW(menu,wm::MF_SEPARATOR,0,null()); }
                wm::AppendMenuW(menu,wm::MF_STRING,k+1,to_wstring(label).as_ptr());
            }
            let mut r:RECT = zeroed();
            wm::GetWindowRect(item(PLACE),&mut r);
            let picked = wm::TrackPopupMenu(menu,wm::TPM_RETURNCMD|wm::TPM_NONOTIFY,r.left,r.bottom,0,panel,null());
            wm::DestroyMenu(menu);
            (picked > 0).then(|| Command::Place((picked-1) as u8))
        }
        (f,BN_CLICKED) if FIELDS.iter().any(|&(id,_)| f==id+1 || f==id+2) => {
            let id = FIELDS.iter().map(|&(id,_)| id).find(|&id| f==id+1 || f==id+2)?;
            step(id,if f==id+2 {1.} else {-1.})
        }
        (f,EN_KILLFOCUS) => {
            if CANCELLED.with(|c| c.replace(false)) { return None; }
            let text = field(f);
            let auto = text.trim().is_empty() || text.trim()=="자동";
            let value = parse(&text);
            match f {
                LINE if auto => view.line.is_some().then_some(Command::Line(None)),
                LINE => value.filter(|&v| v >= 0.3 && v <= 10. && view.line.is_none_or(|l| differs(v,l))).map(|v| Command::Line(Some(v))),
                PARAGRAPH => value.filter(|&v| v >= 0. && v <= 500. && differs(v,view.paragraph)).map(Command::Paragraph),
                TRACKING if auto => view.tracking.is_some().then_some(Command::Tracking(None)),
                TRACKING => value.filter(|&v| v.abs() <= 100. && view.tracking.is_none_or(|t| differs(v,t))).map(|v| Command::Tracking(Some(v))),
                HEIGHT => value.filter(|&v| v >= 0.05 && v <= 200. && differs(v,view.height)).map(Command::Height),
                WIDTH_CM => value.filter(|&v| v >= 0.05 && v <= 200. && differs(v,view.width)).map(Command::Width),
                _ => None,
            }
        }
        _ => None,
    }
}

unsafe extern "system" fn panel_proc(hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM) -> LRESULT {
    match msg {
        wm::WM_COMMAND => {
            let (id,code) = ((wparam & 0xffff) as i32,(wparam >> 16) as u32);
            let Some((owner,state)) = state_of(hwnd) else { return 0 };
            if id == CLOSE && code == 0 {
                state.editor.panel.hide();
                state.refresh_view(owner,true);
                SetFocus(owner);
                return 0;
            }
            let Some(view) = state.editor.panel.view().cloned() else { return 0 };
            if let Some(command) = command(hwnd,id,code,&view) {
                state.session_format(owner,command);
            }
            // Show the edit's values again, also over a cancelled or unreadable entry.
            state.editor.panel.shown = None;
            state.sync_panel();
            // Buttons hand the keyboard back to the text; fields keep it while typing.
            const BN_CLICKED:u32 = 0;
            const CBN_SELCHANGE:u32 = 1;
            const CBN_CLOSEUP:u32 = 8;
            if matches!(code,BN_CLICKED|CBN_CLOSEUP) || (code==CBN_SELCHANGE && id==FONT) { SetFocus(owner); }
            0
        }
        wm::WM_DRAWITEM => {
            let draw = &*(lparam as *const windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT);
            let Some((_,state)) = state_of(hwnd) else { return 0 };
            let panel = &state.editor.panel;
            let r = draw.rcItem;
            let dc = draw.hDC;
            let enabled = draw.itemState & 4 == 0;
            gdi::FillRect(dc,&r,gdi::GetSysColorBrush(if draw.itemState & 1 != 0 { 16 } else { 15 }));
            gdi::FrameRect(dc,&r,gdi::GetSysColorBrush(16));
            let old = gdi::SelectObject(dc,panel.fonts.get(2).copied().unwrap_or(0) as _);
            gdi::SetBkMode(dc,1);
            gdi::SetTextColor(dc,gdi::GetSysColor(if enabled {18} else {17}));
            let mut text_rect = RECT { left:r.left, top:r.top, right:r.right, bottom:r.bottom-(r.bottom-r.top)/4 };
            let label = to_wstring("A  ▾");
            gdi::DrawTextW(dc,label.as_ptr(),-1,&mut text_rect,gdi::DT_CENTER|gdi::DT_VCENTER|gdi::DT_SINGLELINE);
            gdi::SelectObject(dc,old);
            if let Some(v) = panel.view() {
                let c = v.color;
                let brush = gdi::CreateSolidBrush(((c>>16)&0xff)|(c&0xff00)|((c&0xff)<<16));
                let h = (r.bottom-r.top)/6;
                let bar = RECT { left:r.left+(r.right-r.left)/4, top:r.bottom-h-3, right:r.right-(r.right-r.left)/4, bottom:r.bottom-3 };
                gdi::FillRect(dc,&bar,brush);
                gdi::DeleteObject(brush as _);
            }
            1
        }
        wm::WM_CTLCOLORSTATIC | wm::WM_ERASEBKGND => {
            let Some((_,state)) = state_of(hwnd) else { return wm::DefWindowProcW(hwnd,msg,wparam,lparam) };
            let brush = state.editor.panel.brush;
            if msg == wm::WM_ERASEBKGND {
                let mut r:RECT = zeroed();
                GetClientRect(hwnd,&mut r);
                gdi::FillRect(wparam as _,&r,brush as _);
                // A line between the page and the panel.
                gdi::FillRect(wparam as _,&RECT { left:0, top:0, right:1, bottom:r.bottom },gdi::GetSysColorBrush(16));
                return 1;
            }
            gdi::SetBkColor(wparam as _,0x00ffffff);
            brush
        }
        _ => wm::DefWindowProcW(hwnd,msg,wparam,lparam),
    }
}

impl AppState {
    pub(crate) unsafe fn place_panel(&mut self,hwnd:HWND) {
        let (top,bottom,dpi) = (self.top_bar_offset(),self.bottom_bar_offset(),self.window_dpi);
        self.editor.panel.place(hwnd,top,bottom,dpi);
    }

    /// Opens the properties panel for the text being edited.
    pub(crate) unsafe fn open_panel(&mut self,hwnd:HWND) {
        if self.editor.panel.open { return; }
        self.editor.panel.show(hwnd,self.window_dpi);
        self.refresh_view(hwnd,true);
        self.place_panel(hwnd);
        self.sync_panel();
    }

    pub(crate) unsafe fn sync_panel(&mut self) {
        let view = self.editor.session.as_ref().map(|s| s.view());
        self.editor.panel.sync(view);
    }
}

/// Presses a panel button as a click would.
#[cfg(test)]
pub(super) unsafe fn press(panel:&Panel,name:&str) {
    let id = match name { "bold" => BOLD, "center" => ALIGN+1, "grow" => GROW, "turn" => TURN_RIGHT, _ => panic!("{name}") };
    wm::SendMessageW(panel.hwnd,wm::WM_COMMAND,id as usize,wm::GetDlgItem(panel.hwnd,id) as LPARAM);
}

/// Texts of the font, size and number fields.
#[cfg(test)]
pub(super) unsafe fn fields(panel:&Panel) -> Vec<String> {
    [FONT,SIZE].into_iter().chain(FIELDS.iter().map(|&(id,_)| id)).map(|id| window_text(wm::GetDlgItem(panel.hwnd,id))).collect()
}
