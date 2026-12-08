//! Editing a block where it is drawn. A copy of the document shows the page with the new
//! text in the fonts it will be saved with, under a caret, a selection and a move handle;
//! the original document changes only when the edit is applied.
use super::*;
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::Graphics::Gdi::{Ellipse, SetROP2, NULL_PEN, R2_MASKPEN};
use windows_sys::Win32::UI::Input::Ime::{ImmGetContext, ImmNotifyIME, ImmReleaseContext, ImmSetCandidateWindow,
    ImmGetCompositionStringW, CANDIDATEFORM, CPS_CANCEL, NI_COMPOSITIONSTR};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, MapVirtualKeyW, ReleaseCapture, SetCapture, SetFocus,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU, VK_PROCESSKEY,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP, VK_CAPITAL, VK_HANGUL, VK_HANJA, VK_LWIN, VK_RWIN};
use windows_sys::Win32::UI::WindowsAndMessaging::{IDC_IBEAM, IDC_SIZEALL};

#[repr(C)]
#[derive(Default)]
struct RectF { left: f32, top: f32, right: f32, bottom: f32 }

#[link(name = "pdfium.dll")]
extern "C" {
    fn FPDFText_GetTextObject(text_page: Handle, index: i32) -> Handle;
    fn FPDFText_GetLooseCharBox(text_page: Handle, index: i32, rect: *mut RectF) -> i32;
}

/// A copy of the document whose page shows the edit in progress.
struct Preview {
    /// Text objects of each original line; those of changed lines are taken off the page.
    originals: Vec<Vec<Handle>>,
    /// Copies drawn with the originals of each line (see `Run`), hidden and moved with them.
    layers: Vec<Vec<Handle>>,
    /// Every copy of the first object of each line, for `typeset`.
    stacks: Vec<Vec<Handle>>,
    hidden: Vec<bool>,
    /// Objects drawing the changed lines.
    objects: Vec<Handle>,
    /// Displayed offset the original objects were moved by.
    applied: (f64,f64),
    strokes: Vec<f32>,
    fonts: Fonts,
    page: Page,
    doc: annotations::PdfDocument,
    _bytes: Vec<u8>,
}

impl Drop for Preview {
    fn drop(&mut self) {
        // Objects taken off the page belong to us; the rest close with the page.
        unsafe {
            for ((objects,layers),&hidden) in self.originals.iter().zip(&self.layers).zip(&self.hidden) {
                if hidden { for &obj in objects.iter().chain(layers) { FPDFPageObj_Destroy(obj); } }
            }
        }
    }
}

/// How an original line is drawn: what the panel shows for its unchanged characters.
#[derive(Clone, Debug, Default)]
pub(crate) struct Origin { family:String, size:f32, color:u32, bold:bool }

impl Preview {
    unsafe fn origins(&mut self) -> Vec<Origin> {
        let mut out = Vec::new();
        for (i,line) in self.originals.iter().enumerate() {
            let base = line[0];
            // Colour and outline of the copy drawn on top (see `Run`).
            let face = self.stacks.get(i).and_then(|s| s.last()).copied().unwrap_or(base);
            let font = FPDFTextObj_GetFont(base);
            let installed = self.fonts.installed(font);
            let family = installed.as_ref().map(|(f,_)| f.clone()).or_else(|| text::font_name(font)).unwrap_or_default();
            let mut matrix:bake::Matrix = zeroed();
            let mut size = 0.;
            FPDFPageObj_GetMatrix(base,&mut matrix);
            FPDFTextObj_GetFontSize(base,&mut size);
            let (mut r,mut g,mut b,mut a) = (0,0,0,255);
            FPDFPageObj_GetFillColor(face,&mut r,&mut g,&mut b,&mut a);
            let bold = installed.is_some_and(|(_,w)| w >= 600) || FPDFTextObj_GetTextRenderMode(face) % 4 == 2;
            let scale = f64::from(matrix.a).hypot(matrix.b.into());
            out.push(Origin { family, size:((f64::from(size)*scale*100.).round()/100.) as f32, color:(r<<16)|(g<<8)|b, bold });
        }
        out
    }

    unsafe fn new(doc:Handle,password:Option<&CStr>,p:i32,block:&Block,paragraphs:bool) -> Result<Self,String> {
        let bytes = annotations::serialize_document(doc,None)?;
        let copy = annotations::PdfDocument::from_bytes_with(&bytes,password)?;
        if !blocks(copy.0,p,paragraphs)?.iter().any(|b| same(b,block)) {
            return Err("페이지가 바뀌었습니다. 글을 다시 선택하세요".into());
        }
        let page = Page::load(copy.0,p)?;
        let originals = line_objects(&page,block);
        let layers = line_layers(&page,block);
        let stacks = line_stacks(&page,block);
        if originals.iter().chain(&layers).flatten().any(|o| o.is_null()) { return Err("페이지가 바뀌었습니다. 글을 다시 선택하세요".into()); }
        let legacy = FPDF_GetSecurityHandlerRevision(copy.0) >= 0;
        let ctms = if legacy { Vec::new() } else { content::text_ctms(&bytes,p).unwrap_or_default() };
        let ordinals = text_ordinals(&page);
        let strokes = stroke_scales(block,&ctms,&|i| ordinals.get(&i).copied().ok_or_else(String::new));
        let fonts = Fonts::new(copy.0,&page,p,true);
        Ok(Self { hidden:vec![false;originals.len()], originals, layers, stacks, objects:Vec::new(), applied:(0.,0.), strokes, fonts,
            page, doc:copy, _bytes:bytes })
    }

    /// Shows `lines` `delta` away from where `block` was and returns where each line's characters are.
    unsafe fn layout(&mut self,block:&Block,lines:&[String],marks:&[Vec<Mark>],format:&Format,delta:(f64,f64)) -> Result<Vec<Caret>,String> {
        for obj in self.objects.drain(..) {
            FPDFPage_RemoveObject(self.page.0,obj);
            FPDFPageObj_Destroy(obj);
        }
        if delta != self.applied {
            let (x,y) = self.page.to_page(self.applied.0,self.applied.1);
            let (x2,y2) = self.page.to_page(delta.0,delta.1);
            for &obj in self.originals.iter().chain(&self.layers).flatten() { FPDFPageObj_Transform(obj,1.,0.,0.,1.,x2-x,y2-y); }
            self.applied = delta;
        }
        let kept = format::kept(block,lines,marks,format);
        for i in 0..block.lines.len() {
            let hide = !kept[i];
            if hide == self.hidden[i] { continue; }
            for &obj in self.originals[i].iter().chain(&self.layers[i]) {
                if hide { FPDFPage_RemoveObject(self.page.0,obj); } else { FPDFPage_InsertObject(self.page.0,obj); }
            }
            self.hidden[i] = hide;
        }
        let placed = vec![delta;block.lines.len()];
        let (_,carets) = typeset(self.doc.0,&self.page,block,&self.originals,&self.stacks,&self.strokes,lines,marks,format,
            &mut self.fonts,delta,&placed,&mut self.objects)?;
        let tp = FPDFText_LoadPage(self.page.0);
        let result = carets.into_iter().enumerate()
            .map(|(i,caret)| caret.unwrap_or_else(|| self.original_caret(tp,block,i,delta))).collect();
        if !tp.is_null() { FPDFText_ClosePage(tp); }
        Ok(result)
    }

    /// Where the glyphs of an unchanged line are, read back from the page.
    unsafe fn original_caret(&self,tp:Handle,block:&Block,i:usize,delta:(f64,f64)) -> Caret {
        let line = &block.lines[i];
        let text:Vec<char> = line.text.chars().collect();
        let (top,bottom) = (line.bounds.top+delta.1,line.bounds.bottom+delta.1);
        let (left,right) = (line.bounds.left+delta.0,line.bounds.right+delta.0);
        let even = || {
            let step = (right-left)/text.len().max(1) as f64;
            Caret { top, bottom, start:left, xs:(0..text.len()).map(|k| (left+step*k as f64,left+step*(k+1) as f64)).collect() }
        };
        if tp.is_null() { return even(); }
        let objects = &self.originals[i];
        let mut runs:Vec<Vec<(f64,f64)>> = vec![Vec::new();objects.len()];
        for j in 0..FPDFText_CountChars(tp) {
            let obj = FPDFText_GetTextObject(tp,j);
            let Some(r) = objects.iter().position(|&o| o==obj) else { continue };
            let mut b = RectF::default();
            if FPDFText_GetLooseCharBox(tp,j,&mut b)==0 { continue; }
            let [l,_,r2,_] = self.page.displayed_rect(&PdfRect { left:b.left.into(), top:b.top.into(), right:b.right.into(), bottom:b.bottom.into() });
            runs[r].push((l,r2));
        }
        let mut xs = Vec::with_capacity(text.len());
        for (r,(run,boxes)) in line.runs.iter().zip(&runs).enumerate() {
            // `group` joins runs apart from each other with a space.
            if r > 0 && text.get(xs.len())==Some(&' ') && !line.runs[r-1].text.ends_with(' ') && !run.text.starts_with(' ') {
                let previous = xs.last().map_or(left,|&(_,e)| e);
                xs.push((previous,boxes.first().map_or(previous,|&(s,_)| s)));
            }
            if boxes.len() != run.text.chars().count() { return even(); }
            xs.extend(boxes);
        }
        if xs.len() != text.len() { return even(); }
        Caret { top, bottom, start:left, xs }
    }
}

type Position = (usize,usize);
#[derive(Clone, PartialEq)]
struct Snapshot { lines:Vec<Vec<char>>, marks:Vec<Vec<Mark>>, caret:Position, delta:(f64,f64), format:Format }

#[derive(Clone, Copy, PartialEq)]
enum Drag { Select, Move { start:(i32,i32), offset:(f64,f64) } }

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Zone { Text, Move }

pub(crate) struct Session {
    pub page: i32,
    block: Block,
    lines: Vec<Vec<char>>,
    /// Look of each character of `lines`.
    marks: Vec<Vec<Mark>>,
    format: Format,
    /// How each original line is drawn, for the properties panel.
    origins: Vec<Origin>,
    caret: Position,
    anchor: Position,
    composition: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    typing: bool,
    /// Where the characters of the shown lines (with the composition) are.
    carets: Vec<Caret>,
    delta: (f64,f64),
    drag: Option<Drag>,
    blink: bool,
    multiline: bool,
    preview: Preview,
}

impl Session {
    pub fn text(&self) -> String {
        self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\r\n")
    }

    fn edit(&self) -> Edit { Edit { text:self.text(), marks:self.marks.clone(), format:self.format.clone() } }

    /// Marks of the shown lines: the composition looks like the text it is typed into.
    fn shown_marks(&self) -> Vec<Vec<Mark>> {
        let mut marks = self.marks.clone();
        if !self.composition.is_empty() {
            let (l,c) = self.caret;
            let m = self.typing_mark();
            for _ in self.composition.chars() { marks[l].insert(c,m.clone()); }
        }
        marks
    }

    /// Mark of a character typed at the caret: that of the character before it, or after it.
    fn typing_mark(&self) -> Mark {
        let (l,c) = self.caret;
        let row = &self.marks[l];
        c.checked_sub(1).and_then(|k| row.get(k)).or_else(|| row.get(c)).cloned()
            .or_else(|| (0..l).rev().find_map(|k| self.marks[k].last().cloned())).unwrap_or_default()
    }

    fn shown(&self) -> Vec<String> {
        let mut lines:Vec<String> = self.lines.iter().map(|l| l.iter().collect()).collect();
        if !self.composition.is_empty() {
            let (l,c) = self.caret;
            let at = lines[l].char_indices().nth(c).map_or(lines[l].len(),|(i,_)| i);
            lines[l].insert_str(at,&self.composition);
        }
        lines
    }

    /// Caret in the shown lines.
    fn shown_caret(&self) -> Position { (self.caret.0,self.caret.1+self.composition.chars().count()) }

    fn ordered(&self) -> (Position,Position) {
        if self.anchor <= self.caret { (self.anchor,self.caret) } else { (self.caret,self.anchor) }
    }

    fn selected(&self) -> String {
        let (a,b) = self.ordered();
        let mut out = String::new();
        for l in a.0..=b.0 {
            let line = &self.lines[l];
            let (s,e) = (if l==a.0 {a.1} else {0},if l==b.0 {b.1} else {line.len()});
            out.extend(&line[s..e]);
            if l < b.0 { out.push_str("\r\n"); }
        }
        out
    }

    fn delete_selection(&mut self) -> bool {
        let (a,b) = self.ordered();
        if a == b { return false; }
        let tail:Vec<char> = self.lines[b.0][b.1..].to_vec();
        let marks:Vec<Mark> = self.marks[b.0][b.1..].to_vec();
        self.lines[a.0].truncate(a.1);
        self.lines[a.0].extend(tail);
        self.lines.drain(a.0+1..=b.0);
        self.marks[a.0].truncate(a.1);
        self.marks[a.0].extend(marks);
        self.marks.drain(a.0+1..=b.0);
        self.caret = a;
        self.anchor = a;
        true
    }

    fn insert(&mut self,text:&str) {
        self.delete_selection();
        let mark = self.typing_mark();
        for c in text.chars() {
            let (l,col) = self.caret;
            match c {
                '\r' => {}
                '\n' if self.multiline => {
                    let rest = self.lines[l].split_off(col);
                    self.lines.insert(l+1,rest);
                    let rest = self.marks[l].split_off(col);
                    self.marks.insert(l+1,rest);
                    self.caret = (l+1,0);
                }
                '\n' | '\t' => { self.lines[l].insert(col,' '); self.marks[l].insert(col,mark.clone()); self.caret.1 += 1; }
                c if c.is_control() => {}
                c => { self.lines[l].insert(col,c); self.marks[l].insert(col,mark.clone()); self.caret.1 += 1; }
            }
        }
        self.anchor = self.caret;
    }

    pub(super) fn stop_drag(&mut self) { self.drag = None; }

    fn snapshot(&self) -> Snapshot {
        Snapshot { lines:self.lines.clone(), marks:self.marks.clone(), caret:self.caret, delta:self.delta, format:self.format.clone() }
    }

    fn restore(&mut self,s:Snapshot) {
        self.lines = s.lines;
        self.marks = s.marks;
        self.caret = s.caret;
        self.anchor = s.caret;
        self.delta = s.delta;
        self.format = s.format;
    }

    pub fn select_all(&mut self) {
        self.anchor = (0,0);
        let last = self.lines.len()-1;
        self.caret = (last,self.lines[last].len());
    }

    /// The selected characters, or all of them when nothing is selected, restyled by `f`.
    fn restyle(&mut self,f:impl Fn(&Origin,&mut Mark)) {
        let (a,b) = self.ordered();
        let all = a == b;
        let last = self.origins.len().saturating_sub(1);
        for (l,row) in self.marks.iter_mut().enumerate() {
            let origin = self.origins.get(l.min(last)).cloned().unwrap_or_default();
            for (c,m) in row.iter_mut().enumerate() {
                if all || ((l,c) >= a && (l,c) < b) { f(&origin,m); }
            }
        }
    }

    /// Style at the start of the selection or before the caret, and the box's format.
    pub(crate) fn view(&self) -> props::View {
        let (a,b) = self.ordered();
        let (line,mark) = if a != b {
            (a.0,self.marks[a.0].get(a.1).cloned().unwrap_or_else(|| self.typing_mark()))
        } else { (self.caret.0,self.typing_mark()) };
        let origin = self.origins.get(line.min(self.origins.len().saturating_sub(1))).cloned().unwrap_or_default();
        let (wl,hl) = unsafe { self.frame().units() };
        let bounds = self.block.bounds;
        let first = self.origins.first().map_or(1.,|o| f64::from(o.size).max(0.1));
        let line_pitch = self.format.line.or_else(|| (self.block.lines.len() > 1).then(|| {
            (self.block.lines[1].bounds.top-self.block.lines[0].bounds.top)*hl/first
        }));
        let (sx,sy) = self.format.scale.unwrap_or((1.,1.));
        let cm = |points:f64| (points/72.*2.54*100.).round()/100.;
        props::View {
            family:mark.font.as_deref().map_or(origin.family.clone(),str::to_owned),
            size:mark.size.unwrap_or(origin.size),
            color:mark.color.unwrap_or(origin.color),
            bold:mark.bold.unwrap_or(origin.bold),
            italic:mark.italic, underline:mark.underline, strike:mark.strike, script:mark.script,
            align:self.format.align,
            line:line_pitch.map(|v| (v*100.).round()/100.),
            paragraph:self.format.paragraph,
            tracking:self.format.tracking,
            width:cm((bounds.right-bounds.left)*wl*sx),
            height:cm((bounds.bottom-bounds.top)*hl*sy),
        }
    }

    /// Start and end of the word at `p`.
    fn word(&self,p:Position) -> (Position,Position) {
        let line = &self.lines[p.0];
        let class = |c:char| if c.is_whitespace() {0} else if c.is_alphanumeric() {1} else {2};
        let at = p.1.min(line.len().saturating_sub(1));
        let Some(&c) = line.get(at) else { return (p,p) };
        let kind = class(c);
        let mut s = at;
        while s > 0 && class(line[s-1])==kind { s -= 1; }
        let mut e = at+1;
        while e < line.len() && class(line[e])==kind { e += 1; }
        ((p.0,s),(p.0,e))
    }

    fn step(&self,p:Position,forward:bool,word:bool) -> Position {
        let (l,c) = p;
        let line = &self.lines[l];
        if forward {
            if c >= line.len() { return if l+1 < self.lines.len() {(l+1,0)} else {p}; }
            if !word { return (l,c+1); }
            let mut e = c;
            while e < line.len() && !line[e].is_whitespace() { e += 1; }
            while e < line.len() && line[e].is_whitespace() { e += 1; }
            (l,e.max(c+1))
        } else {
            if c == 0 { return if l > 0 {(l-1,self.lines[l-1].len())} else {p}; }
            if !word { return (l,c-1); }
            let mut s = c;
            while s > 0 && line[s-1].is_whitespace() { s -= 1; }
            while s > 0 && !line[s-1].is_whitespace() { s -= 1; }
            (l,s.min(c-1))
        }
    }

    /// Bounds of the shown text, in displayed units.
    fn bounds(&self) -> Bounds {
        let mut b:Option<Bounds> = None;
        for c in &self.carets {
            let (l,r) = (c.x(0).min(c.start),c.right().max(c.start));
            let line = Bounds { left:l.min(r), top:c.top, right:l.max(r), bottom:c.bottom };
            b = Some(b.map_or(line,|b| b.union(line)));
        }
        let b = b.unwrap_or(self.block.bounds);
        if self.format.upright() { return b; }
        // Turned text: carets are laid out upright; the box turns with the text.
        unsafe { self.frame().bounds(b) }
    }

    /// The box's format as a map of displayed positions.
    unsafe fn frame(&self) -> Frame {
        let b = self.block.bounds;
        let (dx,dy) = self.delta;
        Frame::new(&self.preview.page,Bounds { left:b.left+dx, top:b.top+dy, right:b.right+dx, bottom:b.bottom+dy },&self.format)
    }

    unsafe fn layout(&mut self) -> Result<(),String> {
        let shown = self.shown();
        let marks = self.shown_marks();
        self.carets = self.preview.layout(&self.block,&shown,&marks,&self.format,self.delta)?;
        Ok(())
    }
}

impl Editor {
    /// The page handle to draw instead of page `index` while it is being edited.
    pub fn preview_page(&self,index:i32) -> Option<Handle> {
        self.session.as_ref().filter(|s| s.page==index).map(|s| s.preview.page.0)
    }
    pub fn editing(&self) -> bool { self.session.is_some() }
    #[cfg(test)]
    pub fn session_mut(&mut self) -> Option<&mut Session> { self.session.as_mut() }
}

impl AppState {
    unsafe fn rerender(&mut self,hwnd:HWND) {
        self.pixels.clear();
        self.refresh_view(hwnd,false);
        self.sync_panel();
    }

    /// Applies a change asked for in the properties panel.
    pub(crate) unsafe fn session_format(&mut self,hwnd:HWND,command:props::Command) {
        use props::Command as C;
        let Some(s) = self.editor.session.as_ref() else { return };
        let view = s.view();
        let page = s.page;
        let bounds = s.bounds();
        let (base_w,base_h) = { let (sx,sy) = s.format.scale.unwrap_or((1.,1.)); (view.width/sx,view.height/sy) };
        // Text area of the page: the union of its text blocks.
        self.cache_blocks(page);
        let area = self.editor.pages[&page].iter().map(|b| b.bounds).reduce(Bounds::union).unwrap_or(bounds);
        self.settle_composition(hwnd,true);
        self.session_edit(hwnd,false,|s| match command {
            C::Font(f) => { let f:std::rc::Rc<str> = f.into(); s.restyle(|_,m| m.font = Some(f.clone())); }
            C::Size(v) => s.restyle(|_,m| m.size = Some(v)),
            C::Grow(d) => s.restyle(|o,m| m.size = Some((m.size.unwrap_or(o.size)+d).clamp(1.,500.))),
            C::Color(c) => s.restyle(|_,m| m.color = Some(c)),
            C::Bold => s.restyle(|_,m| m.bold = Some(!view.bold)),
            C::Italic => s.restyle(|_,m| m.italic = !view.italic),
            C::Underline => s.restyle(|_,m| m.underline = !view.underline),
            C::Strike => s.restyle(|_,m| m.strike = !view.strike),
            C::Superscript => s.restyle(|_,m| m.script = if view.script==1 {0} else {1}),
            C::Subscript => s.restyle(|_,m| m.script = if view.script==-1 {0} else {-1}),
            C::Align(a) => s.format.align = Some(a),
            C::Line(v) => s.format.line = v,
            C::Paragraph(v) => s.format.paragraph = v.max(0.),
            C::Tracking(v) => s.format.tracking = v,
            C::Width(cm) => { let (_,sy) = s.format.scale.unwrap_or((1.,1.)); s.format.scale = Some((cm/base_w.max(1e-6),sy)); }
            C::Height(cm) => { let (sx,_) = s.format.scale.unwrap_or((1.,1.)); s.format.scale = Some((sx,cm/base_h.max(1e-6))); }
            C::Turn(right) => s.format.turns = (s.format.turns+if right {1} else {3})%4,
            // Mirroring what is shown: on turned text the other axis of the original.
            C::Flip(across) => if across == s.format.upright() { s.format.flip.0 = !s.format.flip.0 } else { s.format.flip.1 = !s.format.flip.1 },
            C::Place(edge) => {
                let (dx,dy) = match edge {
                    0 => (area.left-bounds.left,0.),
                    1 => ((area.left+area.right-bounds.left-bounds.right)/2.,0.),
                    2 => (area.right-bounds.right,0.),
                    3 => (0.,area.top-bounds.top),
                    4 => (0.,(area.top+area.bottom-bounds.top-bounds.bottom)/2.),
                    _ => (0.,area.bottom-bounds.bottom),
                };
                s.delta = (s.delta.0+dx,s.delta.1+dy);
            }
        });
        self.sync_panel();
        InvalidateRect(hwnd,null(),0);
    }

    /// Right-click on the edited text (or a text box in edit mode): edit commands and properties.
    pub(crate) unsafe fn session_menu(&mut self,hwnd:HWND,x:i32,y:i32) -> bool {
        if self.editor.session.is_some() {
            if self.session_zone(x,y).is_none() { return false; }
        } else {
            if !self.block_active() { return false; }
            let Some((page,px,py)) = self.page_point(x,y) else { return false };
            self.cache_blocks(page);
            let Some(i) = self.editor.pages[&page].iter().rposition(|b| b.bounds.contains(px,py)) else { return false };
            self.editor.selected = Some((page,i));
            if !self.begin_inline(hwnd,Some((x,y))) { return true; }
        }
        let selected = self.editor.session.as_ref().is_some_and(|s| { let (a,b) = s.ordered(); a != b });
        let menu = wm::CreatePopupMenu();
        let item = |id:usize,label:&str,on:bool| {
            wm::AppendMenuW(menu,wm::MF_STRING|if on {0} else {wm::MF_GRAYED},id,to_wstring(label).as_ptr());
        };
        item(1,"자르기\tCtrl+X",selected);
        item(2,"복사\tCtrl+C",selected);
        item(3,"붙여넣기\tCtrl+V",true);
        item(4,"삭제\tDel",selected);
        wm::AppendMenuW(menu,wm::MF_SEPARATOR,0,null());
        item(5,"모두 선택\tCtrl+A",true);
        wm::AppendMenuW(menu,wm::MF_SEPARATOR,0,null());
        item(6,"속성",true);
        let mut pt = POINT { x, y };
        windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd,&mut pt);
        let picked = wm::TrackPopupMenu(menu,wm::TPM_RETURNCMD|wm::TPM_NONOTIFY,pt.x,pt.y,0,hwnd,null());
        wm::DestroyMenu(menu);
        let Some(s) = self.editor.session.as_mut() else { return true };
        match picked {
            1 | 2 => {
                set_clipboard_unicode_text(hwnd,&s.selected());
                if picked == 1 { self.session_edit(hwnd,false,|s| { s.delete_selection(); }); }
            }
            3 => if let Some(text) = get_clipboard_unicode_text(hwnd) { self.session_edit(hwnd,false,|s| s.insert(&text)); },
            4 => self.session_edit(hwnd,false,|s| { s.delete_selection(); }),
            5 => { s.select_all(); s.typing = false; }
            6 => self.open_panel(hwnd),
            _ => {}
        }
        self.sync_panel();
        InvalidateRect(hwnd,null(),0);
        true
    }

    pub(crate) unsafe fn begin_inline(&mut self,owner:HWND,click:Option<(i32,i32)>) -> bool {
        if !self.block_active() || self.editor.session.is_some() { return false; }
        let Some((page,i)) = self.editor.selected else { return false };
        let Some(block) = self.editor.pages.get(&page).and_then(|v| v.get(i)).cloned() else { return false };
        let mut preview = match Preview::new(self.doc,self.password.as_deref(),page,&block,self.editor.paragraphs) {
            Ok(p) => p,
            Err(e) => { self.status_msg = Some(e); InvalidateRect(owner,null(),0); return false; }
        };
        let origins = preview.origins();
        let lines:Vec<Vec<char>> = block.lines.iter().map(|l| l.text.chars().collect()).collect();
        let marks = lines.iter().map(|l| vec![Mark::default();l.len()]).collect();
        let mut session = Session { page, lines, marks, format:Format::default(), origins, block,
            caret:(0,0), anchor:(0,0), composition:String::new(), undo:Vec::new(), redo:Vec::new(), typing:false,
            carets:Vec::new(), delta:(0.,0.), drag:None, blink:true, multiline:self.editor.paragraphs, preview };
        if let Err(e) = session.layout() { self.status_msg = Some(e); InvalidateRect(owner,null(),0); return false; }
        self.editor.cancel_drag();
        self.editor.session = Some(session);
        match click.and_then(|(x,y)| self.session_hit(x,y)) {
            Some(p) => { let s = self.editor.session.as_mut().unwrap(); s.caret = p; s.anchor = p; }
            None => self.editor.session.as_mut().unwrap().select_all(),
        }
        SetFocus(owner);
        self.status_msg = Some(if self.editor.paragraphs {
            "단락 편집 · Enter 줄바꿈 · Ctrl+Enter 적용 · Esc 취소 · 위쪽 손잡이로 이동"
        } else { "선 편집 · Enter 적용 · Esc 취소 · 위쪽 손잡이로 이동" }.into());
        self.rerender(owner);
        true
    }

    /// Ends the edit, applying it when `apply`. False when applying failed and the edit stays open.
    pub(crate) unsafe fn finish_inline(&mut self,owner:HWND,apply:bool) -> bool {
        if self.editor.session.is_none() { return true; }
        self.settle_composition(owner,apply);
        let session = self.editor.session.as_ref().unwrap();
        let (edit,delta,page,block) = (session.edit(),session.delta,session.page,session.block.clone());
        let value = edit.text.clone();
        let original = block.text();
        let styled = edit.styled();
        let changed = apply && (value != original || delta != (0.,0.) || styled);
        if changed {
            let change = if value == original && !styled { Change::Move(delta) } else { Change::Replace(edit,delta) };
            if let Err(message) = self.change_block(page,&block,change) {
                self.status_msg = Some(message);
                InvalidateRect(owner,null(),0);
                return false;
            }
        }
        self.editor.session = None;
        self.status_msg = Some(if changed {"텍스트 변경 완료"} else {"편집 모드"}.into());
        self.refresh_view(owner,true);
        self.sync_panel();
        if changed && !value.is_empty() {
            self.reselect(page,&value,block.bounds.left+delta.0,block.bounds.top+delta.1);
            InvalidateRect(owner,null(),0);
        }
        true
    }

    /// Takes an unfinished IME syllable into the text (or drops it) and resets the IME.
    unsafe fn settle_composition(&mut self,hwnd:HWND,keep:bool) {
        let Some(s) = self.editor.session.as_mut() else { return };
        if s.composition.is_empty() { return; }
        let text = std::mem::take(&mut s.composition);
        if keep { s.insert(&text); }
        let context = ImmGetContext(hwnd);
        if !context.is_null() {
            ImmNotifyIME(context,NI_COMPOSITIONSTR,CPS_CANCEL,0);
            ImmReleaseContext(hwnd,context);
        }
        let _ = s.layout();
    }

    /// Applies `change` to the text; when the result cannot be drawn the text is restored.
    unsafe fn session_edit(&mut self,hwnd:HWND,typing:bool,change:impl FnOnce(&mut Session)) {
        let Some(s) = self.editor.session.as_mut() else { return };
        let before = s.snapshot();
        change(s);
        if s.snapshot() == (Snapshot { caret:s.caret, ..before.clone() }) { s.blink = true; InvalidateRect(hwnd,null(),0); return; }
        if !(typing && s.typing) { s.undo.push(before.clone()); }
        s.redo.clear();
        s.typing = typing;
        s.blink = true;
        if let Err(e) = s.layout() {
            s.restore(before);
            s.undo.pop();
            let _ = s.layout();
            self.status_msg = Some(e);
        }
        self.rerender(hwnd);
    }

    fn session_area(&self) -> Option<RECT> {
        let page = self.editor.session.as_ref()?.page;
        self.visible_pages().into_iter().find(|(p,_)| *p==page).map(|(_,a)| a)
    }

    /// Client rectangle of displayed bounds `b` on the edited page.
    fn session_rect(&self,area:RECT,b:Bounds) -> RECT {
        let p = self.view_pixel(area,b.left,b.top);
        let q = self.view_pixel(area,b.right,b.bottom);
        RECT { left:self.last_draw_x+p.x.min(q.x), top:self.last_draw_y+p.y.min(q.y),
            right:self.last_draw_x+p.x.max(q.x), bottom:self.last_draw_y+p.y.max(q.y) }
    }

    /// The box around the edited text and the move handle above it, in client pixels.
    pub(super) fn session_frame(&self) -> Option<(RECT,RECT)> {
        let s = self.editor.session.as_ref()?;
        let area = self.session_area()?;
        let mut b = s.bounds();
        if let Some(Drag::Move { offset, .. }) = s.drag {
            b = Bounds { left:b.left+offset.0, top:b.top+offset.1, right:b.right+offset.0, bottom:b.bottom+offset.1 };
        }
        let pad = toolbar_scale(4,self.window_dpi);
        let r = self.session_rect(area,b);
        let frame = RECT { left:r.left-pad, top:r.top-pad, right:r.right.max(r.left+2)+pad, bottom:r.bottom+pad };
        let size = toolbar_scale(8,self.window_dpi);
        let mid = (frame.left+frame.right)/2;
        let cy = frame.top-toolbar_scale(14,self.window_dpi);
        Some((frame,RECT { left:mid-size, top:cy-size, right:mid+size, bottom:cy+size }))
    }

    pub(crate) fn session_zone(&self,x:i32,y:i32) -> Option<Zone> {
        let (frame,handle) = self.session_frame()?;
        let inside = |r:RECT,m:i32| x >= r.left-m && x <= r.right+m && y >= r.top-m && y <= r.bottom+m;
        if inside(handle,2) { return Some(Zone::Move); }
        if inside(frame,0) { return Some(Zone::Text); }
        if inside(frame,toolbar_scale(5,self.window_dpi)) { return Some(Zone::Move); }
        None
    }

    /// Text position nearest to a client point.
    fn session_hit(&self,x:i32,y:i32) -> Option<Position> {
        let s = self.editor.session.as_ref()?;
        if !s.format.upright() { return None; }
        let (px,py) = self.page_point_in(s.page,x,y)?;
        let line = (0..s.carets.len().min(s.lines.len())).min_by(|&a,&b| {
            let d = |c:&Caret| if py < c.top {c.top-py} else if py > c.bottom {py-c.bottom} else {0.};
            d(&s.carets[a]).total_cmp(&d(&s.carets[b]))
        })?;
        Some((line,s.carets[line].hit(px).min(s.lines[line].len())))
    }

    pub(crate) unsafe fn session_mouse_down(&mut self,hwnd:HWND,x:i32,y:i32,double:bool) -> bool {
        if self.editor.session.is_none() { return false; }
        let mut client:RECT = zeroed();
        GetClientRect(hwnd,&mut client);
        if x < self.sidebar_offset() || y < self.top_bar_offset() || y >= client.bottom-self.bottom_bar_offset() { return false; }
        let Some(zone) = self.session_zone(x,y) else { return false };
        self.settle_composition(hwnd,true);
        let hit = self.session_hit(x,y);
        let extend = GetKeyState(VK_SHIFT as i32) < 0;
        let s = self.editor.session.as_mut().unwrap();
        s.typing = false;
        s.blink = true;
        match zone {
            Zone::Move => s.drag = Some(Drag::Move { start:(x,y), offset:(0.,0.) }),
            Zone::Text => {
                if let Some(p) = hit {
                    if double { (s.anchor,s.caret) = s.word(p); }
                    else { s.caret = p; if !extend { s.anchor = p; } }
                }
                s.drag = (!double).then_some(Drag::Select);
            }
        }
        SetCapture(hwnd);
        self.rerender(hwnd);
        true
    }

    pub(crate) unsafe fn session_mouse_move(&mut self,hwnd:HWND,x:i32,y:i32,finish:bool) -> bool {
        let Some(drag) = self.editor.session.as_ref().and_then(|s| s.drag) else { return false };
        match drag {
            Drag::Select => {
                let hit = self.session_hit(x,y);
                let s = self.editor.session.as_mut().unwrap();
                if let Some(p) = hit { s.caret = p; }
                if finish { s.drag = None; ReleaseCapture(); }
                self.sync_panel();
                InvalidateRect(hwnd,null(),0);
            }
            Drag::Move { start, .. } => {
                let page = self.editor.session.as_ref().unwrap().page;
                let offset = match (self.page_point_in(page,start.0,start.1),self.page_point_in(page,x,y)) {
                    (Some(a),Some(b)) if (start.0-x).abs().max((start.1-y).abs()) >= toolbar_scale(3,self.window_dpi) => {
                        let r = self.editor.session.as_ref().unwrap().bounds();
                        ((b.0-a.0).clamp((-r.left).min(0.),(1.-r.right).max(0.)),
                         (b.1-a.1).clamp((-r.top).min(0.),(1.-r.bottom).max(0.)))
                    }
                    _ => (0.,0.),
                };
                let s = self.editor.session.as_mut().unwrap();
                if finish {
                    s.drag = None;
                    ReleaseCapture();
                    if offset != (0.,0.) {
                        self.session_edit(hwnd,false,|s| s.delta = (s.delta.0+offset.0,s.delta.1+offset.1));
                        self.status_msg = Some("이동했습니다 · Enter/Ctrl+Enter 적용 · Esc 취소".into());
                    }
                } else {
                    s.drag = Some(Drag::Move { start, offset });
                }
                InvalidateRect(hwnd,null(),0);
            }
        }
        true
    }

    pub(crate) fn session_cursor(&self,x:i32,y:i32) -> Option<windows_sys::core::PCWSTR> {
        Some(match self.session_zone(x,y)? { Zone::Text => IDC_IBEAM, Zone::Move => IDC_SIZEALL })
    }

    pub(crate) unsafe fn session_blink(&mut self,hwnd:HWND) {
        if let Some(s) = self.editor.session.as_mut() {
            s.blink = !s.blink;
            InvalidateRect(hwnd,null(),0);
        }
    }

    /// Keys while editing. False lets the window handle the key after the edit is applied.
    pub(crate) unsafe fn session_key(&mut self,hwnd:HWND,key:u16) -> bool {
        let Some(s) = self.editor.session.as_mut() else { return false };
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        let shift = GetKeyState(VK_SHIFT as i32) < 0;
        let movement = |s:&mut Session,to:Position| {
            s.caret = to;
            if !shift { s.anchor = to; }
            s.typing = false;
            s.blink = true;
        };
        match key {
            VK_PROCESSKEY | VK_SHIFT | VK_CONTROL | VK_MENU | VK_CAPITAL | VK_HANGUL | VK_HANJA | VK_LWIN | VK_RWIN | VK_TAB | 0x90 | 0x91 => {}
            VK_ESCAPE => { self.finish_inline(hwnd,false); }
            VK_RETURN if ctrl || !s.multiline => { self.finish_inline(hwnd,true); }
            VK_RETURN => self.session_edit(hwnd,false,|s| s.insert("\n")),
            VK_BACK | VK_DELETE => self.session_edit(hwnd,false,|s| {
                if !s.delete_selection() {
                    s.anchor = s.step(s.caret,key==VK_DELETE,ctrl);
                    s.delete_selection();
                }
            }),
            VK_LEFT | VK_RIGHT => {
                let (a,b) = s.ordered();
                let to = if a!=b && !shift { if key==VK_LEFT {a} else {b} } else { s.step(s.caret,key==VK_RIGHT,ctrl) };
                movement(s,to);
            }
            VK_UP | VK_DOWN => {
                let (l,c) = s.caret;
                let target = if key==VK_UP { l.checked_sub(1) } else { Some(l+1).filter(|&t| t < s.lines.len()) };
                let to = match target {
                    Some(t) if t < s.carets.len() => (t,s.carets[t].hit(s.carets[l].x(c)).min(s.lines[t].len())),
                    Some(t) => (t,c.min(s.lines[t].len())),
                    None => if key==VK_UP {(l,0)} else {(l,s.lines[l].len())},
                };
                movement(s,to);
            }
            VK_HOME => { let to = if ctrl {(0,0)} else {(s.caret.0,0)}; movement(s,to); }
            VK_END => {
                let l = if ctrl {s.lines.len()-1} else {s.caret.0};
                let to = (l,s.lines[l].len());
                movement(s,to);
            }
            0x41 if ctrl => { s.select_all(); s.typing = false; }
            0x43 | 0x58 if ctrl => {
                let text = s.selected();
                if !text.is_empty() {
                    set_clipboard_unicode_text(hwnd,&text);
                    if key==0x58 { self.session_edit(hwnd,false,|s| { s.delete_selection(); }); }
                }
            }
            0x56 if ctrl => {
                if let Some(text) = get_clipboard_unicode_text(hwnd) { self.session_edit(hwnd,false,|s| s.insert(&text)); }
            }
            0x5A | 0x59 if ctrl => {
                let redo = key==0x59;
                let now = s.snapshot();
                let (from,to) = if redo {(&mut s.redo,&mut s.undo)} else {(&mut s.undo,&mut s.redo)};
                if let Some(state) = from.pop() {
                    to.push(now);
                    s.restore(state);
                    s.typing = false;
                    if let Err(e) = s.layout() { self.status_msg = Some(e); }
                    self.rerender(hwnd);
                }
            }
            0x53 if ctrl => {
                if self.finish_inline(hwnd,true) { handle_menu_command(hwnd,IDM_FILE_SAVE,self); }
            }
            // Letters, digits, space, punctuation and the numeric keypad arrive
            // again as WM_CHAR; let them through instead of ending the edit.
            _ if !ctrl && GetKeyState(VK_MENU as i32) >= 0
                && (MapVirtualKeyW(key as u32,2) != 0 || (0x60..=0x6F).contains(&key)) => return true,
            _ => return !self.finish_inline(hwnd,true),
        }
        self.sync_panel();
        InvalidateRect(hwnd,null(),0);
        true
    }

    pub(crate) unsafe fn session_char(&mut self,hwnd:HWND,ch:u32) -> bool {
        if self.editor.session.is_none() { return false; }
        let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
        if let Some(c) = char::from_u32(ch).filter(|c| !c.is_control() && !ctrl) {
            self.session_edit(hwnd,true,|s| s.insert(&c.to_string()));
        }
        true
    }

    unsafe fn place_ime(&self,context:Handle) {
        let Some(s) = self.editor.session.as_ref() else { return };
        let Some(area) = self.session_area() else { return };
        let (l,c) = s.shown_caret();
        let Some(caret) = s.carets.get(l) else { return };
        let r = self.session_rect(area,Bounds { left:caret.x(c), top:caret.top, right:caret.x(c), bottom:caret.bottom });
        let form = CANDIDATEFORM { dwIndex:0, dwStyle:0x40, ptCurrentPos:POINT { x:r.left, y:r.bottom+2 }, rcArea:zeroed() };
        ImmSetCandidateWindow(context,&form);
    }

    /// IME messages while editing: the syllable being composed is drawn in place.
    pub(crate) unsafe fn session_ime(&mut self,hwnd:HWND,msg:u32,wparam:WPARAM,lparam:LPARAM) -> Option<LRESULT> {
        self.editor.session.as_ref()?;
        match msg {
            0x0281 => Some(DefWindowProcW(hwnd,msg,wparam,lparam & !(0x80000000u32 as isize))),
            0x010D => {
                self.session_edit(hwnd,false,|s| { s.delete_selection(); s.composition.clear(); });
                let context = ImmGetContext(hwnd);
                if !context.is_null() { self.place_ime(context); ImmReleaseContext(hwnd,context); }
                Some(0)
            }
            0x010F => {
                let context = ImmGetContext(hwnd);
                if context.is_null() { return Some(0); }
                let read = |index:u32| {
                    let bytes = ImmGetCompositionStringW(context,index,null_mut(),0);
                    if bytes <= 0 { return String::new(); }
                    let mut buffer = vec![0u16;(bytes as usize+1)/2];
                    let copied = ImmGetCompositionStringW(context,index,buffer.as_mut_ptr() as _,bytes as u32);
                    if copied <= 0 { String::new() } else { String::from_utf16_lossy(&buffer[..(copied as usize/2).min(buffer.len())]) }
                };
                let result = (lparam & 0x0800 != 0).then(|| read(0x0800));
                let pending = if lparam & 0x0008 != 0 { read(0x0008) } else { String::new() };
                self.session_edit(hwnd,true,|s| {
                    s.composition.clear();
                    if let Some(text) = &result { s.insert(text); }
                    s.composition = pending;
                });
                // A syllable the fonts cannot draw is dropped by session_edit; keep the IME in step.
                if self.editor.session.as_ref().is_some_and(|s| s.composition.is_empty()) && lparam & 0x0008 != 0 {
                    ImmNotifyIME(context,NI_COMPOSITIONSTR,CPS_CANCEL,0);
                }
                self.place_ime(context);
                ImmReleaseContext(hwnd,context);
                Some(0)
            }
            0x010E => {
                if let Some(s) = self.editor.session.as_mut() {
                    if !s.composition.is_empty() {
                        s.composition.clear();
                        let _ = s.layout();
                        self.rerender(hwnd);
                    }
                }
                Some(0)
            }
            _ => None,
        }
    }

    /// Box, handles, selection, caret and the IME syllable over the previewed page.
    pub(crate) unsafe fn draw_session(&self,dc:Handle) {
        let Some(s) = self.editor.session.as_ref() else { return };
        let Some(area) = self.session_area() else { return };
        let Some((frame,handle)) = self.session_frame() else { return };
        let saved = SaveDC(dc);
        IntersectClipRect(dc,self.last_draw_x+area.left,self.last_draw_y+area.top-toolbar_scale(26,self.window_dpi),
            self.last_draw_x+area.right,self.last_draw_y+area.bottom);
        // Turned text has no upright caret to show.
        let moving = matches!(s.drag,Some(Drag::Move { .. })) || !s.format.upright();
        // Selection: a light tint that keeps the glyphs readable.
        let (a,b) = s.ordered();
        if a != b && !moving {
            let brush = CreateSolidBrush(0x00ffd9a8);
            let old_brush = SelectObject(dc,brush);
            let old_pen = SelectObject(dc,GetStockObject(NULL_PEN));
            let old_rop = SetROP2(dc,R2_MASKPEN);
            for l in a.0..=b.0.min(s.carets.len()-1) {
                let c = &s.carets[l];
                let (from,to) = (if l==a.0 {a.1} else {0},if l==b.0 {b.1} else {s.lines[l].len()});
                let mut right = c.x(to);
                if l < b.0 { right += (c.bottom-c.top)*0.25*f64::from(area.bottom-area.top)/f64::from((area.right-area.left).max(1)); }
                let r = self.session_rect(area,Bounds { left:c.x(from), top:c.top, right, bottom:c.bottom });
                Rectangle(dc,r.left,r.top,r.right+1,r.bottom+1);
            }
            SetROP2(dc,old_rop);
            SelectObject(dc,old_pen);
            SelectObject(dc,old_brush);
            DeleteObject(brush);
        }
        let blue = 0x00d47800;
        draw_thumbnail_outline(dc,frame,blue,1);
        // Corner handles.
        let white = CreateSolidBrush(0x00ffffff);
        let fill = CreateSolidBrush(blue);
        let k = toolbar_scale(3,self.window_dpi);
        for x in [frame.left,frame.right] {
            for y in [frame.top,frame.bottom] {
                let r = RECT { left:x-k, top:y-k, right:x+k+1, bottom:y+k+1 };
                FillRect(dc,&r,fill);
                FillRect(dc,&RECT { left:r.left+1, top:r.top+1, right:r.right-1, bottom:r.bottom-1 },white);
            }
        }
        // Move handle: a round grip with four arrows, joined to the box.
        let mid = (handle.left+handle.right)/2;
        let cy = (handle.top+handle.bottom)/2;
        FillRect(dc,&RECT { left:mid, top:handle.bottom, right:mid+1, bottom:frame.top },fill);
        let old_brush = SelectObject(dc,fill);
        let old_pen = SelectObject(dc,GetStockObject(NULL_PEN));
        Ellipse(dc,handle.left,handle.top,handle.right+1,handle.bottom+1);
        SelectObject(dc,old_pen);
        SelectObject(dc,old_brush);
        let arm = (handle.right-handle.left)/2-toolbar_scale(3,self.window_dpi);
        FillRect(dc,&RECT { left:mid-arm, top:cy, right:mid+arm+1, bottom:cy+1 },white);
        FillRect(dc,&RECT { left:mid, top:cy-arm, right:mid+1, bottom:cy+arm+1 },white);
        for (dx,dy) in [(-1,0),(1,0),(0,-1),(0,1)] {
            for t in 1..=2 {
                let (x,y) = (mid+dx*(arm-t),cy+dy*(arm-t));
                FillRect(dc,&RECT { left:x-t*dy.abs(), top:y-t*dx.abs(), right:x+t*dy.abs()+1, bottom:y+t*dx.abs()+1 },white);
            }
        }
        DeleteObject(white);
        DeleteObject(fill);
        if !moving {
            let (l,c) = s.shown_caret();
            if let Some(caret) = s.carets.get(l) {
                // The syllable being composed is underlined.
                if !s.composition.is_empty() {
                    let start = c-s.composition.chars().count();
                    let r = self.session_rect(area,Bounds { left:caret.x(start), top:caret.bottom, right:caret.x(c), bottom:caret.bottom });
                    let pen = CreateSolidBrush(0x00000000);
                    FillRect(dc,&RECT { left:r.left, top:r.top, right:r.right.max(r.left+1), bottom:r.top+toolbar_scale(2,self.window_dpi) },pen);
                    DeleteObject(pen);
                }
                if s.blink && self.window_focused {
                    let x = caret.x(c);
                    let r = self.session_rect(area,Bounds { left:x, top:caret.top, right:x, bottom:caret.bottom });
                    let w = toolbar_scale(1,self.window_dpi).max(1);
                    let brush = CreateSolidBrush(0x00000000);
                    FillRect(dc,&RECT { left:r.left, top:r.top, right:r.right.max(r.left+w)+(w-1).max(0), bottom:r.bottom.max(r.top+w) },brush);
                    DeleteObject(brush);
                }
            }
        }
        RestoreDC(dc,saved);
    }
}
