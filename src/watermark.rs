use super::*;
use std::sync::Arc;
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, PartialEq)]
pub(super) struct Image { pub width: i32, pub height: i32, pub pixels: Vec<u8> }
#[derive(Clone, PartialEq)]
pub(super) struct Settings {
    pub font: String, pub size: f64, pub color: u32, pub bold: bool, pub italic: bool, pub underline: bool,
    pub page_ratio: bool, pub ratio: f64, pub anchor: usize, pub x_cm: f64, pub y_cm: f64,
    pub tile: bool, pub gap_x: f64, pub gap_y: f64, pub angle: f64, pub opacity: f64, pub behind: bool,
    pub file: String, pub use_file: bool, pub image: Option<Arc<Image>>,
}
impl Default for Settings {
    fn default() -> Self { Self {font:"맑은 고딕".into(),size:24.0,color:0,bold:false,italic:false,underline:false,
        page_ratio:true,ratio:50.0,anchor:4,x_cm:0.0,y_cm:0.0,tile:false,gap_x:2.0,gap_y:2.0,
        angle:45.0,opacity:20.0,behind:false,file:String::new(),use_file:false,image:None} }
}
impl Settings {
    pub fn load_image(&mut self) -> Result<(),String> {
        self.image = None;
        if self.file.to_lowercase().ends_with(".pdf") {
            let bytes=fs::read(&self.file).map_err(|e|e.to_string())?;
            unsafe {
                let doc=annotations::PdfDocument::from_bytes(&bytes)?;
                let page=FPDF_LoadPage(doc.0,0); if page.is_null(){return Err("PDF 첫 페이지를 열 수 없습니다".into());}
                let pw=FPDF_GetPageWidth(page);let ph=FPDF_GetPageHeight(page);let scale=1024.0/pw.max(ph).max(1.0);
                let (w,h)=((pw*scale).round().max(1.0) as i32,(ph*scale).round().max(1.0) as i32);
                let bitmap=FPDFBitmap_Create(w,h,1);if bitmap.is_null(){FPDF_ClosePage(page);return Err("이미지 메모리 부족".into());}
                FPDFBitmap_FillRect(bitmap,0,0,w,h,0);FPDF_RenderPageBitmap(bitmap,page,0,0,w,h,0,FPDF_ANNOT);
                let mut pixels=vec![0;w as usize*h as usize*4];let stride=FPDFBitmap_GetStride(bitmap) as usize;
                for y in 0..h as usize {copy_nonoverlapping(FPDFBitmap_GetBuffer(bitmap).add(y*stride),pixels.as_mut_ptr().add(y*w as usize*4),w as usize*4);}
                FPDFBitmap_Destroy(bitmap);FPDF_ClosePage(page);
                self.image=Some(Arc::new(Image {width:w,height:h,pixels}));
            }
        } else {
            let image=unsafe {load_image_from_file(&self.file,false)}.ok_or("이미지를 열 수 없습니다. PNG/JPG/BMP 또는 PDF를 선택하세요.")?;
            self.image=Some(Arc::new(Image {width:image.width,height:image.height,pixels:image.raw_bgra}));
        }
        Ok(())
    }
}

pub(super) unsafe fn text_stamp(text:&str,s:&Settings,scale:f64)->Option<Image> {
    if text.trim().is_empty(){return None;}
    let dc=CreateCompatibleDC(null_mut());if dc.is_null(){return None;}
    let font=CreateFontW(-(s.size*scale).round().clamp(1.0,1024.0) as i32,0,0,0,if s.bold {700}else{400},s.italic as u32,s.underline as u32,0,1,0,0,4,0,to_wstring(&s.font).as_ptr());
    if font.is_null(){DeleteDC(dc);return None;}
    let old_font=SelectObject(dc,font);let text=to_wstring(text);let mut rect:RECT=zeroed();
    DrawTextW(dc,text.as_ptr(),(text.len()-1) as i32,&mut rect,DT_CALCRECT|DT_NOPREFIX);
    let (w,h)=((rect.right+8).clamp(1,4096),(rect.bottom+8).clamp(1,4096));
    let mut info:BITMAPINFO=zeroed();info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth=w;info.bmiHeader.biHeight=-h;info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;info.bmiHeader.biCompression=BI_RGB;
    let mut bits:*mut c_void=null_mut();let bitmap=CreateDIBSection(dc,&info,DIB_RGB_COLORS,&mut bits,null_mut(),0);
    if bitmap.is_null(){SelectObject(dc,old_font);DeleteObject(font);DeleteDC(dc);return None;}
    let old_bm=SelectObject(dc,bitmap);std::ptr::write_bytes(bits,0,w as usize*h as usize*4);
    SetBkMode(dc,TRANSPARENT as i32);SetTextColor(dc,0xffffff);
    let mut bounds=RECT{left:4,top:4,right:w,bottom:h};DrawTextW(dc,text.as_ptr(),(text.len()-1) as i32,&mut bounds,DT_NOPREFIX);
    GdiFlush();let mut pixels=std::slice::from_raw_parts(bits as *const u8,w as usize*h as usize*4).to_vec();
    for pixel in pixels.chunks_exact_mut(4){let alpha=pixel[0].max(pixel[1]).max(pixel[2]);pixel[0]=((s.color>>16)&255) as u8;pixel[1]=((s.color>>8)&255) as u8;pixel[2]=(s.color&255) as u8;pixel[3]=alpha;}
    SelectObject(dc,old_bm);SelectObject(dc,old_font);DeleteObject(bitmap);DeleteObject(font);DeleteDC(dc);
    Some(Image{width:w,height:h,pixels})
}

// Same compositor is used by the live document and the settings preview.
pub(super) unsafe fn paint(pixels:&mut [u8],w:i32,h:i32,stride:usize,page_width_points:f64,text:&str,s:&Settings) {
    if w<=0||h<=0||pixels.len()<stride*h as usize||s.opacity<=0.0{return;}
    let scale=w as f64/page_width_points.max(1.0);
    let stamp=if s.use_file {match s.image.as_ref(){Some(image)=>image.as_ref().clone(),None=>return}}
        else {match text_stamp(text,s,scale){Some(image)=>image,None=>return}};
    let factor=if s.page_ratio {(w as f64*s.ratio/100.0)/stamp.width as f64}
        else if s.use_file {s.size*scale/stamp.height as f64} else {1.0};
    let sw=stamp.width as f64*factor;let sh=stamp.height as f64*factor;
    let angle=s.angle.to_radians();let (sin,cos)=angle.sin_cos();
    let bw=(sw*cos.abs()+sh*sin.abs()).ceil().max(1.0);let bh=(sw*sin.abs()+sh*cos.abs()).ceil().max(1.0);
    let dx=s.x_cm*72.0/2.54*scale;let dy=s.y_cm*72.0/2.54*scale;
    let draw=|pixels:&mut [u8],cx:f64,cy:f64| {
        let x0=(cx-bw/2.0).floor().max(0.0) as i32;let x1=(cx+bw/2.0).ceil().min(w as f64) as i32;
        let y0=(cy-bh/2.0).floor().max(0.0) as i32;let y1=(cy+bh/2.0).ceil().min(h as f64) as i32;
        for y in y0..y1 {for x in x0..x1 {
            let rx=x as f64+0.5-cx;let ry=y as f64+0.5-cy;
            let sx=((rx*cos-ry*sin)/factor+stamp.width as f64/2.0).floor() as i32;
            let sy=((rx*sin+ry*cos)/factor+stamp.height as f64/2.0).floor() as i32;
            if sx<0||sy<0||sx>=stamp.width||sy>=stamp.height{continue;}
            let p=((sy*stamp.width+sx)*4) as usize;let d=y as usize*stride+x as usize*4;
            let a=stamp.pixels[p+3] as f64/255.0*(s.opacity/100.0).clamp(0.0,1.0);
            // Source-over also works on the transparent bitmap used for saving.
            let under=pixels[d+3] as f64/255.0*(1.0-a);let out=a+under;
            if out<=0.0{continue;}
            for c in 0..3 {pixels[d+c]=((stamp.pixels[p+c] as f64*a+pixels[d+c] as f64*under)/out).round() as u8;}
            pixels[d+3]=(out*255.0).round() as u8;
        }}
    };
    if s.tile {
        let step_x=(bw+s.gap_x*72.0/2.54*scale).max(12.0);let step_y=(bh+s.gap_y*72.0/2.54*scale).max(12.0);
        let mut y=dy.rem_euclid(step_y)-step_y;let mut count=0;
        while y<h as f64+bh && count<20000 {let mut x=dx.rem_euclid(step_x)-step_x;while x<w as f64+bw && count<20000 {draw(pixels,x,y);x+=step_x;count+=1;}y+=step_y;}
    } else {
        let col=s.anchor%3;let row=s.anchor/3;
        let cx=match col {0=>bw/2.0,2=>w as f64-bw/2.0,_=>w as f64/2.0}+dx;
        let cy=match row {0=>bh/2.0,2=>h as f64-bh/2.0,_=>h as f64/2.0}+dy;
        draw(pixels,cx,cy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raster_opacity_rotation_tiling_and_font_are_effective() {
        let base=vec![255u8;300*420*4];
        let mut s=Settings::default();
        let mut transparent=base.clone();s.opacity=0.;
        unsafe {paint(&mut transparent,300,420,1200,595.,"워터마크",&s);}
        assert_eq!(transparent,base);
        s.opacity=100.;s.angle=0.;
        let mut flat=base.clone();unsafe {paint(&mut flat,300,420,1200,595.,"워터마크",&s);}
        assert!(flat.chunks_exact(4).any(|p|p[0]<128));
        s.angle=45.;let mut rotated=base.clone();unsafe {paint(&mut rotated,300,420,1200,595.,"워터마크",&s);}
        assert_ne!(flat,rotated);
        s.page_ratio=false;s.size=24.;s.tile=true;s.gap_x=0.2;s.gap_y=0.2;
        let mut tiles=base.clone();unsafe {paint(&mut tiles,300,420,1200,595.,"Watermark",&s);}
        let bands:Vec<_>=(0..4).map(|row|tiles[row*105*1200..(row+1)*105*1200].chunks_exact(4).any(|p|p[0]<200)).collect();
        assert!(bands.iter().all(|&v|v));
        s.bold=true;s.italic=true;s.underline=true;s.color=0x000000ff;
        let mut styled=base.clone();unsafe {paint(&mut styled,300,420,1200,595.,"Watermark",&s);}
        assert_ne!(tiles,styled);
        assert!(styled.chunks_exact(4).any(|p|p[2]>p[0]));
    }
}
