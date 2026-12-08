use super::*;
use watermark::Settings;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::Graphics::Gdi::*;
const SS_OWNERDRAW: u32 = 13;
const SS_CENTER: u32 = 1;

struct DialogState { text:String, settings:Settings, result:Option<(String,Settings)>, doc:*mut c_void, page:i32, pages:i32, ready:bool }
pub(super) fn word(data:&mut Vec<u8>,n:u16){data.extend_from_slice(&n.to_le_bytes());}
pub(super) fn dword(data:&mut Vec<u8>,n:u32){data.extend_from_slice(&n.to_le_bytes());}
pub(super) fn string(data:&mut Vec<u8>,s:&str){for n in s.encode_utf16().chain(Some(0)){word(data,n);}}
pub(super) fn control(data:&mut Vec<u8>,id:u16,class:u16,title:&str,r:[u16;4],style:u32){
    while data.len()%4!=0{data.push(0);}dword(data,WS_CHILD|WS_VISIBLE|style);dword(data,0);
    for n in r{word(data,n);}word(data,id);word(data,0xffff);word(data,class);string(data,title);word(data,0);
}
fn template()->Vec<u32>{
    let mut d=Vec::new();dword(&mut d,WS_POPUP|WS_CAPTION|WS_SYSMENU|DS_MODALFRAME as u32|DS_SETFONT as u32|DS_CENTER as u32);dword(&mut d,0);word(&mut d,0);
    for n in [0,0,660,450]{word(&mut d,n);}word(&mut d,0);word(&mut d,0);string(&mut d,"워터마크 설정");word(&mut d,9);string(&mut d,"맑은 고딕");
    let mut count=0u16;
    let mut add=|id:u16,class:u16,title:&str,r:[u16;4],style:u32|{control(&mut d,id,class,title,r,style);count+=1;};
    let edit=WS_BORDER|WS_TABSTOP|ES_AUTOHSCROLL as u32;
    let check=WS_TABSTOP|BS_AUTOCHECKBOX as u32;
    let radio=WS_TABSTOP|BS_AUTORADIOBUTTON as u32;
    let combo=WS_BORDER|WS_TABSTOP|WS_VSCROLL|CBS_DROPDOWNLIST as u32;
    add(110,0x80,"텍스트",[12,10,70,16],radio|WS_GROUP);add(111,0x80,"파일",[86,10,70,16],radio);
    add(100,0x81,"",[12,30,290,36],WS_BORDER|WS_TABSTOP|WS_VSCROLL|ES_MULTILINE as u32|ES_AUTOVSCROLL as u32|ES_WANTRETURN as u32);
    add(113,0x81,"",[12,72,222,20],edit|ES_READONLY as u32);add(112,0x80,"파일 선택...",[240,72,62,20],WS_TABSTOP);
    add(114,0x80,"글꼴 선택...",[12,100,170,22],WS_TABSTOP);
    add(201,0x82,"크기(pt)",[188,104,52,14],0);add(115,0x81,"24",[242,100,60,22],edit);
    add(116,0x80,"굵게",[12,130,60,16],check);add(117,0x80,"기울임",[78,130,72,16],check);add(118,0x80,"밑줄",[155,130,60,16],check);add(119,0x80,"색상...",[230,127,72,22],WS_TABSTOP);
    add(120,0x80,"페이지 너비 비율 (%)",[12,155,175,18],check);add(121,0x81,"50",[222,153,80,22],edit);
    add(202,0x82,"위치 (9방향)",[12,186,100,14],0);add(122,0x85,"",[122,182,180,150],combo);
    add(203,0x82,"X 이동(cm)",[12,212,85,14],0);add(123,0x81,"0",[100,208,65,22],edit);
    add(204,0x82,"Y 이동(cm)",[178,212,65,14],0);add(124,0x81,"0",[246,208,56,22],edit);
    add(125,0x80,"타일 반복",[12,240,90,18],check);
    add(205,0x82,"가로 간격(cm)",[12,266,85,14],0);add(126,0x81,"2",[100,262,65,22],edit);
    add(206,0x82,"세로 간격(cm)",[178,266,65,14],0);add(127,0x81,"2",[246,262,56,22],edit);
    add(207,0x82,"회전 각도(°)",[12,294,100,14],0);add(128,0x85,"",[122,290,180,130],WS_BORDER|WS_TABSTOP|WS_VSCROLL|CBS_DROPDOWN as u32);
    add(208,0x82,"불투명도(%)",[12,322,100,14],0);add(129,0x81,"20",[222,318,80,22],edit);
    add(130,0x84,"",[12,344,290,12],SBS_HORZ as u32|WS_TABSTOP);
    add(131,0x80,"텍스트 앞",[12,366,120,18],radio|WS_GROUP);add(132,0x80,"텍스트 뒤",[155,366,120,18],radio);
    add(133,0x80,"템플릿 파일로 저장",[12,398,155,18],check);add(134,0x80,"템플릿 불러오기...",[178,394,124,22],WS_TABSTOP);
    add(140,0x82,"",[320,10,326,374],SS_OWNERDRAW);
    add(141,0x80,"|◀",[340,392,40,22],WS_TABSTOP);add(142,0x80,"◀",[385,392,40,22],WS_TABSTOP);
    add(145,0x82,"1 / 1",[435,396,95,18],SS_CENTER);add(143,0x80,"▶",[536,392,40,22],WS_TABSTOP);add(144,0x80,"▶|",[581,392,40,22],WS_TABSTOP);
    add(209,0x82,"저장하면 페이지 내용으로 합쳐집니다.",[12,430,390,14],0);
    add(IDOK as u16,0x80,"적용",[480,424,78,20],WS_TABSTOP|BS_DEFPUSHBUTTON as u32);add(IDCANCEL as u16,0x80,"취소",[568,424,78,20],WS_TABSTOP);
    d[8..10].copy_from_slice(&count.to_le_bytes());while d.len()%4!=0{d.push(0);}d.chunks_exact(4).map(|b|u32::from_le_bytes(b.try_into().unwrap())).collect()
}
pub(super) unsafe fn text(hwnd:HWND,id:i32)->String{let len=GetWindowTextLengthW(GetDlgItem(hwnd,id)).max(0).min(4096) as usize;let mut b=vec![0u16;len+1];let n=GetDlgItemTextW(hwnd,id,b.as_mut_ptr(),b.len() as i32);String::from_utf16_lossy(&b[..n as usize])}
unsafe fn set(hwnd:HWND,id:i32,value:&str){SetDlgItemTextW(hwnd,id,to_wstring(value).as_ptr());}
unsafe fn checked(hwnd:HWND,id:i32)->bool{IsDlgButtonChecked(hwnd,id)==BST_CHECKED}
unsafe fn check(hwnd:HWND,id:i32,value:bool){CheckDlgButton(hwnd,id,if value{BST_CHECKED}else{BST_UNCHECKED});}
unsafe fn refresh(hwnd:HWND,s:&DialogState){set(hwnd,145,&format!("{} / {}",s.page+1,s.pages.max(1)));InvalidateRect(GetDlgItem(hwnd,140),null(),0);}
unsafe fn enable_options(hwnd:HWND,s:&Settings){
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
    for id in [100,114,116,117,118,119]{EnableWindow(GetDlgItem(hwnd,id),(!s.use_file) as i32);}
    EnableWindow(GetDlgItem(hwnd,115),(!s.page_ratio) as i32);
    EnableWindow(GetDlgItem(hwnd,121),s.page_ratio as i32);
    EnableWindow(GetDlgItem(hwnd,122),(!s.tile) as i32);
    for id in [126,127]{EnableWindow(GetDlgItem(hwnd,id),s.tile as i32);}
}
unsafe fn populate(hwnd:HWND,s:&mut DialogState){
    s.ready=false;let c=&s.settings;set(hwnd,100,&s.text);set(hwnd,113,&c.file);set(hwnd,114,&format!("글꼴: {}",c.font));
    for (id,v) in [(115,c.size),(121,c.ratio),(123,c.x_cm),(124,c.y_cm),(126,c.gap_x),(127,c.gap_y),(129,c.opacity)]{set(hwnd,id,&format!("{}",v));}
    set(hwnd,128,&format!("{}",c.angle));SendDlgItemMessageW(hwnd,122,CB_SETCURSEL,c.anchor,0);
    for (id,v) in [(110,!c.use_file),(111,c.use_file),(116,c.bold),(117,c.italic),(118,c.underline),(120,c.page_ratio),(125,c.tile),(131,!c.behind),(132,c.behind)]{check(hwnd,id,v);}
    SetScrollRange(GetDlgItem(hwnd,130),SB_CTL,0,100,0);SetScrollPos(GetDlgItem(hwnd,130),SB_CTL,c.opacity as i32,1);
    enable_options(hwnd,&s.settings);s.ready=true;refresh(hwnd,s);
}
unsafe fn read(hwnd:HWND,s:&mut DialogState)->Result<(),String>{
    let number=|id:i32,min:f64,max:f64|->Result<f64,String>{let n=text(hwnd,id).trim().parse::<f64>().map_err(|_|"숫자 입력값을 확인하세요.")?;if !n.is_finite()||n<min||n>max{Err(format!("입력 범위: {} ~ {}",min,max))}else{Ok(n)}};
    let mut c=s.settings.clone();c.size=number(115,1.0,500.0)?;c.ratio=number(121,1.0,200.0)?;
    c.x_cm=number(123,-100.0,100.0)?;c.y_cm=number(124,-100.0,100.0)?;c.gap_x=number(126,0.0,100.0)?;c.gap_y=number(127,0.0,100.0)?;
    c.angle=number(128,-360.0,360.0)?;c.opacity=number(129,0.0,100.0)?;
    c.anchor=SendDlgItemMessageW(hwnd,122,CB_GETCURSEL,0,0).clamp(0,8) as usize;
    c.bold=checked(hwnd,116);c.italic=checked(hwnd,117);c.underline=checked(hwnd,118);c.page_ratio=checked(hwnd,120);c.tile=checked(hwnd,125);c.behind=checked(hwnd,132);c.use_file=checked(hwnd,111);
    s.text=text(hwnd,100);s.settings=c;SetScrollPos(GetDlgItem(hwnd,130),SB_CTL,s.settings.opacity as i32,1);enable_options(hwnd,&s.settings);Ok(())
}
unsafe fn preview(draw:&DRAWITEMSTRUCT,s:&DialogState){
    let dc=draw.hDC;let r=draw.rcItem;let br=CreateSolidBrush(0x00e8e8e8);FillRect(dc,&r,br);DeleteObject(br);
    let page=if s.doc.is_null(){null_mut()}else{FPDF_LoadPage(s.doc,s.page)};
    let (pw,ph)=if page.is_null(){(595.0,842.0)}else{(FPDF_GetPageWidth(page),FPDF_GetPageHeight(page))};
    let scale=((r.right-r.left-20) as f64/pw).min((r.bottom-r.top-20) as f64/ph);let w=(pw*scale).max(1.0) as i32;let h=(ph*scale).max(1.0) as i32;
    let bm=FPDFBitmap_Create(w,h,1);if bm.is_null(){if !page.is_null(){FPDF_ClosePage(page);}return;}
    FPDFBitmap_FillRect(bm,0,0,w,h,0xffffffff);let stride=FPDFBitmap_GetStride(bm) as usize;
    if s.settings.behind {watermark::paint(std::slice::from_raw_parts_mut(FPDFBitmap_GetBuffer(bm),stride*h as usize),w,h,stride,pw,&s.text,&s.settings);}
    if !page.is_null(){FPDF_RenderPageBitmap(bm,page,0,0,w,h,0,FPDF_ANNOT);}
    if !s.settings.behind {watermark::paint(std::slice::from_raw_parts_mut(FPDFBitmap_GetBuffer(bm),stride*h as usize),w,h,stride,pw,&s.text,&s.settings);}
    let mut info:BITMAPINFO=zeroed();info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;info.bmiHeader.biWidth=w;info.bmiHeader.biHeight=-h;info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;
    StretchDIBits(dc,r.left+(r.right-r.left-w)/2,r.top+(r.bottom-r.top-h)/2,w,h,0,0,w,h,FPDFBitmap_GetBuffer(bm) as _,&info,DIB_RGB_COLORS,SRCCOPY);
    FPDFBitmap_Destroy(bm);if !page.is_null(){FPDF_ClosePage(page);}
}
unsafe fn pick_file(hwnd:HWND,filter:&str)->Option<String>{let mut path=vec![0u16;32768];let filter=to_wstring(filter);let mut ofn:OPENFILENAMEW=zeroed();ofn.lStructSize=size_of::<OPENFILENAMEW>() as u32;ofn.hwndOwner=hwnd;ofn.lpstrFilter=filter.as_ptr();ofn.lpstrFile=path.as_mut_ptr();ofn.nMaxFile=path.len() as u32;ofn.Flags=OFN_FILEMUSTEXIST|OFN_NOCHANGEDIR;if GetOpenFileNameW(&mut ofn)==0{None}else{Some(String::from_utf16_lossy(&path[..path.iter().position(|&c|c==0).unwrap_or(0)]))}}
unsafe fn error(hwnd:HWND,e:&str){MessageBoxW(hwnd,to_wstring(e).as_ptr(),to_wstring("워터마크 설정").as_ptr(),MB_OK|MB_ICONINFORMATION);}
fn hex(s:&str)->String{s.as_bytes().iter().map(|b|format!("{:02x}",b)).collect()}
fn unhex(s:&str)->Result<String,String>{if s.len()%2!=0||!s.is_ascii(){return Err("템플릿 문자열 오류".into());}let b=(0..s.len()).step_by(2).map(|i|u8::from_str_radix(&s[i..i+2],16).map_err(|_|"템플릿 문자열 오류".to_string())).collect::<Result<Vec<_>,_>>()?;String::from_utf8(b).map_err(|_|"템플릿 인코딩 오류".into())}
fn encode(text:&str,c:&Settings)->String{format!("DaPDF-Watermark-1\n{}\n{}\n{}\n{}\n",hex(text),hex(&c.font),hex(&c.file),[
    c.size,c.color as f64,c.bold as u8 as f64,c.italic as u8 as f64,c.underline as u8 as f64,c.page_ratio as u8 as f64,c.ratio,c.anchor as f64,c.x_cm,c.y_cm,c.tile as u8 as f64,c.gap_x,c.gap_y,c.angle,c.opacity,c.behind as u8 as f64,c.use_file as u8 as f64].iter().map(|v|v.to_string()).collect::<Vec<_>>().join(","))}
fn decode(value:&str)->Result<(String,Settings),String>{
    let mut lines=value.lines();if lines.next()!=Some("DaPDF-Watermark-1"){return Err("DaPDF 워터마크 템플릿이 아닙니다".into());}
    let text=unhex(lines.next().ok_or("템플릿 내용 누락")?)?;let font=unhex(lines.next().ok_or("글꼴 누락")?)?;let file=unhex(lines.next().ok_or("파일 경로 누락")?)?;
    let n=lines.next().ok_or("설정 누락")?.split(',').map(|s|s.parse::<f64>().map_err(|_|"잘못된 설정값".to_string())).collect::<Result<Vec<_>,_>>()?;
    if n.len()!=17||n.iter().any(|v|!v.is_finite())||text.len()>4096||font.len()>128||file.len()>32768{return Err("템플릿 설정 오류".into());}
    let ranges=[(1.,500.),(0.,16777215.),(0.,1.),(0.,1.),(0.,1.),(0.,1.),(1.,200.),(0.,8.),(-100.,100.),(-100.,100.),(0.,1.),(0.,100.),(0.,100.),(-360.,360.),(0.,100.),(0.,1.),(0.,1.)];
    if n.iter().zip(ranges).any(|(&v,(min,max))|v<min||v>max){return Err("템플릿 입력 범위 오류".into());}
    let c=Settings{font,file,size:n[0],color:n[1] as u32,bold:n[2]!=0.,italic:n[3]!=0.,underline:n[4]!=0.,page_ratio:n[5]!=0.,ratio:n[6],anchor:n[7] as usize,x_cm:n[8],y_cm:n[9],tile:n[10]!=0.,gap_x:n[11],gap_y:n[12],angle:n[13],opacity:n[14],behind:n[15]!=0.,use_file:n[16]!=0.,image:None};Ok((text,c))
}
unsafe extern "system" fn dialog_proc(hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM)->isize{
    if msg==WM_INITDIALOG {
        SetWindowLongPtrW(hwnd,GWLP_USERDATA,lparam);let s=&mut *(lparam as *mut DialogState);
        for item in ["왼쪽 위","가운데 위","오른쪽 위","왼쪽 가운데","가운데","오른쪽 가운데","왼쪽 아래","가운데 아래","오른쪽 아래"]{SendDlgItemMessageW(hwnd,122,CB_ADDSTRING,0,to_wstring(item).as_ptr() as isize);}
        for item in ["-45","0","45"]{SendDlgItemMessageW(hwnd,128,CB_ADDSTRING,0,to_wstring(item).as_ptr() as isize);}
        SendDlgItemMessageW(hwnd,100,EM_SETLIMITTEXT,1024,0);populate(hwnd,s);
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(GetDlgItem(hwnd,100));return 0;
    }
    let ptr=GetWindowLongPtrW(hwnd,GWLP_USERDATA) as *mut DialogState;if ptr.is_null(){return 0;}
    let s=&mut *ptr;
    match msg{
        WM_DRAWITEM=>{let draw=&*(lparam as *const DRAWITEMSTRUCT);if draw.CtlID==140{preview(draw,s);return 1;}0}
        WM_HSCROLL=>{
            if lparam==GetDlgItem(hwnd,130) as isize {
                let old=GetScrollPos(GetDlgItem(hwnd,130),SB_CTL);let value=match wparam&0xffff{0=>old-1,1=>old+1,2=>old-10,3=>old+10,4|5=>(wparam>>16) as i32,6=>0,7=>100,_=>old}.clamp(0,100);
                set(hwnd,129,&value.to_string());if read(hwnd,s).is_ok(){refresh(hwnd,s);}return 1;
            }0
        }
        WM_COMMAND=>{
            if !s.ready{return 0;}let id=(wparam&0xffff) as i32;
            match id{
                IDOK=>{
                    if let Err(e)=read(hwnd,s){error(hwnd,&e);return 1;}
                    if s.settings.use_file&&s.settings.image.is_none(){error(hwnd,"워터마크 파일을 선택하세요.");return 1;}
                    if !s.settings.use_file&&s.text.trim().is_empty(){error(hwnd,"워터마크 문구를 입력하세요.");return 1;}
                    if checked(hwnd,133){let Some(path)=save_custom_dialog(hwnd,"watermark.dapdf-wm","DaPDF 워터마크 (*.dapdf-wm)\0*.dapdf-wm\0\0","dapdf-wm")else{return 1};if let Err(e)=annotations::atomic_write(Path::new(&path),encode(&s.text,&s.settings).as_bytes()){error(hwnd,&e);return 1;}}
                    s.result=Some((s.text.clone(),s.settings.clone()));EndDialog(hwnd,IDOK as isize);1
                }
                IDCANCEL=>{EndDialog(hwnd,IDCANCEL as isize);1}
                112=>{
                    if let Some(path)=pick_file(hwnd,"워터마크 이미지/PDF\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.tif;*.tiff;*.pdf\0\0"){
                        let mut settings=s.settings.clone();settings.file=path;
                        match settings.load_image(){Ok(())=>{settings.use_file=true;s.settings=settings;populate(hwnd,s);},Err(e)=>error(hwnd,&e)}
                    }1
                }
                114=>{
                    let mut lf:LOGFONTW=zeroed();let font=to_wstring(&s.settings.font);let count=(font.len()-1).min(31);lf.lfFaceName[..count].copy_from_slice(&font[..count]);lf.lfHeight=-(s.settings.size*96.0/72.0).round() as i32;lf.lfWeight=if s.settings.bold{700}else{400};lf.lfItalic=s.settings.italic as u8;lf.lfUnderline=s.settings.underline as u8;
                    let mut cf:CHOOSEFONTW=zeroed();cf.lStructSize=size_of::<CHOOSEFONTW>() as u32;cf.hwndOwner=hwnd;cf.lpLogFont=&mut lf;cf.Flags=CF_SCREENFONTS|CF_INITTOLOGFONTSTRUCT|CF_EFFECTS;cf.rgbColors=s.settings.color;
                    if ChooseFontW(&mut cf)!=0{s.settings.font=String::from_utf16_lossy(&lf.lfFaceName[..lf.lfFaceName.iter().position(|&v|v==0).unwrap_or(32)]);s.settings.size=(cf.iPointSize as f64/10.0).clamp(1.,500.);s.settings.color=cf.rgbColors;s.settings.bold=lf.lfWeight>=600;s.settings.italic=lf.lfItalic!=0;s.settings.underline=lf.lfUnderline!=0;populate(hwnd,s);}1
                }
                119=>{let mut colors=[0u32;16];let mut cc:CHOOSECOLORW=zeroed();cc.lStructSize=size_of::<CHOOSECOLORW>() as u32;cc.hwndOwner=hwnd;cc.rgbResult=s.settings.color;cc.lpCustColors=colors.as_mut_ptr();cc.Flags=CC_RGBINIT|CC_FULLOPEN;if ChooseColorW(&mut cc)!=0{s.settings.color=cc.rgbResult;refresh(hwnd,s);}1}
                134=>{
                    if let Some(path)=pick_file(hwnd,"DaPDF 워터마크 (*.dapdf-wm)\0*.dapdf-wm\0\0"){
                        let loaded=fs::read_to_string(&path).map_err(|e|e.to_string()).and_then(|data|decode(&data)).and_then(|(t,mut c)|{if c.use_file{c.load_image()?;}Ok((t,c))});
                        match loaded{Ok((t,c))=>{s.text=t;s.settings=c;populate(hwnd,s);},Err(e)=>error(hwnd,&e)}
                    }1
                }
                141..=144=>{s.page=match id{141=>0,142=>(s.page-1).max(0),143=>(s.page+1).min((s.pages-1).max(0)),_ =>(s.pages-1).max(0)};refresh(hwnd,s);1}
                100|110|111|115..=118|120..=129|131|132=>{if read(hwnd,s).is_ok(){refresh(hwnd,s);}1}
                _=>0,
            }
        }
        WM_CLOSE=>{EndDialog(hwnd,IDCANCEL as isize);1}
        _=>0,
    }
}
pub(super) fn show(owner:HWND,doc:*mut c_void,page:i32,text:&str,settings:&Settings)->Result<Option<(String,Settings)>,String>{
    let template=template();let mut state=DialogState{text:text.into(),settings:settings.clone(),result:None,doc,page,pages:if doc.is_null(){0}else{unsafe{FPDF_GetPageCount(doc)}},ready:false};
    let result=unsafe{DialogBoxIndirectParamW(GetModuleHandleW(null()),template.as_ptr() as _,owner,Some(dialog_proc),&mut state as *mut _ as LPARAM)};
    if result==-1{Err("워터마크 설정창을 열 수 없습니다".into())}else{Ok(state.result)}
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn template_roundtrip(){let mut c=Settings::default();c.angle=-45.;c.tile=true;c.x_cm=2.5;c.opacity=37.;c.bold=true;c.font="굴림".into();let (text,decoded)=decode(&encode("한글\n워터마크",&c)).unwrap();assert_eq!(text,"한글\n워터마크");assert!(decoded==c);assert!(decode("broken").is_err());}
}
