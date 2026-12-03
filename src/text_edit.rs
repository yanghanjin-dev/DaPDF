//! Editable lines and paragraphs are rebuilt from the native text objects of a visible page.
use super::*;
use bake::Page;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

type Handle = *mut c_void;
#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFPage_CountObjects(page: Handle) -> i32;
    fn FPDFPage_GetObject(page: Handle, index: i32) -> Handle;
    fn FPDFPageObj_GetType(object: Handle) -> i32;
    fn FPDFPageObj_GetBounds(object: Handle, l: *mut f32, b: *mut f32, r: *mut f32, t: *mut f32) -> i32;
    fn FPDFTextObj_GetText(object: Handle, text: Handle, buffer: *mut u16, bytes: u32) -> u32;
    fn FPDFPage_RemoveObject(page: Handle, object: Handle) -> i32;
    fn FPDFPageObj_Destroy(object: Handle);
    fn FPDFTextObj_GetFontSize(object: Handle, size: *mut f32) -> i32;
    fn FPDFPageObj_GetMatrix(object: Handle, matrix: *mut bake::Matrix) -> i32;
    fn FPDFPageObj_GetFillColor(object: Handle, r: *mut u32, g: *mut u32, b: *mut u32, a: *mut u32) -> i32;
    fn FPDFPage_InsertObjectAtIndex(page: Handle, object: Handle, index: usize) -> i32;
}

#[derive(Clone, Copy, PartialEq, Default)]
struct Bounds { left: f64, top: f64, right: f64, bottom: f64 }
impl Bounds {
    fn height(self) -> f64 { self.bottom - self.top }
    fn union(self, b: Self) -> Self {
        Self { left: self.left.min(b.left), top: self.top.min(b.top),
            right: self.right.max(b.right), bottom: self.bottom.max(b.bottom) }
    }
    fn contains(self, x: f64, y: f64) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

#[derive(Clone, PartialEq)]
struct Run { index: i32, bounds: Bounds, text: String }
#[derive(Clone, PartialEq)]
struct Line { runs: Vec<Run>, bounds: Bounds, text: String }
#[derive(Clone, PartialEq)]
struct Block { lines: Vec<Line>, bounds: Bounds }
impl Block {
    fn text(&self) -> String { self.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\r\n") }
}

unsafe fn blocks(doc: Handle, index: i32, paragraphs: bool) -> Result<Vec<Block>, String> {
    let page = Page::load(doc, index)?;
    let tp = FPDFText_LoadPage(page.0);
    if tp.is_null() { return Err("페이지의 텍스트를 열 수 없습니다".into()); }
    let mut runs = Vec::new();
    let mut rules = Vec::new();
    let (w,h) = page.size();
    for i in 0..FPDFPage_CountObjects(page.0) {
        let obj = FPDFPage_GetObject(page.0, i);
        let kind=FPDFPageObj_GetType(obj);
        if !matches!(kind,1|2) { continue; }
        let (mut l, mut b, mut r, mut t) = (0., 0., 0., 0.);
        if FPDFPageObj_GetBounds(obj, &mut l, &mut b, &mut r, &mut t) == 0 { continue; }
        let [left, top, right, bottom] = page.displayed_rect(&PdfRect { left:l.into(), top:t.into(), right:r.into(), bottom:b.into() });
        if kind==2 {
            if (right-left)*w > 10. || (bottom-top)*h > 10. {
                rules.push(Bounds {left,top,right,bottom});
            }
            continue;
        }
        if !(left < right && top < bottom) { continue; }
        let bytes = FPDFTextObj_GetText(obj, tp, null_mut(), 0);
        let mut buf = vec![0; (bytes / 2) as usize];
        if buf.len() < 2 || FPDFTextObj_GetText(obj, tp, buf.as_mut_ptr(), bytes) != bytes { continue; }
        let text = String::from_utf16_lossy(&buf[..buf.len()-1]);
        if !text.is_empty() { runs.push(Run { index:i, bounds:Bounds {left,top,right,bottom}, text }); }
    }
    FPDFText_ClosePage(tp);
    Ok(group(runs, h/w, paragraphs, &rules))
}

fn group(mut runs: Vec<Run>, aspect: f64, paragraphs: bool, rules: &[Bounds]) -> Vec<Block> {
    // Establish rows with full-size letters first. Smaller punctuation and superscripts
    // can then join their row without shifting the baseline of adjacent rows.
    runs.sort_by(|a,b| b.bounds.height().total_cmp(&a.bounds.height()));
    let mut rows: Vec<(Bounds,Vec<Run>)> = Vec::new();
    for run in runs {
        let r = run.bounds;
        let center = (r.top+r.bottom)/2.;
        let row = rows.iter_mut().filter(|(anchor,_)| {
            let overlap = anchor.bottom.min(r.bottom) - anchor.top.max(r.top);
            overlap >= 0.4 * r.height()
                && (center - (anchor.top+anchor.bottom)/2.).abs() <= anchor.height()*0.58
        }).min_by(|(a,_),(b,_)| {
            let distance = |v:Bounds| (v.top + v.bottom - 2.*center).abs();
            distance(*a).total_cmp(&distance(*b))
        });
        if let Some((_,items)) = row { items.push(run); }
        else { rows.push((r,vec![run])); }
    }
    let mut lines = Vec::new();
    for (anchor,mut items) in rows {
        items.sort_by(|a,b| a.bounds.left.total_cmp(&b.bounds.left));
        let em = anchor.height()*aspect;
        let mut current: Option<Line> = None;
        for run in items {
            let r = run.bounds;
            if let Some(line) = &mut current {
                let gap = r.left-line.bounds.right;
                let y = (r.top+r.bottom)/2.;
                let divider = rules.iter().any(|rule| rule.top < y && y < rule.bottom
                    && [rule.left,rule.right].iter().any(|&x| line.bounds.right < x && x < r.left));
                if gap <= 1.65*em && !divider {
                    if gap > 0.20*em && !line.text.ends_with(' ') && !run.text.starts_with(' ') {
                        line.text.push(' ');
                    }
                    line.text.push_str(&run.text);
                    line.bounds = line.bounds.union(r);
                    line.runs.push(run);
                    continue;
                }
            }
            if let Some(line) = current.take() { lines.push(line); }
            current = Some(Line { text:run.text.clone(), bounds:r, runs:vec![run] });
        }
        if let Some(line) = current { lines.push(line); }
    }
    lines.sort_by(|a,b| a.bounds.top.total_cmp(&b.bounds.top).then(a.bounds.left.total_cmp(&b.bounds.left)));
    let mut result: Vec<Block> = Vec::new();
    for line in lines {
        let b = line.bounds;
        if line.text.trim().is_empty() { continue; }
        if paragraphs {
            let candidate = result.iter().rposition(|p| {
                let last = p.lines.last().unwrap().bounds;
                let em = last.height().max(b.height());
                let gap = b.top-last.bottom;
                let left = last.left.max(b.left);
                let right = last.right.min(b.right);
                left < right && gap >= -0.15*em && gap <= 1.4*em
                    && (b.left-p.bounds.left).abs() <= 4.*em*aspect
                    && !rules.iter().any(|rule| rule.left < right && rule.right > left
                        && [rule.top,rule.bottom].iter().any(|&y| y > (last.top+last.bottom)/2.
                            && y < (b.top+b.bottom)/2.))
            });
            if let Some(i) = candidate {
                let joined = result[i].bounds.union(b);
                let collides = result.iter().enumerate().any(|(j,p)| j!=i
                    && p.bounds.left < joined.right && p.bounds.right > joined.left
                    && p.bounds.top < joined.bottom && p.bounds.bottom > joined.top);
                if !collides {
                    result[i].bounds = joined;
                    result[i].lines.push(line);
                    continue;
                }
            }
        }
        result.push(Block { lines:vec![line], bounds:b });
    }
    result
}

#[derive(Default)]
pub(super) struct Editor {
    inline: Option<InlineEdit>,
    pub paragraphs: bool,
    pages: HashMap<i32, Vec<Block>>,
    selected: Option<(i32, usize)>,
    drag: Option<(i32, i32)>,
    delta: (f64,f64),
    pub switch_drag: Option<(i32,i32)>,
}

impl Editor {
    pub fn invalidate(&mut self) { self.pages.clear(); self.selected = None; self.cancel_drag(); }
    pub fn cancel_drag(&mut self) { self.drag = None; self.delta = (0.,0.); }
}

impl AppState {
    fn block_active(&self) -> bool {
        !self.read_only && self.active_tool == ActiveTool::EditText && self.input_mode == InputMode::Normal
    }

    unsafe fn cache_blocks(&mut self, page: i32) {
        self.editor.pages.entry(page).or_insert_with(|| blocks(self.doc,page,self.editor.paragraphs).unwrap_or_default());
    }

    pub(super) unsafe fn draw_blocks(&mut self, dc: Handle) {
        if !self.block_active() { return; }
        let visible = self.visible_pages();
        self.editor.pages.retain(|i,_| visible.iter().any(|(p,_)| i==p));
        for (page, area) in visible {
            self.cache_blocks(page);
            let saved = SaveDC(dc);
            IntersectClipRect(dc, self.last_draw_x+area.left, self.last_draw_y+area.top,
                self.last_draw_x+area.right, self.last_draw_y+area.bottom);
            for (i, block) in self.editor.pages[&page].iter().enumerate() {
                let selected = self.editor.selected == Some((page,i));
                let (dx,dy) = if selected { self.editor.delta } else { (0.,0.) };
                let b = block.bounds;
                let p = self.view_pixel(area,b.left+dx,b.top+dy);
                let q = self.view_pixel(area,b.right+dx,b.bottom+dy);
                let rect = RECT { left:self.last_draw_x+p.x.min(q.x)-2, top:self.last_draw_y+p.y.min(q.y)-2,
                    right:self.last_draw_x+p.x.max(q.x)+2, bottom:self.last_draw_y+p.y.max(q.y)+2 };
                draw_thumbnail_outline(dc,rect,if selected {0x00b87319} else {0x00d9ccbd},if selected {2} else {1});
                if selected {
                    let brush=CreateSolidBrush(0x00cc8c44);
                    let radius=toolbar_scale(2,self.window_dpi);
                    for x in [rect.left,rect.right] {
                        for y in [rect.top,rect.bottom] {
                            FillRect(dc,&RECT {left:x-radius,top:y-radius,right:x+radius+1,bottom:y+radius+1},brush);
                        }
                    }
                    DeleteObject(brush);
                }
            }
            windows_sys::Win32::Graphics::Gdi::RestoreDC(dc,saved);
        }
    }

    pub(super) unsafe fn select_block(&mut self, hwnd: HWND, x:i32, y:i32) -> bool {
        if self.read_only || self.active_tool != ActiveTool::EditText { return false; }
        if !self.block_active() { return true; }
        self.editor.selected = self.page_point(x,y).and_then(|(page,px,py)| {
            self.cache_blocks(page);
            self.editor.pages[&page].iter().rposition(|b| b.bounds.contains(px,py)).map(|i| (page,i))
        });
        if self.editor.selected.is_some() {
            self.editor.drag = Some((x,y));
            self.status_msg = Some("클릭하여 바로 편집 · 드래그하여 이동".into());
            SetCapture(hwnd);
        }
        InvalidateRect(hwnd,null(),0);
        true
    }

    pub(super) unsafe fn drag_block(&mut self, hwnd:HWND, x:i32, y:i32, finish:bool) -> bool {
        let Some((sx,sy)) = self.editor.drag else { return false };
        let Some((page,i)) = self.editor.selected else { return false };
        if let (Some(a),Some(b)) = (self.page_point_in(page,sx,sy),self.page_point_in(page,x,y)) {
            let rect = self.editor.pages[&page][i].bounds;
            self.editor.delta = if (sx-x).abs().max((sy-y).abs()) < toolbar_scale(3,self.window_dpi) { (0.,0.) } else {
                ((b.0-a.0).clamp((-rect.left).min(0.),(1.-rect.right).max(0.)),
                 (b.1-a.1).clamp((-rect.top).min(0.),(1.-rect.bottom).max(0.)))
            };
        }
        if finish {
            let delta = self.editor.delta;
            self.editor.cancel_drag();
            ReleaseCapture();
            if delta != (0.,0.) { self.commit_block(hwnd,Change::Move(delta)); }
            else { self.begin_inline(hwnd,Some((x,y))); }
        }
        InvalidateRect(hwnd,null(),0);
        true
    }



    unsafe fn commit_block(&mut self, hwnd: HWND, change: Change) {
        let Some((p,i)) = self.editor.selected else { return };
        let Some(block) = self.editor.pages.get(&p).and_then(|v|v.get(i)).cloned() else {return};
        let (target_text,target_x,target_y) = match &change {
            Change::Move((dx,dy)) => (block.text(),block.bounds.left+dx,block.bounds.top+dy),
            Change::Replace(value) => (value.clone(),block.bounds.left,block.bounds.top),
        };
        let result=self.change_block(p,&block,change);
        let applied=result.is_ok();
        self.status_msg = Some(match result {
            Ok(()) => "텍스트 변경 완료".into(), Err(e) => e,
        });
        self.refresh_view(hwnd,true);
        if applied && !target_text.is_empty() {
            self.cache_blocks(p);
            self.editor.selected=self.editor.pages[&p].iter().enumerate()
                .filter(|(_,b)| b.text()==target_text)
                .min_by(|(_,a),(_,b)| {
                    let distance=|r:Bounds|(r.left-target_x).hypot(r.top-target_y);
                    distance(a.bounds).total_cmp(&distance(b.bounds))
                }).map(|(i,_)|(p,i));
        }
    }

    // Work on a detached PDF so a missing font or a failed page operation leaves the original intact.
    unsafe fn change_block(&mut self, p:i32, block:&Block, change:Change) -> Result<(),String> {
        if self.read_only { return Err("읽기 모드입니다".into()); }
        let bytes = annotations::serialize_document(self.doc,None)?;
        let copy = annotations::PdfDocument::from_bytes_with(&bytes,self.password.as_deref())?;
        let current = blocks(copy.0,p,self.editor.paragraphs)?;
        let matches = |other:&Block| {
            let b=other.bounds;
            let a=block.bounds;
            (a.left-b.left).abs().max((a.top-b.top).abs()).max((a.right-b.right).abs()).max((a.bottom-b.bottom).abs()) < 1e-5
                && other.lines.iter().flat_map(|l|&l.runs).map(|r|(r.index,&r.text))
                    .eq(block.lines.iter().flat_map(|l|&l.runs).map(|r|(r.index,&r.text)))
        };
        if !current.iter().any(matches) { return Err("페이지가 바뀌었습니다. 글을 다시 선택하세요".into()); }
        let page = Page::load(copy.0,p)?;
        match change {
            Change::Move((dx,dy)) => {
                let (x,y) = page.to_page(0.,0.);
                let (x2,y2) = page.to_page(dx,dy);
                for run in block.lines.iter().flat_map(|l| &l.runs) {
                    FPDFPageObj_Transform(FPDFPage_GetObject(page.0,run.index),1.,0.,0.,1.,x2-x,y2-y);
                }
            }
            Change::Replace(value) => replace(copy.0,&page,block,&value)?,
        }
        page.finish()?;
        drop(page);
        if !self.record_edit() { return Err("편집 이력을 저장할 수 없습니다".into()); }
        FPDF_CloseDocument(self.doc);
        self.doc = copy.0;
        std::mem::forget(copy);
        self.pdf_bytes = bytes;
        self.history.native_cache = None;
        self.thumb_cache.remove(&p);
        self.search_query_changed();
        self.text_selection = None;
        self.editor.invalidate();
        Ok(())
    }
}

enum Change { Move((f64,f64)), Replace(String) }

#[test]
fn mixed_fonts_form_whole_rows_and_respect_table_rules() {
    let run = |index,left,top,right,bottom,text:&str| Run {
        index, bounds:Bounds {left,top,right,bottom}, text:text.into()
    };
    let runs = vec![
        run(0,0.1,0.10,0.2,0.12,"제목"),
        run(1,0.1,0.14,0.19,0.16,"첫"),
        run(2,0.32,0.14,0.45,0.16,"끝"),
        run(3,0.20,0.143,0.31,0.159,"중간"),
        run(4,0.12,0.17,0.43,0.19,"다음 줄"),
        run(5,0.1,0.20,0.24,0.22,"왼쪽"),
        run(6,0.26,0.20,0.42,0.22,"오른쪽"),
    ];
    let rules = [
        Bounds {left:0.1,top:0.195,right:0.45,bottom:0.196},
        Bounds {left:0.25,top:0.195,right:0.251,bottom:0.23},
    ];
    let rows = group(runs.clone(),1.4,false,&rules);
    assert_eq!(rows.len(),5);
    assert_eq!(rows[1].text(),"첫 중간 끝");
    let paragraphs = group(runs,1.4,true,&rules);
    assert_eq!(paragraphs.len(),3);
    assert_eq!(paragraphs[0].lines.len(),3);
}

#[cfg(test)]
pub(super) unsafe fn check_roundtrip() {

    let mut state=AppState::new();
    state.doc=FPDF_CreateNewDocument();
    state.page_count=1;
    let page=Page(FPDFPage_New(state.doc,0,600.,800.));
    text::insert(state.doc,&page,&[("Original title",60.,90.),("First line",60.,160.),("Second line",60.,175.)],14.).unwrap();
    drop(page);
    state.mark_saved().unwrap();
    let original=blocks(state.doc,0,false).unwrap();
    assert_eq!(original.len(),3);
    state.change_block(0,&original[0],Change::Replace("수정한 제목".into())).unwrap();
    let changed=blocks(state.doc,0,false).unwrap();
    assert_eq!(changed[0].text(),"수정한 제목");
    state.editor.paragraphs=true;
    let paragraphs=blocks(state.doc,0,true).unwrap();
    assert_eq!(paragraphs.len(),2);
    assert_eq!(paragraphs[1].text(),"First line\r\nSecond line");
    state.change_block(0,&paragraphs[1],Change::Move((0.12,0.08))).unwrap();
    let moved=blocks(state.doc,0,true).unwrap();
    assert!((moved[1].bounds.left-paragraphs[1].bounds.left-0.12).abs()<1e-5);
    assert!((moved[1].bounds.top-paragraphs[1].bounds.top-0.08).abs()<1e-5);
    state.change_block(0,&moved[1],Change::Replace("새 문단\r\n둘째 줄\r\n추가".into())).unwrap();
    let bytes=annotations::serialize_document(state.doc,None).unwrap();
    let doc=annotations::PdfDocument::from_bytes(&bytes).unwrap();
    let saved=blocks(doc.0,0,false).unwrap();
    assert_eq!(saved.iter().map(Block::text).collect::<Vec<_>>(),["수정한 제목","새 문단","둘째 줄","추가"]);
    state.undo_redo(false);
    assert_eq!(blocks(state.doc,0,true).unwrap()[1].text(),moved[1].text());
    state.undo_redo(false);
    assert!((blocks(state.doc,0,true).unwrap()[1].bounds.top-paragraphs[1].bounds.top).abs()<1e-5);

    // Exercise the same toolbar and pointer handlers as the main window.
    let hwnd=CreateWindowExW(0,to_wstring("STATIC").as_ptr(),null(),WS_OVERLAPPEDWINDOW,
        0,0,1200,850,null_mut(),null_mut(),GetModuleHandleW(null()),null());
    assert!(!hwnd.is_null());
    SetWindowLongPtrW(hwnd,GWLP_USERDATA,&mut state as *mut _ as isize);
    state.read_only=true;
    state.refresh_view(hwnd,true);
    let r=state.toolbar_rects.iter().zip(TOOLBAR_BUTTONS).find(|(_,b)|b.id==IDM_VIEW_TOGGLE_EDIT).unwrap().0;
    let (mid,y)=((r.left+r.right)/2,(r.top+r.bottom)/2);
    let mouse=|msg,x:i32,y:i32|wnd_proc(hwnd,msg,0,(((y as u32)<<16)|(x as u16 as u32)) as LPARAM);
    mouse(WM_LBUTTONDOWN,mid+8,y);
    mouse(WM_MOUSEMOVE,mid-12,y);
    mouse(WM_LBUTTONUP,mid-12,y);
    assert!(!state.read_only && state.block_active());
    state.cache_blocks(0);
    let b=state.editor.pages[&0][0].bounds;
    state.last_draw_y=state.top_bar_offset()+5;
    state.last_draw_x=state.sidebar_offset()+5;
    let point=state.view_pixel(state.p1_rect_in_bmp,(b.left+b.right)/2.,(b.top+b.bottom)/2.);
    let (x,cy)=(point.x+state.last_draw_x,point.y+state.last_draw_y);
    mouse(WM_LBUTTONDOWN,x,cy);
    assert_eq!(state.editor.selected,Some((0,0)));
    mouse(WM_MOUSEMOVE,x+15,cy+12);
    mouse(WM_LBUTTONUP,x+15,cy+12);
    assert!(blocks(state.doc,0,true).unwrap()[0].bounds.left>b.left);
    mouse(WM_LBUTTONDOWN,x+15,cy+12);
    mouse(WM_LBUTTONUP,x+15,cy+12);
    let mut key:MSG=zeroed();
    key.hwnd=state.editor.inline.as_ref().unwrap().hwnd;
    key.message=WM_KEYDOWN;
    key.wParam=VK_ESCAPE as usize;
    SetWindowTextW(key.hwnd,to_wstring("취소할 내용").as_ptr());
    assert!(state.inline_key(hwnd,&key));
    assert_eq!(blocks(state.doc,0,true).unwrap()[0].text(),"수정한 제목");
    state.editor.paragraphs=false;
    state.editor.invalidate();
    mouse(WM_LBUTTONDOWN,x+15,cy+12);
    mouse(WM_LBUTTONUP,x+15,cy+12);
    key.hwnd=state.editor.inline.as_ref().unwrap().hwnd;
    key.wParam=VK_RETURN as usize;
    SetWindowTextW(key.hwnd,to_wstring("수정한 글").as_ptr());
    assert!(state.inline_key(hwnd,&key));
    assert_eq!(blocks(state.doc,0,false).unwrap()[0].text(),"수정한 글");
    mouse(WM_LBUTTONDOWN,mid+25,y);
    mouse(WM_LBUTTONUP,mid+25,y);
    assert!(state.read_only && !state.block_active());
    wm::DestroyWindow(hwnd);
}

struct InlineEdit {
    hwnd: HWND,
    font: Handle,
    page: i32,
    block: Block,
}

impl Drop for InlineEdit {
    fn drop(&mut self) {
        unsafe {
            wm::DestroyWindow(self.hwnd);
            DeleteObject(self.font);
        }
    }
}

impl AppState {
    pub(super) unsafe fn begin_inline(&mut self, owner: HWND, click: Option<(i32,i32)>) -> bool {
        use windows_sys::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL, EM_CHARFROMPOS};
        use windows_sys::Win32::Graphics::Gdi::CreateFontW;
        if !self.block_active() || self.editor.inline.is_some() { return false; }
        let Some((page,i)) = self.editor.selected else { return false };
        let Some(block) = self.editor.pages.get(&page).and_then(|v|v.get(i)) else { return false };
        let Some((_,area)) = self.visible_pages().into_iter().find(|(p,_)| *p==page) else { return false };
        let b = block.bounds;
        let p = self.view_pixel(area,b.left,b.top);
        let q = self.view_pixel(area,b.right,b.bottom);
        let mut client: RECT = zeroed();
        GetClientRect(owner,&mut client);
        let left = (self.last_draw_x+p.x.min(q.x)-2).max(self.sidebar_offset());
        let top = (self.last_draw_y+p.y.min(q.y)-2).max(self.top_bar_offset());
        let right = (self.last_draw_x+p.x.max(q.x)+3).min(client.right);
        let bottom = (self.last_draw_y+p.y.max(q.y)+3).min(client.bottom-self.bottom_bar_offset());
        if right <= left || bottom <= top { return false; }
        let scale = if self.rotation%2==0 {area.bottom-area.top} else {area.right-area.left};
        let mut heights:Vec<_> = block.lines.iter().map(|l|(l.bounds.height()*scale as f64).round() as i32).collect();
        heights.sort_unstable();
        let font_height = heights[heights.len()/2].clamp(8,240);
        let font = CreateFontW(-font_height,0,0,0,400,0,0,0,1,0,0,4,0,to_wstring("맑은 고딕").as_ptr());
        let mut style = wm::WS_CHILD | wm::WS_BORDER | wm::ES_AUTOHSCROLL as u32;
        if self.editor.paragraphs {
            style |= (wm::ES_MULTILINE | wm::ES_AUTOVSCROLL | wm::ES_WANTRETURN) as u32;
        }
        let width = (right-left).max(28).min(client.right-left);
        let height = (bottom-top).max(font_height*3/2+4).min(client.bottom-self.bottom_bar_offset()-top);
        let edit = CreateWindowExW(0,to_wstring("EDIT").as_ptr(),null(),style,left,top,width,height,
            owner,null_mut(),GetModuleHandleW(null()),null());
        if edit.is_null() { DeleteObject(font); return false; }
        wm::SendMessageW(edit,wm::WM_SETFONT,font as WPARAM,0);
        wm::SendMessageW(edit,EM_SETLIMITTEXT,0,0);
        let original = block.text();
        if SetWindowTextW(edit,to_wstring(&original).as_ptr()) == 0 {
            wm::DestroyWindow(edit);
            DeleteObject(font);
            return false;
        }
        self.editor.inline = Some(InlineEdit { hwnd:edit,font,page,block:block.clone() });
        ShowWindow(edit,SW_SHOW);
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(edit);
        if let Some((x,y))=click {
            let point = (((y-top) as u32)<<16) | (x-left) as u16 as u32;
            let caret = wm::SendMessageW(edit,EM_CHARFROMPOS,0,point as LPARAM) & 0xffff;
            wm::SendMessageW(edit,EM_SETSEL,caret as usize,caret);
        } else {
            wm::SendMessageW(edit,EM_SETSEL,0,-1);
        }
        self.status_msg=Some(if self.editor.paragraphs {
            "단락 편집 · Enter 줄바꿈 · Ctrl+Enter 적용 · Esc 취소"
        } else { "선 편집 · Enter 적용 · Esc 취소" }.into());
        InvalidateRect(owner,null(),0);
        true
    }

    pub(super) unsafe fn finish_inline(&mut self, owner: HWND, apply: bool) -> bool {
        use windows_sys::Win32::UI::Input::Ime::{ImmGetContext,ImmReleaseContext,ImmNotifyIME,NI_COMPOSITIONSTR,CPS_COMPLETE};
        let Some(edit) = self.editor.inline.take() else { return true };
        let mut changed = false;
        if apply {
            let ime = ImmGetContext(edit.hwnd);
            if !ime.is_null() {
                ImmNotifyIME(ime,NI_COMPOSITIONSTR,CPS_COMPLETE,0);
                ImmReleaseContext(edit.hwnd,ime);
            }
            let mut buf = vec![0;wm::GetWindowTextLengthW(edit.hwnd) as usize+1];
            let n = wm::GetWindowTextW(edit.hwnd,buf.as_mut_ptr(),buf.len() as i32);
            let value = String::from_utf16_lossy(&buf[..n as usize]);
            if value != edit.block.text() {
                let result = if !self.editor.paragraphs && value.contains(['\r','\n']) {
                    Err("선 모드에는 한 줄만 입력할 수 있습니다".into())
                } else {
                    self.change_block(edit.page,&edit.block,Change::Replace(value))
                };
                if let Err(message) = result {
                    self.status_msg=Some(message);
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(edit.hwnd);
                    self.editor.inline=Some(edit);
                    update_window_title(owner,self);
                    InvalidateRect(owner,null(),0);
                    return false;
                }
                changed = true;
            }
        }
        drop(edit);
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(owner);
        self.status_msg=Some(if changed {"텍스트 변경 완료"} else {"편집 모드"}.into());
        self.refresh_view(owner,changed);
        true
    }

    pub(super) unsafe fn inline_key(&mut self, owner:HWND, msg:&MSG) -> bool {
        use windows_sys::Win32::UI::Controls::EM_SETSEL;
        let Some(edit)=self.editor.inline.as_ref() else {return false};
        if msg.hwnd!=edit.hwnd || msg.message!=WM_KEYDOWN {return false;}
        let ctrl = GetKeyState(VK_CONTROL as i32)<0;
        match msg.wParam as u16 {
            VK_ESCAPE => { self.finish_inline(owner,false); }
            VK_RETURN if ctrl || !self.editor.paragraphs => { self.finish_inline(owner,true); }
            0x41 if ctrl => { wm::SendMessageW(edit.hwnd,EM_SETSEL,0,-1); }
            0x53 if ctrl => {
                if self.finish_inline(owner,true) { handle_menu_command(owner,IDM_FILE_SAVE,self); }
            }
            _ => return false,
        }
        true
    }
}

pub(super) unsafe fn unit_menu(hwnd: HWND, state: &mut AppState) {
    let Some((r,_)) = state.toolbar_rects.iter().zip(TOOLBAR_BUTTONS).find(|(_,b)|b.id==IDM_EDIT_UNIT) else {return};
    let mut pt=POINT {x:r.left,y:r.bottom};
    windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd,&mut pt);
    let menu=CreatePopupMenu();
    for (id,name,selected) in [(1,"선 모드",!state.editor.paragraphs),(2,"단락 모드",state.editor.paragraphs)] {
        AppendMenuW(menu,MF_STRING | if selected {wm::MF_CHECKED} else {0},id,to_wstring(name).as_ptr());
    }
    let id=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY,pt.x,pt.y,0,hwnd,null());
    wm::DestroyMenu(menu);
    if id==1 || id==2 {
        state.editor.paragraphs=id==2;
        state.active_tool=ActiveTool::EditText;
        state.input_mode=InputMode::Normal;
        state.text_selection=None;
        state.editor.invalidate();
        state.refresh_view(hwnd,false);
    }
}

pub(super) unsafe fn draw_switch(dc:Handle, rect:&RECT, dpi:u32, state:&AppState) {
    use windows_sys::Win32::Graphics::Gdi::{Ellipse,RoundRect,NULL_PEN};
    let mid=(rect.left+rect.right)/2;
    let y=(rect.top+rect.bottom)/2;
    let half=toolbar_scale(10,dpi);
    let radius=toolbar_scale(6,dpi);
    let pos=state.editor.switch_drag.map(|(_,x)|x.clamp(mid-half,mid+half))
        .unwrap_or(if state.read_only {mid+half} else {mid-half});
    let enabled=!state.doc.is_null();
    let old_pen=SelectObject(dc,GetStockObject(NULL_PEN));
    let track=CreateSolidBrush(state.theme.color(0x00c6c6c6,0x00646464));
    let old_brush=SelectObject(dc,track);
    let h=toolbar_scale(3,dpi);
    RoundRect(dc,mid-half-radius,y-h,mid+half+radius,y+h+1,h*2,h*2);
    let thumb=CreateSolidBrush(if enabled {state.theme.color(0x004545db,0x007575ff)} else {0x00909090});
    SelectObject(dc,thumb);
    Ellipse(dc,pos-radius,y-radius,pos+radius+1,y+radius+1);
    SelectObject(dc,old_brush); SelectObject(dc,old_pen);
    DeleteObject(track); DeleteObject(thumb);
    for (reading,label) in [(false,"편집"),(true,"읽기")] {
        let label:Vec<_>=label.encode_utf16().collect();
        let mut size:SIZE=zeroed();
        GetTextExtentPoint32W(dc,label.as_ptr(),label.len() as i32,&mut size);
        let x=if reading {mid+half+radius+toolbar_scale(5,dpi)} else {mid-half-radius-toolbar_scale(5,dpi)-size.cx};
        SetTextColor(dc,if enabled && reading==(pos>=mid) {state.theme.color(0x00222222,0x00ffffff)}
            else {state.theme.color(0x00707070,0x00aaaaaa)});
        TextOutW(dc,x,y-size.cy/2,label.as_ptr(),label.len() as i32);
    }
}

unsafe fn replace(doc:Handle,page:&Page,block:&Block,value:&str) -> Result<(),String> {
    let lines:Vec<String> = value.lines().map(str::to_owned).collect();
    let mut fallback = None;
    // Capture handles before insertions or removals shift page object indices.
    let originals:Vec<Vec<_>> = block.lines.iter().map(|l| l.runs.iter()
        .map(|r|FPDFPage_GetObject(page.0,r.index)).collect()).collect();
    let last = block.lines.len()-1;
    let last_line = &block.lines[last];
    let advance = if last > 0 { last_line.bounds.top-block.lines[last-1].bounds.top }
        else { last_line.bounds.height()*1.35 };
    // Reverse order also permits extra lines to reuse the final line's style.
    for i in (0..block.lines.len().max(lines.len())).rev() {
        let source = i.min(last);
        let line = &block.lines[source];
        if lines.get(i) == Some(&line.text) && i <= last { continue; }
        if let Some(text) = lines.get(i).filter(|s| !s.is_empty()) {
            let original = originals[source][0];
            let mut matrix:bake::Matrix = zeroed();
            let mut size = 0.;
            if FPDFPageObj_GetMatrix(original,&mut matrix)==0 || FPDFTextObj_GetFontSize(original,&mut size)==0 {
                return Err("원문 글꼴 정보를 읽을 수 없습니다".into());
            }
            let obj = text::replacement(doc,text,size,original,&line.runs[0].text,&mut fallback,&lines)?;
            let (mut r,mut g,mut b,mut a)=(0,0,0,255);
            FPDFPageObj_GetFillColor(original,&mut r,&mut g,&mut b,&mut a);
            FPDFPageObj_SetFillColor(obj,r,g,b,a);
            let (ox,oy)=page.to_page(0.,0.);
            let (dx,dy)=page.to_page(0.,advance*(i-source) as f64);
            FPDFPageObj_Transform(obj,matrix.a.into(),matrix.b.into(),matrix.c.into(),matrix.d.into(),
                f64::from(matrix.e)+dx-ox,f64::from(matrix.f)+dy-oy);
            let position = (0..FPDFPage_CountObjects(page.0)).find(|&n| FPDFPage_GetObject(page.0,n)==original);
            if !position.is_some_and(|n| FPDFPage_InsertObjectAtIndex(page.0,obj,n as usize + usize::from(i>last))!=0) {
                FPDFPageObj_Destroy(obj);
                return Err("수정한 텍스트를 배치할 수 없습니다".into());
            }
        }
        if i <= last {
            for &obj in &originals[i] {
                if FPDFPage_RemoveObject(page.0,obj)==0 { return Err("원문을 교체할 수 없습니다".into()); }
                FPDFPageObj_Destroy(obj);
            }
        }
    }
    Ok(())
}
