//! Removes and moves text by editing a page's original content stream in place.
//!
//! PDFium rewrites a whole content stream as soon as one object in it changes. That
//! rewrite drops text drawn with Type3 fonts and writes the stroke width of scaled,
//! stroked ("bold") text without its scale, so untouched text elsewhere on the page
//! is damaged. Here every operator outside the edited text stays byte-for-byte intact.
//!
//! Text objects are addressed by ordinal: PDFium creates one text object per show
//! operator that draws at least one non-empty string after a font was set, in stream
//! order, so the n-th such operator is the n-th text object on the page.
use std::collections::{HashMap, HashSet};

pub(super) type Matrix = [f64; 6];
const IDENTITY: Matrix = [1., 0., 0., 1., 0., 0.];
// Decoded content larger than this is refused rather than risking memory exhaustion.
const LIMIT: usize = 256 << 20;

fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    [a[0]*b[0] + a[1]*b[2], a[0]*b[1] + a[1]*b[3],
     a[2]*b[0] + a[3]*b[2], a[2]*b[1] + a[3]*b[3],
     a[4]*b[0] + a[5]*b[2] + b[4], a[4]*b[1] + a[5]*b[3] + b[5]]
}
fn translate(x: f64, y: f64) -> Matrix { [1., 0., 0., 1., x, y] }

#[derive(Default)]
pub(super) struct Plan {
    /// Text ordinals to delete.
    pub remove: HashSet<usize>,
    /// Text ordinals to move, by a distance in default user space (page coordinates).
    pub shift: HashMap<usize, (f64, f64)>,
    /// Number of text objects PDFium reports for the page; guards the ordinal mapping.
    pub text_count: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Num(f64), Str { empty: bool }, Open, Close, Operand, Op }
#[derive(Clone, Copy, Debug)]
struct Token { start: usize, end: usize, kind: Kind }

fn is_space(c: u8) -> bool { matches!(c, 0 | 9 | 10 | 12 | 13 | 32) }
fn is_delim(c: u8) -> bool { matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%') }

struct Lexer<'a> { s: &'a [u8], i: usize }
impl Lexer<'_> {
    fn word_end(&self, mut i: usize) -> usize {
        while i < self.s.len() && !is_space(self.s[i]) && !is_delim(self.s[i]) { i += 1; }
        i
    }
    fn next(&mut self) -> Option<Token> {
        let s = self.s;
        loop {
            while self.i < s.len() && is_space(s[self.i]) { self.i += 1; }
            if self.i < s.len() && s[self.i] == b'%' {
                while self.i < s.len() && !matches!(s[self.i], b'\r' | b'\n') { self.i += 1; }
                continue;
            }
            break;
        }
        let start = self.i;
        let c = *s.get(start)?;
        let (end, kind) = match c {
            b'(' => {
                let (mut i, mut depth) = (start + 1, 1);
                while i < s.len() && depth > 0 {
                    match s[i] { b'\\' => i += 1, b'(' => depth += 1, b')' => depth -= 1, _ => {} }
                    i += 1;
                }
                (i, Kind::Str { empty: i == start + 2 })
            }
            b'<' if s.get(start + 1) == Some(&b'<') => (start + 2, Kind::Operand),
            b'>' if s.get(start + 1) == Some(&b'>') => (start + 2, Kind::Operand),
            b'<' => {
                let close = s[start..].iter().position(|&b| b == b'>').map_or(s.len(), |p| start + p + 1);
                let empty = s[start + 1..close.saturating_sub(1).max(start + 1)].iter().all(|&b| is_space(b));
                (close, Kind::Str { empty })
            }
            b'[' => (start + 1, Kind::Open),
            b']' => (start + 1, Kind::Close),
            b'{' | b'}' | b')' | b'>' => (start + 1, Kind::Operand),
            b'/' => (self.word_end(start + 1), Kind::Operand),
            _ => {
                let end = self.word_end(start).max(start + 1);
                let word = &s[start..end];
                let kind = if let Some(n) = std::str::from_utf8(word).ok().and_then(|w| w.parse::<f64>().ok()) {
                    Kind::Num(n)
                } else if matches!(c, b'0'..=b'9' | b'+' | b'-' | b'.') || matches!(word, b"true" | b"false" | b"null") {
                    Kind::Operand
                } else { Kind::Op };
                (end, kind)
            }
        };
        self.i = end;
        // Inline image data is binary; skip to the EI that closes it.
        if kind == Kind::Op && &s[start..end] == b"ID" {
            let mut i = end + 1;
            while i + 1 < s.len() {
                if &s[i..i + 2] == b"EI" && is_space(s[i - 1]) && s.get(i + 2).is_none_or(|&b| is_space(b) || is_delim(b)) {
                    break;
                }
                i += 1;
            }
            self.i = (i + 2).min(s.len());
        }
        Some(Token { start, end, kind })
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Show { Plain, Quote, DoubleQuote }

#[derive(Debug)]
struct Event {
    /// Text object ordinal, when this operator creates one.
    ordinal: Option<usize>,
    show: Show,
    start: usize,
    end: usize,
    /// Byte ranges of the aw and ac operands of a `"` operator.
    spacing: Option<((usize, usize), (usize, usize))>,
    /// Text matrix is known (equal to the line matrix) before this operator.
    positioned: bool,
    line_before: Matrix,
    line_after: Matrix,
    ctm: Matrix,
    /// Index of the BT..ET block, or None outside a text object.
    block: Option<usize>,
}

struct Walk { events: Vec<Event>, texts: usize }

fn walk(s: &[u8]) -> Walk {
    struct State { ctm: Matrix, leading: f64, font: bool }
    let mut state = State { ctm: IDENTITY, leading: 0., font: false };
    let mut saved: Vec<State> = Vec::new();
    let (mut line, mut positioned, mut block, mut blocks) = (IDENTITY, true, None, 0);
    let mut events = Vec::new();
    let mut texts = 0;
    let mut operands: Vec<Token> = Vec::new();
    let mut lexer = Lexer { s, i: 0 };
    while let Some(token) = lexer.next() {
        if token.kind != Kind::Op { operands.push(token); continue; }
        let nums: Vec<f64> = operands.iter().filter_map(|t| if let Kind::Num(n) = t.kind { Some(n) } else { None }).collect();
        let last = |n: usize| (nums.len() >= n).then(|| &nums[nums.len() - n..]);
        let op = &s[token.start..token.end];
        let begin = operands.first().map_or(token.start, |t| t.start);
        match op {
            b"q" => saved.push(State { ..state }),
            b"Q" => if let Some(previous) = saved.pop() { state = previous; },
            b"cm" => if let Some(m) = last(6) {
                state.ctm = mul(&[m[0], m[1], m[2], m[3], m[4], m[5]], &state.ctm);
            },
            b"BT" => { line = IDENTITY; positioned = true; block = Some(blocks); blocks += 1; }
            b"ET" => block = None,
            b"Tf" => state.font = true,
            b"TL" => if let Some(v) = last(1) { state.leading = v[0]; },
            b"Tm" => if let Some(m) = last(6) { line = [m[0], m[1], m[2], m[3], m[4], m[5]]; positioned = true; },
            b"Td" | b"TD" => if let Some(v) = last(2) {
                if op == b"TD" { state.leading = -v[1]; }
                line = mul(&translate(v[0], v[1]), &line);
                positioned = true;
            },
            b"T*" => { line = mul(&translate(0., -state.leading), &line); positioned = true; }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                let show = match op { b"'" => Show::Quote, b"\"" => Show::DoubleQuote, _ => Show::Plain };
                let visible = operands.iter().any(|t| t.kind == Kind::Str { empty: false });
                // An empty string draws nothing and leaves the text position where it was.
                if show == Show::Plain && !visible && nums.is_empty() { operands.clear(); continue; }
                let line_before = line;
                if show != Show::Plain { line = mul(&translate(0., -state.leading), &line); }
                let ordinal = (visible && state.font).then(|| { texts += 1; texts - 1 });
                let spacing = (show == Show::DoubleQuote && operands.len() >= 3)
                    .then(|| ((operands[0].start, operands[0].end), (operands[1].start, operands[1].end)));
                events.push(Event { ordinal, show, start: begin, end: token.end, spacing,
                    positioned: positioned || show != Show::Plain, line_before, line_after: line,
                    ctm: state.ctm, block });
                positioned = false;
            }
            _ => {}
        }
        operands.clear();
    }
    Walk { events, texts }
}

fn fmt(v: f64) -> String {
    let s = format!("{:.6}", if v.abs() < 5e-7 { 0. } else { v });
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}
fn matrix_op(m: &Matrix, op: &str) -> String {
    format!("{} {} {} {} {} {} {op}", fmt(m[0]), fmt(m[1]), fmt(m[2]), fmt(m[3]), fmt(m[4]), fmt(m[5]))
}

/// Rewrites decoded page content so the planned text is removed or moved.
fn edit(s: &[u8], plan: &Plan) -> Result<Vec<u8>, String> {
    const UNSUPPORTED: &str = "이 글은 원본 구조상 따로 수정할 수 없습니다";
    let walk = walk(s);
    if walk.texts != plan.text_count {
        return Err(format!("페이지 텍스트 구조를 해석할 수 없습니다 ({}/{})", walk.texts, plan.text_count));
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Action { Keep, Remove, Shift((f64, f64)) }
    let action = |e: &Event| match e.ordinal {
        Some(o) if plan.remove.contains(&o) => Action::Remove,
        Some(o) => plan.shift.get(&o).map_or(Action::Keep, |&d| Action::Shift(d)),
        None => Action::Keep,
    };
    let events = &walk.events;
    let actions: Vec<Action> = events.iter().map(action).collect();
    // A show operator that is not positioned starts where the previous one ended,
    // which is unknown here; it must share the previous operator's action.
    for (i, e) in events.iter().enumerate() {
        let follows = i > 0 && events[i - 1].block == e.block && e.block.is_some();
        if !e.positioned && follows && actions[i] != actions[i - 1] { return Err(UNSUPPORTED.into()); }
        if !e.positioned && !follows && actions[i] != Action::Keep { return Err(UNSUPPORTED.into()); }
        if matches!(actions[i], Action::Shift(_)) && e.block.is_none() { return Err(UNSUPPORTED.into()); }
    }
    let mut out = Vec::with_capacity(s.len() + 256);
    let mut copied = 0;
    for (i, e) in events.iter().enumerate() {
        let same_as = |j: usize| events[j].block == e.block && !events[j].positioned && actions[j] == actions[i];
        match actions[i] {
            Action::Keep => {}
            Action::Remove => {
                out.extend_from_slice(&s[copied..e.start]);
                // Quote operators also advance the line and set spacing; keep that effect.
                match (e.show, e.spacing) {
                    (Show::Quote, _) => out.extend_from_slice(b"T*"),
                    (Show::DoubleQuote, Some(((a0, a1), (c0, c1)))) => {
                        out.extend_from_slice(&s[a0..a1]); out.extend_from_slice(b" Tw ");
                        out.extend_from_slice(&s[c0..c1]); out.extend_from_slice(b" Tc T*");
                    }
                    _ => {}
                }
                copied = e.end;
            }
            Action::Shift((dx, dy)) => {
                let m = &e.ctm;
                let det = m[0] * m[3] - m[1] * m[2];
                if det.abs() < 1e-12 { return Err(UNSUPPORTED.into()); }
                // Solve (ux, uy) x [a b; c d] = (dx, dy) for a shift in the current user space.
                let ux = (dx * m[3] - dy * m[2]) / det;
                let uy = (dy * m[0] - dx * m[1]) / det;
                out.extend_from_slice(&s[copied..e.start]);
                if !(i > 0 && same_as(i)) {
                    out.extend_from_slice(format!("\nET\n1 0 0 1 {} {} cm\nBT\n{}\n",
                        fmt(ux), fmt(uy), matrix_op(&e.line_before, "Tm")).as_bytes());
                }
                out.extend_from_slice(&s[e.start..e.end]);
                if !(i + 1 < events.len() && same_as(i + 1)) {
                    out.extend_from_slice(format!("\nET\n1 0 0 1 {} {} cm\nBT\n{}\n",
                        fmt(-ux), fmt(-uy), matrix_op(&e.line_after, "Tm")).as_bytes());
                }
                copied = e.end;
            }
        }
    }
    out.extend_from_slice(&s[copied..]);
    Ok(out)
}

unsafe fn load(pdf: &[u8], page: i32) -> Result<(lopdf::Document, lopdf::ObjectId, Vec<u8>), String> {
    let doc = lopdf::Document::load_mem(pdf).map_err(|e| format!("PDF 구조를 읽을 수 없습니다: {e}"))?;
    if doc.is_encrypted() { return Err("암호화된 문서입니다".into()); }
    let id = *doc.get_pages().get(&(page as u32 + 1)).ok_or("페이지를 찾을 수 없습니다")?;
    let mut content = Vec::new();
    for stream in doc.get_page_contents(id) {
        let data = doc.get_object(stream).and_then(lopdf::Object::as_stream).and_then(|s| {
            if s.dict.has(b"Filter") { s.decompressed_content() } else { Ok(s.content.clone()) }
        }).map_err(|e| format!("페이지 내용을 읽을 수 없습니다: {e}"))?;
        if content.len() + data.len() > LIMIT { return Err("페이지 내용이 너무 큽니다".into()); }
        content.extend_from_slice(&data);
        content.push(b'\n');
    }
    Ok((doc, id, content))
}

/// The current transformation matrix in effect for each text object of a page.
pub(super) unsafe fn text_ctms(pdf: &[u8], page: i32) -> Result<Vec<Matrix>, String> {
    let (_, _, content) = load(pdf, page)?;
    Ok(walk(&content).events.iter().filter(|e| e.ordinal.is_some()).map(|e| e.ctm).collect())
}

/// Applies `plan` to page `page` and returns the rewritten PDF.
pub(super) unsafe fn apply(pdf: &[u8], page: i32, plan: &Plan) -> Result<Vec<u8>, String> {
    let (mut doc, id, content) = load(pdf, page)?;
    let edited = edit(&content, plan)?;
    let mut stream = lopdf::Stream::new(lopdf::Dictionary::new(), edited);
    stream.compress().map_err(|e| format!("페이지 내용 압축 실패: {e}"))?;
    let stream = doc.add_object(stream);
    doc.get_dictionary_mut(id).map_err(|e| e.to_string())?.set("Contents", lopdf::Object::Reference(stream));
    let mut out = Vec::new();
    doc.save_to(&mut out).map_err(|e| format!("PDF 저장 실패: {e}"))?;
    Ok(out)
}

#[test]
fn edits_keep_other_operators_and_text_positions() {
    let src = b"q 2 0 0 2 0 0 cm BT /F1 9 Tf 1 0 0 1 10 20 Tm (a) Tj 0 -5 Td [(b) 3 (c)] TJ (d) Tj ET Q \
        BT /T3 5 Tf 4 4 Td 2 TL (e) ' () Tj ET";
    let w = walk(src);
    assert_eq!(w.texts, 4);
    assert_eq!(w.events.iter().filter_map(|e| e.ordinal).collect::<Vec<_>>(), [0, 1, 2, 3]);
    let mut plan = Plan { text_count: 4, ..Plan::default() };
    plan.remove.insert(0);
    plan.shift.insert(3, (4., 6.));
    let out = String::from_utf8(edit(src, &plan).unwrap()).unwrap();
    assert!(!out.contains("(a) Tj") && out.contains("[(b) 3 (c)] TJ (d) Tj"));
    assert!(out.contains("ET\n1 0 0 1 4 6 cm\nBT\n1 0 0 1 4 4 Tm\n(e) '\nET\n1 0 0 1 -4 -6 cm\nBT\n1 0 0 1 4 2 Tm"));
    // The unpositioned (d) depends on where (b c) ended.
    let mut plan = Plan { text_count: 4, ..Plan::default() };
    plan.remove.insert(1);
    assert!(edit(src, &plan).is_err());
    plan.remove.insert(2);
    assert!(edit(src, &plan).is_ok());
    // A shift in a scaled space is divided by the scale.
    let mut plan = Plan { text_count: 4, ..Plan::default() };
    plan.shift.insert(0, (4., 6.));
    let out = String::from_utf8(edit(src, &plan).unwrap()).unwrap();
    assert!(out.contains("1 0 0 1 2 3 cm\nBT\n1 0 0 1 10 20 Tm\n(a) Tj\nET\n1 0 0 1 -2 -3 cm\nBT\n1 0 0 1 10 20 Tm"));
}
