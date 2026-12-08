//! Editable lines and paragraphs are rebuilt from the native text objects of a visible page.
use super::*;
use bake::Page;
use std::collections::{BTreeSet,HashSet};

mod session;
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
    fn FPDFTextObj_GetFont(object: Handle) -> Handle;
    fn FPDFTextObj_GetTextRenderMode(text: Handle) -> i32;
    fn FPDFTextObj_SetTextRenderMode(text: Handle, mode: i32) -> i32;
    fn FPDFPageObj_GetStrokeWidth(object: Handle, width: *mut f32) -> i32;
    fn FPDFPageObj_SetStrokeWidth(object: Handle, width: f32) -> i32;
    fn FPDFPageObj_GetStrokeColor(object: Handle, r: *mut u32, g: *mut u32, b: *mut u32, a: *mut u32) -> i32;
    fn FPDFPageObj_SetStrokeColor(object: Handle, r: u32, g: u32, b: u32, a: u32) -> i32;
    fn FPDFPageObj_CreateTextObj(doc: Handle, font: Handle, size: f32) -> Handle;
    fn FPDF_GetSecurityHandlerRevision(doc: Handle) -> i32;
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

/// One text object and the copies drawn with it (`layers`): the same glyphs a little offset
/// or in another colour, such as the shadow and outline effects of HWP, whose characters
/// PDFium credits to the first copy only.
#[derive(Clone, PartialEq)]
struct Run { index: i32, bounds: Bounds, text: String, layers: Vec<i32> }
impl Run {
    /// Page object indices of every copy, in drawing order.
    fn stack(&self) -> Vec<i32> {
        let mut all:Vec<i32> = self.layers.iter().copied().chain([self.index]).collect();
        all.sort_unstable();
        all
    }
}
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
    // Objects without text of their own, for `attach_layers`.
    let mut blanks = Vec::new();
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
        let text = if buf.len() >= 2 && FPDFTextObj_GetText(obj, tp, buf.as_mut_ptr(), bytes) == bytes {
            String::from_utf16_lossy(&buf[..buf.len()-1])
        } else { String::new() };
        let run = Run { index:i, bounds:Bounds {left,top,right,bottom}, text, layers:Vec::new() };
        if run.text.trim().is_empty() { blanks.push(run); } else { runs.push(run); }
    }
    FPDFText_ClosePage(tp);
    let shapes:HashMap<i32,Shape> = runs.iter().chain(&blanks).map(|r| (r.index,Shape::of(FPDFPage_GetObject(page.0,r.index)))).collect();
    let rest = attach_layers(&mut runs, blanks, &|i| shapes[&i]);
    runs.extend(rest.into_iter().filter(|r| !r.text.is_empty()));
    Ok(group(runs, h/w, paragraphs, &rules))
}

/// What decides whether two text objects draw the same glyphs: font, size, the linear part
/// of the matrix, where they start (page units) and their size on the page.
#[derive(Clone, Copy)]
struct Shape { font: usize, size: f32, linear: [f32;4], origin: (f32,f32), extent: (f32,f32) }
impl Shape {
    unsafe fn of(obj:Handle) -> Self {
        let mut m:bake::Matrix = zeroed();
        let mut size = 0.;
        FPDFPageObj_GetMatrix(obj,&mut m);
        FPDFTextObj_GetFontSize(obj,&mut size);
        let (mut l,mut b,mut r,mut t) = (0.,0.,0.,0.);
        FPDFPageObj_GetBounds(obj,&mut l,&mut b,&mut r,&mut t);
        Self { font:FPDFTextObj_GetFont(obj) as usize, size, linear:[m.a,m.b,m.c,m.d], origin:(m.e,m.f), extent:(r-l,t-b) }
    }
    /// Draws the glyphs of `other` at most a fifth of an em away.
    fn copy_of(&self,other:&Shape) -> Option<f32> {
        let em = self.size*self.linear[0].hypot(self.linear[1]).max(self.linear[2].hypot(self.linear[3]));
        let close = |a:f32,b:f32,tolerance:f32| (a-b).abs() <= tolerance;
        let distance = (self.origin.0-other.origin.0).hypot(self.origin.1-other.origin.1);
        (self.font==other.font && close(self.size,other.size,1e-3)
            && self.linear.iter().zip(&other.linear).all(|(&a,&b)| close(a,b,1e-4))
            && close(self.extent.0,other.extent.0,0.02*other.extent.0.max(1.))
            && close(self.extent.1,other.extent.1,0.02*other.extent.1.max(1.))
            && em > 0. && distance <= 0.2*em).then_some(distance)
    }
}

/// Makes each object in `blanks` that repeats the glyphs of a run a layer of the nearest such
/// run, and returns the others.
fn attach_layers(runs:&mut [Run], blanks:Vec<Run>, shape:&dyn Fn(i32)->Shape) -> Vec<Run> {
    let mut rest = Vec::new();
    for blank in blanks {
        let own = shape(blank.index);
        let nearest = runs.iter().enumerate()
            .filter_map(|(k,r)| own.copy_of(&shape(r.index)).map(|d| (k,d)))
            .min_by(|a,b| a.1.total_cmp(&b.1));
        match nearest {
            Some((k,_)) => runs[k].layers.push(blank.index),
            None => rest.push(blank),
        }
    }
    rest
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
    session: Option<session::Session>,
    pub paragraphs: bool,
    pages: HashMap<i32, Vec<Block>>,
    selected: Option<(i32, usize)>,
    drag: Option<(i32, i32)>,
    delta: (f64,f64),
    pub switch_drag: Option<(i32,i32)>,
}

impl Editor {
    pub fn invalidate(&mut self) { self.pages.clear(); self.selected = None; self.cancel_drag(); }
    pub fn cancel_drag(&mut self) {
        self.drag = None;
        self.delta = (0.,0.);
        if let Some(s) = self.session.as_mut() { s.stop_drag(); }
    }
}

impl AppState {
    fn block_active(&self) -> bool {
        !self.read_only && self.active_tool == ActiveTool::EditText && self.input_mode == InputMode::Normal
    }

    unsafe fn cache_blocks(&mut self, page: i32) {
        self.editor.pages.entry(page).or_insert_with(|| blocks(self.doc,page,self.editor.paragraphs).unwrap_or_default());
    }

    pub(super) unsafe fn draw_blocks(&mut self, dc: Handle) {
        if self.editor.editing() { self.draw_session(dc); return; }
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
            Change::Replace(value,(dx,dy)) => (value.clone(),block.bounds.left+dx,block.bounds.top+dy),
        };
        let result=self.change_block(p,&block,change);
        let applied=result.is_ok();
        self.status_msg = Some(match result {
            Ok(()) => "텍스트 변경 완료".into(), Err(e) => e,
        });
        self.refresh_view(hwnd,true);
        if applied && !target_text.is_empty() { self.reselect(p,&target_text,target_x,target_y); }
    }

    /// Selects the block showing `text` nearest to where it was put.
    unsafe fn reselect(&mut self,p:i32,text:&str,x:f64,y:f64) {
        self.cache_blocks(p);
        self.editor.selected=self.editor.pages[&p].iter().enumerate()
            .filter(|(_,b)| b.text()==text)
            .min_by(|(_,a),(_,b)| {
                let distance=|r:Bounds|(r.left-x).hypot(r.top-y);
                distance(a.bounds).total_cmp(&distance(b.bounds))
            }).map(|(i,_)|(p,i));
    }

    // Work on a detached PDF so a missing font or a failed page operation leaves the original intact.
    unsafe fn change_block(&mut self, p:i32, block:&Block, change:Change) -> Result<(),String> {
        if self.read_only { return Err("읽기 모드입니다".into()); }
        let bytes = annotations::serialize_document(self.doc,None)?;
        let copy = annotations::PdfDocument::from_bytes_with(&bytes,self.password.as_deref())?;
        let current = blocks(copy.0,p,self.editor.paragraphs)?;
        if !current.iter().any(|other| same(other,block)) { return Err("페이지가 바뀌었습니다. 글을 다시 선택하세요".into()); }
        // lopdf cannot write an encrypted document back with its encryption, so those
        // still let PDFium regenerate the page.
        let legacy = FPDF_GetSecurityHandlerRevision(copy.0) >= 0;
        let page = Page::load(copy.0,p)?;
        let ordinals = text_ordinals(&page);
        let ordinal = |index:i32| ordinals.get(&index).copied().ok_or_else(|| "페이지가 바뀌었습니다. 글을 다시 선택하세요".to_string());
        let mut plan = content::Plan::default();
        let mut written = Vec::new();
        let (value,(dx,dy)) = match change {
            Change::Move(delta) => (None,delta),
            Change::Replace(value,delta) => (Some(value),delta),
        };
        // Lines that keep their text move with their original objects.
        if (dx,dy) != (0.,0.) {
            let (x,y) = page.to_page(0.,0.);
            let (x2,y2) = page.to_page(dx,dy);
            let kept:Vec<&str> = value.as_deref().map_or_else(|| block.lines.iter().map(|l| l.text.as_str()).collect(),|v| v.lines().collect());
            for line in block.lines.iter().enumerate().filter(|&(i,l)| kept.get(i)==Some(&l.text.as_str())).map(|(_,l)| l) {
                for index in line.runs.iter().flat_map(Run::stack) {
                    if legacy {
                        FPDFPageObj_Transform(FPDFPage_GetObject(page.0,index),1.,0.,0.,1.,x2-x,y2-y);
                    } else {
                        plan.shift.insert(ordinal(index)?,(x2-x,y2-y));
                    }
                }
            }
        }
        match value {
            None => { if legacy { page.finish()?; } }
            Some(value) => {
                let ctms = if legacy { Vec::new() } else { content::text_ctms(&bytes,p)? };
                let (removed,text) = replace(copy.0,&page,p,block,&value,&ctms,&ordinal,legacy,(dx,dy))?;
                written = text;
                for index in removed { plan.remove.insert(ordinal(index)?); }
                // Only new objects are dirty, so PDFium appends a content stream and leaves the original alone.
                page.finish()?;
            }
        }
        let staged = object_texts(&page);
        drop(page);
        let (bytes, copy) = if legacy { (bytes,copy) } else {
            plan.text_count = staged.len();
            let staged_bytes = annotations::serialize_document(copy.0,None)?;
            let rewritten = content::apply(&staged_bytes,p,&plan)?;
            drop(copy);
            let result = annotations::PdfDocument::from_bytes(&rewritten)?;
            verify(result.0,p,&staged,ordinals.len(),&written,&plan)?;
            (rewritten,result)
        };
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

/// The same text objects at the same place.
fn same(a:&Block,b:&Block) -> bool {
    let (x,y) = (a.bounds,b.bounds);
    (x.left-y.left).abs().max((x.top-y.top).abs()).max((x.right-y.right).abs()).max((x.bottom-y.bottom).abs()) < 1e-5
        && a.lines.iter().flat_map(|l|&l.runs).map(|r|(r.index,&r.text))
            .eq(b.lines.iter().flat_map(|l|&l.runs).map(|r|(r.index,&r.text)))
}

enum Change { Move((f64,f64)), Replace(String,(f64,f64)) }

#[test]
fn mixed_fonts_form_whole_rows_and_respect_table_rules() {
    let run = |index,left,top,right,bottom,text:&str| Run {
        index, bounds:Bounds {left,top,right,bottom}, text:text.into(), layers:Vec::new()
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

/// Editing one text must not regenerate the rest of the page: PDFium's rewrite would
/// flatten the scale of the stroked ("bold") text below and thicken its outline.
#[cfg(test)]
pub(super) unsafe fn check_original_stream_kept() {
    let content = b"q 0.1 0 0 0.1 0 0 cm BT /F1 200 Tf 2 Tr 5 w 1 0 0 1 600 7000 Tm (Bold) Tj ET Q
        BT /F1 14 Tf 1 0 0 1 60 600 Tm (Edit me) Tj ET
";
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 600 800]/Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>".into(),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".into(),
        format!("<</Length {}>>
stream
{}endstream", content.len(), String::from_utf8_lossy(content)),
    ];
    let mut pdf = b"%PDF-1.4
".to_vec();
    let mut offsets = Vec::new();
    for (i,body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend(format!("{} 0 obj
{body}
endobj
",i+1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend(format!("xref
0 {}
0000000000 65535 f 
",objects.len()+1).as_bytes());
    for offset in offsets { pdf.extend(format!("{offset:010} 00000 n 
").as_bytes()); }
    pdf.extend(format!("trailer
<</Root 1 0 R/Size {}>>
startxref
{xref}
%%EOF
",objects.len()+1).as_bytes());

    let mut state = AppState::new();
    let doc = annotations::PdfDocument::from_bytes(&pdf).unwrap();
    state.doc = doc.0;
    std::mem::forget(doc);
    state.pdf_bytes = pdf;
    state.page_count = 1;
    state.mark_saved().unwrap();
    let block = blocks(state.doc,0,false).unwrap().into_iter().find(|b| b.text()=="Edit me").unwrap();
    state.change_block(0,&block,Change::Replace("Edited".into(),(0.,0.))).unwrap();
    let block = blocks(state.doc,0,false).unwrap().into_iter().find(|b| b.text()=="Edited").unwrap();
    state.change_block(0,&block,Change::Move((0.05,0.05))).unwrap();
    let saved = annotations::serialize_document(state.doc,None).unwrap();
    let ctms = content::text_ctms(&saved,0).unwrap();
    assert_eq!(ctms.len(),2);
    assert_eq!(ctms[0],[0.1,0.,0.,0.1,0.,0.]);
    let texts:Vec<_> = blocks(state.doc,0,false).unwrap().iter().map(Block::text).collect();
    assert!(texts.contains(&"Bold".to_string()) && texts.contains(&"Edited".to_string()));
    FPDF_CloseDocument(state.doc);
    state.doc = null_mut();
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
    state.change_block(0,&original[0],Change::Replace("수정한 제목".into(),(0.,0.))).unwrap();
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
    state.change_block(0,&moved[1],Change::Replace("새 문단\r\n둘째 줄\r\n추가".into(),(0.,0.))).unwrap();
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
    // The click opened the text where it is drawn, with the caret where it was clicked.
    assert!(state.editor.editing());
    let send=|msg,w:usize|{ wnd_proc(hwnd,msg,w,0); };
    for c in "취소".encode_utf16() { send(WM_CHAR,c as usize); }
    let typed=state.editor.session_mut().unwrap().text();
    assert!(typed.contains("취소") && typed.starts_with("수정"),"{typed}");
    // The preview draws the typed text on the page before anything is applied.
    assert!(state.editor.preview_page(0).is_some());
    assert_eq!(blocks(state.doc,0,true).unwrap()[0].text(),"수정한 제목");
    send(WM_KEYDOWN,VK_ESCAPE as usize);
    assert!(!state.editor.editing());
    assert_eq!(blocks(state.doc,0,true).unwrap()[0].text(),"수정한 제목");
    state.editor.paragraphs=false;
    state.editor.invalidate();
    let before=blocks(state.doc,0,false).unwrap()[0].bounds;
    mouse(WM_LBUTTONDOWN,x+15,cy+12);
    mouse(WM_LBUTTONUP,x+15,cy+12);
    state.editor.session_mut().unwrap().select_all();
    for c in "수정한 글".encode_utf16() { send(WM_CHAR,c as usize); }
    // Latin letters, digits and space arrive as a key press then a character.
    for c in "X a1".chars() {
        send(WM_KEYDOWN,c.to_ascii_uppercase() as usize);
        assert!(state.editor.editing(),"{c} ended the edit");
        send(WM_CHAR,c as usize);
    }
    assert_eq!(state.editor.session_mut().unwrap().text(),"수정한 글X a1");
    for _ in 0..4 { send(WM_KEYDOWN,VK_BACK as usize); }
    assert_eq!(state.editor.session_mut().unwrap().text(),"수정한 글");
    // Drag the move handle above the box, then apply text and move together.
    let (_,handle)=state.session_frame().unwrap();
    let (hx,hy)=((handle.left+handle.right)/2,(handle.top+handle.bottom)/2);
    assert_eq!(state.session_zone(hx,hy),Some(session::Zone::Move));
    mouse(WM_LBUTTONDOWN,hx,hy);
    mouse(WM_MOUSEMOVE,hx+30,hy+20);
    mouse(WM_LBUTTONUP,hx+30,hy+20);
    assert!(state.editor.editing());
    send(WM_KEYDOWN,VK_RETURN as usize);
    assert!(!state.editor.editing());
    let after=blocks(state.doc,0,false).unwrap();
    assert_eq!(after[0].text(),"수정한 글");
    assert!(after[0].bounds.left>before.left && after[0].bounds.top>before.top);
    mouse(WM_LBUTTONDOWN,mid+25,y);
    mouse(WM_LBUTTONUP,mid+25,y);
    assert!(state.read_only && !state.block_active());
    wm::DestroyWindow(hwnd);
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

/// Page object index to text object ordinal, for every text object of the page.
unsafe fn text_ordinals(page:&Page) -> HashMap<i32,usize> {
    (0..FPDFPage_CountObjects(page.0)).filter(|&i| FPDFPageObj_GetType(FPDFPage_GetObject(page.0,i))==1)
        .enumerate().map(|(n,i)| (i,n)).collect()
}

/// Text and bounds of every text object, in page order.
unsafe fn object_texts(page:&Page) -> Vec<(String,[f32;4])> {
    let tp = FPDFText_LoadPage(page.0);
    let mut out = Vec::new();
    for i in 0..FPDFPage_CountObjects(page.0) {
        let obj = FPDFPage_GetObject(page.0,i);
        if FPDFPageObj_GetType(obj)!=1 { continue; }
        let mut text = String::new();
        if !tp.is_null() {
            let bytes = FPDFTextObj_GetText(obj,tp,null_mut(),0);
            let mut buf = vec![0u16;(bytes/2) as usize];
            if buf.len()>1 && FPDFTextObj_GetText(obj,tp,buf.as_mut_ptr(),bytes)==bytes {
                text = String::from_utf16_lossy(&buf[..buf.len()-1]);
            }
        }
        let mut r = [0f32;4];
        FPDFPageObj_GetBounds(obj,&mut r[0],&mut r[1],&mut r[2],&mut r[3]);
        out.push((text,r));
    }
    if !tp.is_null() { FPDFText_ClosePage(tp); }
    out
}

/// Confirms the rewritten page holds exactly the planned text, so a misread content
/// stream is reported instead of saved.
unsafe fn verify(doc:Handle,p:i32,staged:&[(String,[f32;4])],originals:usize,added:&[(String,bool)],plan:&content::Plan) -> Result<(),String> {
    let page = Page::load(doc,p)?;
    let actual = object_texts(&page);
    // PDFium cannot extract the text of objects it has not written yet, so new objects are
    // checked by position (a lost glyph collapses its bounds) and by their text together.
    let expected:Vec<_> = staged.iter().enumerate().filter(|(n,_)| !plan.remove.contains(n)).map(|(n,(text,r))| {
        let (dx,dy) = plan.shift.get(&n).map_or((0.,0.),|&(x,y)|(x as f32,y as f32));
        (n<originals,text,[r[0]+dx,r[1]+dy,r[2]+dx,r[3]+dy])
    }).collect();
    let squeeze = |s:&str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let new:Vec<&str> = actual.iter().zip(&expected).filter(|(_,e)| !e.0).map(|((t,_),_)| t.as_str()).collect();
    // The first copy of the text reads as the new text. PDFium credits repeated glyphs to the
    // first copy, so the other copies (shadows, outlines) may read as part of their text or none.
    let read = |base:bool| -> (String,String) {
        let pick = |list:Vec<&str>| squeeze(&list.concat());
        (pick(new.iter().zip(added).filter(|(_,a)| a.1==base).map(|(t,_)| *t).collect()),
         pick(added.iter().filter(|a| a.1==base).map(|a| a.0.as_str()).collect()))
    };
    let (main,wanted) = read(true);
    let (copies,drawn) = read(false);
    let mut rest = drawn.chars();
    let same = actual.len()==expected.len() && new.len()==added.len() && main==wanted
        && copies.chars().all(|c| rest.any(|d| d==c))
        && actual.iter().zip(&expected).all(|((t,a),(original,u,b))|
            (!original || t==*u) && a.iter().zip(b).all(|(x,y)| (x-y).abs()<0.5));
    if same { Ok(()) } else { Err("원본을 손상하지 않고 수정할 수 없어 취소했습니다".into()) }
}

/// Characters each font of the document has drawn somewhere. An embedded subset holds
/// those glyphs, so new text made only of them can keep the original font.
/// The returned pages keep the fonts alive, since a font's address is its key.
unsafe fn font_chars(doc:Handle,page:&Page,p:i32) -> (HashMap<usize,std::collections::HashSet<char>>,Vec<Page>) {
    let mut chars:HashMap<usize,std::collections::HashSet<char>> = HashMap::new();
    let mut pages = Vec::new();
    // Nearby pages bound the time for long documents.
    for i in (p-60).max(0)..(p+60).min(FPDF_GetPageCount(doc)) {
        let handle = if i==p { page.0 } else {
            match Page::load(doc,i) { Ok(other) => { pages.push(other); pages.last().unwrap().0 } Err(_) => continue }
        };
        let tp = FPDFText_LoadPage(handle);
        if tp.is_null() { continue; }
        for k in 0..FPDFPage_CountObjects(handle) {
            let obj = FPDFPage_GetObject(handle,k);
            if FPDFPageObj_GetType(obj)!=1 { continue; }
            let bytes = FPDFTextObj_GetText(obj,tp,null_mut(),0);
            let mut buf = vec![0u16;(bytes/2) as usize];
            if buf.len()<2 || FPDFTextObj_GetText(obj,tp,buf.as_mut_ptr(),bytes)!=bytes { continue; }
            chars.entry(FPDFTextObj_GetFont(obj) as usize).or_default()
                .extend(char::decode_utf16(buf[..buf.len()-1].iter().copied()).flatten());
        }
        FPDFText_ClosePage(tp);
    }
    (chars,pages)
}

/// Fonts that may draw new text: the document's own, with the characters each has
/// drawn, and fonts added for characters none of them has.
struct Fonts {
    known: HashMap<usize,HashSet<char>>,
    added: Vec<(text::PdfFont,HashSet<char>)>,
    /// Installed faces a preview loaded whole, with their index in `added`.
    full: Vec<(String,i32,usize)>,
    preview: bool,
    _pages: Vec<Page>,
}

impl Fonts {
    unsafe fn new(doc:Handle,page:&Page,p:i32,preview:bool) -> Self {
        let (known,_pages) = font_chars(doc,page,p);
        Self { known, added:Vec::new(), full:Vec::new(), preview, _pages }
    }

    fn has(&self,font:Handle,c:char) -> bool {
        self.known.get(&(font as usize)).is_some_and(|set| set.contains(&c))
            || self.added.iter().any(|(f,set)| f.0==font && set.contains(&c))
    }

    /// Adds fonts for `missing`: the installed copy of `base` first, then a general fallback.
    /// A preview loads the installed face whole once instead of a subset per keystroke.
    unsafe fn add(&mut self,doc:Handle,base:Handle,mut missing:BTreeSet<char>) -> Result<(),String> {
        missing.retain(|c| !self.added.iter().any(|(_,set)| set.contains(c)));
        if missing.is_empty() { return Ok(()); }
        if let Some((face,weight)) = text::installed_face(base) {
            let wanted:Vec<char> = missing.iter().copied().collect();
            if self.preview {
                let covered = text::coverage(&face,weight,&wanted);
                let slot = if covered.is_empty() { None }
                    else if let Some(&(..,i)) = self.full.iter().find(|(f,w,_)| *f==face && *w==weight) { Some(i) }
                    else {
                        text::load_full(doc,&face,weight).map(|font| {
                            self.added.push((font,HashSet::from([' '])));
                            self.full.push((face.clone(),weight,self.added.len()-1));
                            self.added.len()-1
                        })
                    };
                if let Some(i) = slot {
                    self.added[i].1.extend(covered.iter().copied());
                    missing.retain(|c| !covered.contains(c));
                }
            } else if let Some((font,covered)) = text::load_face(doc,&face,weight,&wanted) {
                missing.retain(|c| !covered.contains(c));
                self.added.push((font,covered.into_iter().collect()));
            }
        }
        if !missing.is_empty() {
            let rest:String = missing.iter().collect();
            let font = text::embed_font(doc,&[rest.clone()],true)?;
            self.added.push((font,rest.chars().chain([' ']).collect()));
        }
        Ok(())
    }
}

/// Where the characters of one line of an edited block are, in displayed page units.
#[derive(Clone, Default, Debug)]
struct Caret { top:f64, bottom:f64, start:f64, xs:Vec<(f64,f64)> }

impl Caret {
    /// Position of the boundary before character `k`.
    fn x(&self,k:usize) -> f64 {
        match self.xs.len() {
            0 => self.start,
            n if k>=n => self.xs[n-1].1,
            _ => self.xs[k].0,
        }
    }
    fn right(&self) -> f64 { self.x(self.xs.len()) }
    /// Boundary nearest to `x`.
    fn hit(&self,x:f64) -> usize {
        (0..=self.xs.len()).min_by(|&a,&b| (self.x(a)-x).abs().total_cmp(&(self.x(b)-x).abs())).unwrap_or(0)
    }
}

/// Text objects of each line of `block` on `page`.
unsafe fn line_objects(page:&Page,block:&Block) -> Vec<Vec<Handle>> {
    block.lines.iter().map(|l| l.runs.iter().map(|r| FPDFPage_GetObject(page.0,r.index)).collect()).collect()
}

/// The copies drawn with the text objects of each line of `block` (see `Run`).
unsafe fn line_layers(page:&Page,block:&Block) -> Vec<Vec<Handle>> {
    block.lines.iter().map(|l| l.runs.iter().flat_map(|r| &r.layers).map(|&i| FPDFPage_GetObject(page.0,i)).collect()).collect()
}

/// Every copy of the first text object of each line of `block`, in drawing order. New text
/// is drawn once for each, with its offset and colours.
unsafe fn line_stacks(page:&Page,block:&Block) -> Vec<Vec<Handle>> {
    block.lines.iter().map(|l| l.runs[0].stack().into_iter().map(|i| FPDFPage_GetObject(page.0,i)).collect()).collect()
}

/// Draws the lines of `lines` that differ from `block`, `offset` (displayed units) away from
/// where the line they replace was. Each character keeps the font of its line when that
/// font's embedded subset has the glyph; otherwise the installed copy of that font, and
/// only then a general fallback, draws it. `placed` is how far the objects of each line
/// were already moved. New objects are pushed to `inserted` as they
/// are added to the page. Returns the text drawn and where the characters of each changed
/// line are (None for lines left as they were).
#[allow(clippy::too_many_arguments)]
unsafe fn typeset(doc:Handle,page:&Page,block:&Block,objects:&[Vec<Handle>],stacks:&[Vec<Handle>],strokes:&[f32],lines:&[String],
    fonts:&mut Fonts,offset:(f64,f64),placed:&[(f64,f64)],inserted:&mut Vec<Handle>) -> Result<(Vec<(String,bool)>,Vec<Option<Caret>>),String> {
    let mut written:Vec<(String,bool)> = Vec::new();
    let mut carets = Vec::new();
    let last = block.lines.len()-1;
    let last_line = &block.lines[last];
    let advance = if last > 0 { last_line.bounds.top-block.lines[last-1].bounds.top }
        else { last_line.bounds.height()*1.35 };
    // Original fonts that may draw new text: the line's own first, then the rest of the block.
    let candidates = |source:usize| {
        let mut list:Vec<Handle> = Vec::new();
        for &obj in objects[source].iter().chain(objects.iter().flatten()) {
            let font = FPDFTextObj_GetFont(obj);
            if text::reusable(font) && !list.contains(&font) { list.push(font); }
        }
        list
    };
    let changed = |i:usize| !(i <= last && lines.get(i) == Some(&block.lines[i].text));
    let mut missing = BTreeSet::new();
    for (i,text) in lines.iter().enumerate().filter(|&(i,_)| changed(i)) {
        let own = candidates(i.min(last));
        missing.extend(text.chars().filter(|&c| c!=' ' && !own.iter().any(|&f| fonts.has(f,c))));
    }
    if !missing.is_empty() { fonts.add(doc,FPDFTextObj_GetFont(objects[0][0]),missing)?; }
    let fonts = &*fonts;
    let added:Vec<Handle> = fonts.added.iter().map(|(f,_)| f.0).collect();
    let (ox,oy) = page.to_page(0.,0.);

    for (i,text) in lines.iter().enumerate() {
        if !changed(i) { carets.push(None); continue; }
        let source = i.min(last);
        let base = objects[source][0];
        let mut matrix:bake::Matrix = zeroed();
        let mut size = 0.;
        if FPDFPageObj_GetMatrix(base,&mut matrix)==0 || FPDFTextObj_GetFontSize(base,&mut size)==0 {
            return Err("원문 글꼴 정보를 읽을 수 없습니다".into());
        }
        let shift = advance*(i-source) as f64;
        let moved = placed.get(source).copied().unwrap_or((0.,0.));
        let (tx,ty) = { let (x,y) = page.to_page(offset.0-moved.0,offset.1-moved.1+shift); (x-ox,y-oy) };
        let place = |x:f32| page.to_displayed(f64::from(matrix.e+x*matrix.a)+tx,f64::from(matrix.f+x*matrix.b)+ty).0;
        let lb = block.lines[source].bounds;
        let mut caret = Caret { top:lb.top+shift+offset.1, bottom:lb.bottom+shift+offset.1, start:place(0.), xs:Vec::new() };
        if text.is_empty() { carets.push(Some(caret)); continue; }
        let list:Vec<Handle> = candidates(source).into_iter().chain(added.iter().copied()).collect();
        let has = |font:Handle,c:char| fonts.has(font,c);
        let space = list.iter().find(|&&f| has(f,' ')).and_then(|&f| text::advance(f,' ',size)).unwrap_or(size*0.3);
        // Runs of characters sharing a font, each placed after the advance of the previous ones,
        // with where each character starts and ends. With extra tracking every character is
        // placed on its own.
        type Layout = (Vec<(Handle,String,f32)>,f32,Vec<(f32,f32)>);
        let layout = |text:&str,tracking:f32| -> Result<Layout,String> {
            let mut segments:Vec<(Handle,String,f32)> = Vec::new();
            let mut positions = Vec::new();
            let (mut x,mut end) = (0f32,0f32);
            for c in text.chars() {
                let current = segments.last().filter(|_| end==x && tracking==0.).map(|(f,..)|*f);
                let font = if c==' ' { current.filter(|&f| has(f,' ')).or_else(|| (tracking!=0.).then(||
                    list.iter().copied().find(|&f| has(f,' '))).flatten()) }
                    else { list.iter().copied().find(|&f| has(f,c)) };
                let Some(font) = font else {
                    if c==' ' { positions.push((x,x+space)); x += space+tracking; continue; }
                    return Err(format!("'{c}' 글자를 표시할 글꼴이 없습니다"));
                };
                let width = text::advance(font,c,size).unwrap_or(size*0.5);
                match segments.last_mut() {
                    Some((f,s,_)) if *f==font && end==x && tracking==0. => s.push(c),
                    _ => segments.push((font,c.to_string(),x)),
                }
                positions.push((x,x+width));
                end = x+width;
                x = end+tracking;
            }
            Ok((segments,end,positions))
        };
        // Keep the letter spacing of the original line (e.g. HWP's 자간), measured as the
        // difference between its drawn width and the natural width of its glyphs.
        let tracking = (|| {
            let original = &block.lines[source];
            let natural_text = original.text.trim_end();
            let count = natural_text.chars().count();
            if count < 4 { return 0.; }
            let Ok((_,natural,_)) = layout(natural_text,0.) else { return 0. };
            let mid = (original.bounds.top+original.bounds.bottom)/2.;
            let (l,r) = (page.to_page(original.bounds.left,mid),page.to_page(original.bounds.right,mid));
            let scale = f64::from(matrix.a).hypot(matrix.b.into());
            if scale <= 0. { return 0.; }
            let drawn = ((r.0-l.0).hypot(r.1-l.1)/scale) as f32;
            let tracking = (drawn-natural)/(count-1) as f32;
            if tracking.abs() < size*0.02 { 0. } else { tracking.clamp(-size*0.4,size*0.4) }
        })();
        let (segments,_,positions) = layout(text,tracking)?;
        caret.xs = positions.iter().map(|&(s,e)| (place(s),place(e))).collect();
        // Each copy of the line (a shadow, an outline) is drawn again, with its own offset
        // and colours, in the order the originals were drawn.
        let single = [base];
        let stack = stacks.get(source).filter(|s| s.contains(&base)).map_or(&single[..],|s| &s[..]);
        for &layer in stack {
            let mut lm:bake::Matrix = zeroed();
            if FPDFPageObj_GetMatrix(layer,&mut lm)==0 { lm = matrix; }
            let (lx,ly) = (lm.e-matrix.e,lm.f-matrix.f);
            let (mut r,mut g,mut b,mut a)=(0,0,0,255);
            FPDFPageObj_GetFillColor(layer,&mut r,&mut g,&mut b,&mut a);
            // Clipping modes would clip the rest of the page; keep only how the glyphs are painted.
            let mode = FPDFTextObj_GetTextRenderMode(layer).clamp(0,7) % 4;
            let mut stroke = 0.;
            let (mut sr,mut sg,mut sb,mut sa)=(0,0,0,255);
            if matches!(mode,1|2) {
                FPDFPageObj_GetStrokeWidth(layer,&mut stroke);
                FPDFPageObj_GetStrokeColor(layer,&mut sr,&mut sg,&mut sb,&mut sa);
                // The width is in the user space where the text was drawn; new text has no extra scale.
                stroke *= strokes.get(source).copied().unwrap_or(1.);
            }
            for (font,segment,start) in &segments {
                let obj = FPDFPageObj_CreateTextObj(doc,*font,size);
                if obj.is_null() { return Err("텍스트 객체 생성 실패".into()); }
                if FPDFText_SetText(obj,to_wstring(segment).as_ptr())==0 {
                    FPDFPageObj_Destroy(obj);
                    return Err("새 텍스트를 글꼴로 표시할 수 없습니다".into());
                }
                FPDFPageObj_SetFillColor(obj,r,g,b,a);
                if mode!=0 { FPDFTextObj_SetTextRenderMode(obj,mode); }
                if matches!(mode,1|2) {
                    FPDFPageObj_SetStrokeWidth(obj,stroke);
                    FPDFPageObj_SetStrokeColor(obj,sr,sg,sb,sa);
                }
                let (ex,ey) = (start*matrix.a,start*matrix.b);
                FPDFPageObj_Transform(obj,matrix.a.into(),matrix.b.into(),matrix.c.into(),matrix.d.into(),
                    f64::from(matrix.e+lx+ex)+tx,f64::from(matrix.f+ly+ey)+ty);
                FPDFPage_InsertObject(page.0,obj);
                inserted.push(obj);
                written.push((segment.clone(),layer==base));
            }
        }
        carets.push(Some(caret));
    }
    Ok((written,carets))
}

/// Width scale of the user space each line of `block` was drawn in, for stroke widths.
unsafe fn stroke_scales(block:&Block,ctms:&[content::Matrix],ordinal:&dyn Fn(i32)->Result<usize,String>) -> Vec<f32> {
    block.lines.iter().map(|l| ordinal(l.runs[0].index).ok().and_then(|n| ctms.get(n))
        .map_or(1.,|m| (m[0]*m[3]-m[1]*m[2]).abs().sqrt() as f32)).collect()
}

/// Adds the new text of `block` to the page, `offset` away, and returns the page object
/// indices of the original text it replaces.
#[allow(clippy::too_many_arguments)]
unsafe fn replace(doc:Handle,page:&Page,p:i32,block:&Block,value:&str,ctms:&[content::Matrix],
    ordinal:&dyn Fn(i32)->Result<usize,String>,legacy:bool,offset:(f64,f64)) -> Result<(Vec<i32>,Vec<(String,bool)>),String> {
    let lines:Vec<String> = value.lines().map(str::to_owned).collect();
    let objects = line_objects(page,block);
    let stacks = line_stacks(page,block);
    let strokes = stroke_scales(block,ctms,ordinal);
    let mut fonts = Fonts::new(doc,page,p,false);
    // Without content rewriting, kept lines were already moved on the page.
    let placed:Vec<(f64,f64)> = block.lines.iter().enumerate()
        .map(|(i,l)| if legacy && lines.get(i)==Some(&l.text) {offset} else {(0.,0.)}).collect();
    let (written,_) = typeset(doc,page,block,&objects,&stacks,&strokes,&lines,&mut fonts,offset,&placed,&mut Vec::new())?;
    let removed:Vec<i32> = block.lines.iter().enumerate().filter(|&(i,l)| lines.get(i)!=Some(&l.text))
        .flat_map(|(_,l)| l.runs.iter().flat_map(Run::stack)).collect();
    if legacy {
        let objects:Vec<Handle> = removed.iter().map(|&i| FPDFPage_GetObject(page.0,i)).collect();
        for obj in objects {
            if FPDFPage_RemoveObject(page.0,obj)==0 { return Err("원문을 교체할 수 없습니다".into()); }
            FPDFPageObj_Destroy(obj);
        }
        return Ok((Vec::new(),written));
    }
    Ok((removed,written))
}

#[cfg(test)]
fn write_bmp(path:&std::path::Path,w:i32,h:i32,pixels:&[u8]) {
    let mut out = Vec::new();
    let size = 54+pixels.len() as u32;
    out.extend(b"BM"); out.extend(size.to_le_bytes()); out.extend([0u8;4]); out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes()); out.extend(w.to_le_bytes()); out.extend((-h).to_le_bytes());
    out.extend(1u16.to_le_bytes()); out.extend(32u16.to_le_bytes()); out.extend([0u8;24]);
    out.extend(pixels);
    std::fs::write(path,out).unwrap();
}

/// Edits a block of a real HWP document in place and saves the views as images.
#[test]
#[ignore]
fn probe_inline_session() {
    unsafe {
        FPDF_InitLibrary();
        let path = std::env::var("PROBE_PDF").unwrap();
        let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/probe");
        std::fs::create_dir_all(&out).unwrap();
        let mut state = AppState::new();
        state.load_file(&path).unwrap();
        state.spread_mode = false;
        let hwnd=CreateWindowExW(0,to_wstring("STATIC").as_ptr(),null(),WS_OVERLAPPEDWINDOW,
            0,0,1400,1000,null_mut(),null_mut(),GetModuleHandleW(null()),null());
        SetWindowLongPtrW(hwnd,GWLP_USERDATA,&mut state as *mut _ as isize);
        state.read_only=false;
        state.active_tool=ActiveTool::EditText;
        state.editor.paragraphs=std::env::var("PROBE_LINES").is_err();
        state.refresh_view(hwnd,true);
        state.last_draw_y=state.top_bar_offset();
        state.last_draw_x=state.sidebar_offset();
        state.cache_blocks(0);
        let wanted = std::env::var("PROBE_TEXT").unwrap_or("래쉬가드".into());
        let list = state.editor.pages[&0].clone();
        let i = list.iter().position(|b| b.text().contains(&wanted)).unwrap();
        let b = list[i].bounds;
        println!("block {i}: {:?}", list[i].text());
        let point=state.view_pixel(state.p1_rect_in_bmp,b.left+(b.right-b.left)*0.3,(b.top+b.bottom)/2.);
        let (x,y)=(point.x+state.last_draw_x,point.y+state.last_draw_y);
        let mouse=|msg,x:i32,y:i32|{ wnd_proc(hwnd,msg,0,(((y as u32)<<16)|(x as u16 as u32)) as LPARAM); };
        write_bmp(&out.join("0-before.bmp"),state.bmp_width,state.bmp_height,&state.pixels);
        mouse(WM_LBUTTONDOWN,x,y);
        mouse(WM_LBUTTONUP,x,y);
        assert!(state.editor.editing(),"{:?}",state.status_msg);
        for c in std::env::var("PROBE_TYPE").unwrap_or("새글자".into()).encode_utf16() { wnd_proc(hwnd,WM_CHAR,c as usize,0); }
        println!("typed: {:?} status {:?}", state.editor.session_mut().unwrap().text(), state.status_msg);
        write_bmp(&out.join("1-editing.bmp"),state.bmp_width,state.bmp_height,&state.pixels);
        // The overlay (caret, box, handle) drawn over the preview.
        let dc = GetDC(hwnd);
        let mem = windows_sys::Win32::Graphics::Gdi::CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc,state.bmp_width,state.bmp_height);
        SelectObject(mem,bmp);
        let mut info:BITMAPINFO=zeroed();
        info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth=state.bmp_width; info.bmiHeader.biHeight=-state.bmp_height;
        info.bmiHeader.biPlanes=1; info.bmiHeader.biBitCount=32;
        StretchDIBits(mem,0,0,state.bmp_width,state.bmp_height,0,0,state.bmp_width,state.bmp_height,
            state.pixels.as_ptr() as _,&info,DIB_RGB_COLORS,SRCCOPY);
        let (ox,oy)=(state.last_draw_x,state.last_draw_y);
        state.last_draw_x=0; state.last_draw_y=0;
        state.window_focused=true;
        state.draw_blocks(mem);
        state.last_draw_x=ox; state.last_draw_y=oy;
        let mut pixels=vec![0u8;(state.bmp_width*state.bmp_height*4) as usize];
        GetDIBits(mem,bmp,0,state.bmp_height as u32,pixels.as_mut_ptr() as _,&mut info,DIB_RGB_COLORS);
        write_bmp(&out.join("2-overlay.bmp"),state.bmp_width,state.bmp_height,&pixels);
        ReleaseDC(hwnd,dc);
        let (_,handle)=state.session_frame().unwrap();
        let (hx,hy)=((handle.left+handle.right)/2,(handle.top+handle.bottom)/2);
        mouse(WM_LBUTTONDOWN,hx,hy);
        mouse(WM_MOUSEMOVE,hx+40,hy+30);
        mouse(WM_LBUTTONUP,hx+40,hy+30);
        write_bmp(&out.join("3-moved.bmp"),state.bmp_width,state.bmp_height,&state.pixels);
        let ok = state.finish_inline(hwnd,true);
        println!("applied {ok} status {:?}", state.status_msg);
        write_bmp(&out.join("4-applied.bmp"),state.bmp_width,state.bmp_height,&state.pixels);
        let bytes = annotations::serialize_document(state.doc,None).unwrap();
        std::fs::write(out.join("applied.pdf"),bytes).unwrap();
        state.editor.session = None;
        wm::DestroyWindow(hwnd);
    }
}

#[test]
fn shadow_copies_join_their_text() {
    // HWP draws a shadowed title as offset grey copies and a black copy on top; PDFium
    // credits the characters to the first copy and reads the others as empty or a space.
    let shape = |i:i32| {
        let (dx,font,width) = match i { 0|1|2 => (i as f32*0.3,1,30.), 3 => (0.,1,8.), 4 => (5.,1,30.), _ => (0.,2,30.) };
        Shape { font, size:267., linear:[0.12,0.,0.,0.12], origin:(100.+dx,500.-dx), extent:(width,30.) }
    };
    let run = |index,text:&str| Run { index, bounds:Bounds::default(), text:text.into(), layers:Vec::new() };
    let mut runs = vec![run(0,"제목")];
    let rest = attach_layers(&mut runs,vec![run(1,""),run(2," "),run(3," "),run(4,""),run(5,"")],&shape);
    assert_eq!(runs[0].stack(),[0,1,2]);
    // A real space, a copy too far away and one in another font stay apart.
    assert_eq!(rest.iter().map(|r| r.index).collect::<Vec<_>>(),[3,4,5]);
}
