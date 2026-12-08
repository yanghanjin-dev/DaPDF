//! Formatting chosen in the properties panel: marks on characters and the layout and
//! transform of the whole edited box.
use super::*;
use std::rc::Rc;

/// Changes to one character's look. Unset fields keep the original line's style.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Mark {
    /// Installed font family.
    pub font: Option<Rc<str>>,
    /// Size in points as shown on the page.
    pub size: Option<f32>,
    /// 0xRRGGBB.
    pub color: Option<u32>,
    pub bold: Option<bool>,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// 1 superscript, -1 subscript.
    pub script: i8,
}

impl Mark {
    pub fn plain(&self) -> bool { *self == Mark::default() }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Align { Left, Center, Right, Justify }

/// Layout and transform of the whole box.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Format {
    pub align: Option<Align>,
    /// Distance between baselines as a multiple of the first line's font size.
    pub line: Option<f64>,
    /// Points added before each paragraph after the first.
    pub paragraph: f64,
    /// Points between characters.
    pub tracking: Option<f64>,
    /// Width and height factors, from the top-left corner of the box.
    pub scale: Option<(f64,f64)>,
    /// Clockwise quarter turns about the centre of the box.
    pub turns: u8,
    /// Mirrored left-right and top-bottom, before the turns.
    pub flip: (bool,bool),
}

impl Format {
    pub fn plain(&self) -> bool { *self == Format::default() }
    /// Only moves, scales or mirrors along the axes, so carets stay horizontal.
    pub fn upright(&self) -> bool { self.turns % 2 == 0 }
}

/// New text of a block with its marks (one per character) and box format.
#[derive(Clone, Default, PartialEq, Debug)]
pub(crate) struct Edit { pub text: String, pub marks: Vec<Vec<Mark>>, pub format: Format }

impl From<String> for Edit {
    fn from(text: String) -> Self { Edit { text, ..Edit::default() } }
}
impl From<&str> for Edit {
    fn from(text: &str) -> Self { text.to_owned().into() }
}

impl Edit {
    pub fn lines(&self) -> Vec<String> { self.text.lines().map(str::to_owned).collect() }
    pub fn styled(&self) -> bool { !self.format.plain() || self.marks.iter().flatten().any(|m| !m.plain()) }
}

/// Which lines of `block` stay as drawn: same text, no marks and a plain format.
pub(super) fn kept(block:&Block,lines:&[String],marks:&[Vec<Mark>],format:&Format) -> Vec<bool> {
    block.lines.iter().enumerate().map(|(i,l)| format.plain() && lines.get(i)==Some(&l.text)
        && marks.get(i).is_none_or(|m| m.iter().all(Mark::plain))).collect()
}

/// A line starts a paragraph when it is indented or starts with a bullet.
pub(super) fn starts_paragraph(line:&str) -> bool {
    line.starts_with(|c:char| c.is_whitespace() || "▸▶▷►•◦·○●□■◆◇※-*".contains(c))
}

type Affine = [f64;6];

fn apply(m:&Affine,x:f64,y:f64) -> (f64,f64) { (m[0]*x+m[2]*y+m[4],m[1]*x+m[3]*y+m[5]) }

/// The box's scale, flips and turns as a map of page coordinates and of displayed ones.
pub(super) struct Frame { page:Affine, displayed:Affine, wl:f64, hl:f64, pub identity:bool }

impl Frame {
    /// `bounds` is the box in displayed units (0..1 from the top-left corner).
    pub unsafe fn new(page:&Page,bounds:Bounds,format:&Format) -> Self {
        let o = page.to_page(0.,0.);
        let x = { let p = page.to_page(1.,0.); (p.0-o.0,p.1-o.1) };
        let y = { let p = page.to_page(0.,1.); (p.0-o.0,p.1-o.1) };
        let (wl,hl) = (x.0.hypot(x.1).max(1e-9),y.0.hypot(y.1).max(1e-9));
        let identity = format.scale.is_none_or(|s| s==(1.,1.)) && format.turns%4==0 && format.flip==(false,false);
        if identity { return Self { page:[1.,0.,0.,1.,0.,0.], displayed:[1.,0.,0.,1.,0.,0.], wl, hl, identity } }
        // In displayed points (y down): scale from the top-left corner, then mirror and
        // turn about the centre of the scaled box.
        let (sx,sy) = format.scale.unwrap_or((1.,1.));
        let tl = (bounds.left*wl,bounds.top*hl);
        let centre = (tl.0+sx*(bounds.right-bounds.left)*wl/2.,tl.1+sy*(bounds.bottom-bounds.top)*hl/2.);
        let mut r = [if format.flip.0 {-1.} else {1.},0.,0.,if format.flip.1 {-1.} else {1.}];
        for _ in 0..format.turns%4 {
            // Clockwise on screen: right becomes down. (x,y) -> (-y,x)
            r = [-r[1],r[0],-r[3],r[2]];
        }
        let l = [r[0]*sx,r[1]*sx,r[2]*sy,r[3]*sy];
        // p' = C + R(TL + S(p-TL) - C) = L p + C + R(TL - S TL - C)
        let k = (tl.0-sx*tl.0-centre.0,tl.1-sy*tl.1-centre.1);
        let t = (centre.0+r[0]*k.0+r[2]*k.1,centre.1+r[1]*k.0+r[3]*k.1);
        let d:Affine = [l[0],l[1],l[2],l[3],t.0,t.1];
        // Page: q = O + P p, with P's columns the unit page vectors of displayed x and y.
        let p = [x.0/wl,x.1/wl,y.0/hl,y.1/hl];
        let pt = [p[0],p[2],p[1],p[3]];
        let mul = |a:[f64;4],b:[f64;4]| [a[0]*b[0]+a[2]*b[1],a[1]*b[0]+a[3]*b[1],a[0]*b[2]+a[2]*b[3],a[1]*b[2]+a[3]*b[3]];
        let g = mul(mul(p,[d[0],d[1],d[2],d[3]]),pt);
        let pt_t = (p[0]*t.0+p[2]*t.1,p[1]*t.0+p[3]*t.1);
        let go = (g[0]*o.0+g[2]*o.1,g[1]*o.0+g[3]*o.1);
        let page_map = [g[0],g[1],g[2],g[3],o.0+pt_t.0-go.0,o.1+pt_t.1-go.1];
        Self { page:page_map, displayed:d, wl, hl, identity }
    }

    /// Applies the frame after an object's own placement.
    pub unsafe fn transform(&self,obj:Handle) {
        if self.identity { return; }
        let m = self.page;
        FPDFPageObj_Transform(obj,m[0],m[1],m[2],m[3],m[4],m[5]);
    }

    /// A displayed position (0..1) moved by the frame.
    pub fn displayed(&self,x:f64,y:f64) -> (f64,f64) {
        if self.identity { return (x,y); }
        let (px,py) = apply(&self.displayed,x*self.wl,y*self.hl);
        (px/self.wl,py/self.hl)
    }

    /// Bounds of a displayed rectangle moved by the frame.
    pub fn bounds(&self,b:Bounds) -> Bounds {
        let corners = [(b.left,b.top),(b.right,b.top),(b.left,b.bottom),(b.right,b.bottom)].map(|(x,y)| self.displayed(x,y));
        let xs = corners.map(|c| c.0);
        let ys = corners.map(|c| c.1);
        let min = |v:[f64;4]| v.into_iter().fold(f64::MAX,f64::min);
        let max = |v:[f64;4]| v.into_iter().fold(f64::MIN,f64::max);
        Bounds { left:min(xs), top:min(ys), right:max(xs), bottom:max(ys) }
    }

    /// Displayed points per displayed unit across and down.
    pub fn units(&self) -> (f64,f64) { (self.wl,self.hl) }
}

#[cfg(test)]
pub(super) unsafe fn check_frames() {
    {
        let doc = annotations::PdfDocument::from_bytes(&std::fs::read("test-한글.pdf").unwrap()).unwrap();
        let page = Page::load(doc.0,0).unwrap();
        let b = Bounds { left:0.2, top:0.2, right:0.4, bottom:0.3 };
        let turn = Frame::new(&page,b,&Format { turns:1, ..Format::default() });
        let (cx,cy) = turn.displayed(0.3,0.25);
        assert!((cx-0.3).abs()<1e-9 && (cy-0.25).abs()<1e-9, "centre stays");
        let moved = turn.bounds(b);
        // A quarter turn swaps the box's width and height in points.
        let (wl,hl) = turn.units();
        assert!(((moved.right-moved.left)*wl-(b.bottom-b.top)*hl).abs()<1e-6);
        let mirror = Frame::new(&page,b,&Format { flip:(true,false), ..Format::default() });
        let (lx,_) = mirror.displayed(b.left,b.top);
        assert!((lx-b.right).abs()<1e-9);
        let scale = Frame::new(&page,b,&Format { scale:Some((2.,1.)), ..Format::default() });
        let tl = scale.displayed(b.left,b.top);
        assert!((tl.0-b.left).abs()<1e-9 && (tl.1-b.top).abs()<1e-9);
        assert!((scale.displayed(b.right,b.top).0-(b.left+2.*(b.right-b.left))).abs()<1e-9);
        // The page map agrees with the displayed one.
        let (px,py) = page.to_page(b.right,b.bottom);
        let q = apply(&turn.page,px,py);
        let d = page.to_displayed(q.0,q.1);
        let e = turn.displayed(b.right,b.bottom);
        assert!((d.0-e.0).abs()<1e-6 && (d.1-e.1).abs()<1e-6);
    }
}
