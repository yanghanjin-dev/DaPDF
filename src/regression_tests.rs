use super::*;

#[test]
fn thumbnail_viewport_maps_clipped_document_to_preview() {
    let mut state = AppState::new();
    state.sidebar_width = 280;
    state.toolbar_height = 50;
    state.statusbar_height = 30;
    state.last_draw_x = 180;
    state.last_draw_y = -150;
    state.p1_rect_in_bmp = RECT { left: 0, top: 0, right: 1000, bottom: 2000 };
    let visible = state.thumbnail_viewport(0, 20, 100, 200, 400, 1080, 880).unwrap();
    assert_eq!((visible.left, visible.top, visible.right, visible.bottom), (40, 140, 200, 300));
    assert!(state.thumbnail_viewport(3, 20, 100, 200, 400, 1080, 880).is_none());
    let narrow = state.thumbnail_row_height();
    state.sidebar_width = 480;
    assert!(state.thumbnail_row_height() > narrow);
}

#[test]
fn korean_search_composition_updates_inline_without_duplicate_commits() {
    let mut state = AppState::new();
    for pending in ["ㄱ", "고", "공"] {
        state.update_search_composition(None, Some(pending));
        assert_eq!(state.search_display_text(), pending);
        assert_eq!(state.search_query, "");
    }
    state.update_search_composition(Some("공"), Some("ㅈ"));
    assert_eq!(state.search_query, "공");
    assert_eq!(state.search_display_text(), "공ㅈ");
    state.update_search_composition(None, Some("정"));
    assert_eq!(state.search_display_text(), "공정");
    state.update_search_composition(Some("정"), None);
    assert_eq!(state.search_display_text(), "공정");
    assert_eq!(state.search_query, "공정");
    state.update_search_composition(None, Some("거"));
    state.update_search_composition(None, Some(""));
    assert_eq!(state.search_display_text(), "공정");
}

#[test]
fn page_ranges_reject_invalid_and_duplicate_pages() {
    assert_eq!(pages::parse_range("1-3,5",5).unwrap(),vec![0,1,2,4]);
    assert_eq!(pages::parse_range("3,1,2",3).unwrap(),vec![2,0,1]);
    for input in ["", "0", "1-9", "3-1", "1,1", "1--2", "x"] {assert!(pages::parse_range(input,5).is_err());}
}

#[test]
fn toolbar_labels_fit_and_wrapped_buttons_remain_clickable() {
    unsafe {
        let hdc = CreateCompatibleDC(null_mut());
        assert!(!hdc.is_null());
        let old_font = SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT));
        let mut search_state = AppState::new();
        search_state.sidebar_tab = SidebarTab::Search;
        search_state.input_mode = InputMode::Search;
        // Opening search with an empty query previously terminated the process
        // with STATUS_ACCESS_VIOLATION inside the Win32 drawing path.
        for width in [200, 280, 640] {
            search_state.sidebar_width = width;
            for query in ["", "검색", "Rendering", "아주 긴 검색어를 입력해도 검색 패널이 안전하게 표시되어야 합니다"] {
                search_state.search_query = query.into();
                for mode in [InputMode::Search, InputMode::Normal] {
                    search_state.input_mode = mode;
                    for visible in [true, false] {
                        search_state.search_caret_visible = visible;
                        draw_left_sidebar_panel(hdc, 1200, 800, &mut search_state);
                    }
                }
            }
        }
        for dpi in [96, 144, 192, 288] {
            for width in [480, 1000, 2100] {
                let (rects, height) = toolbar_layout(hdc, width, dpi);
                assert_eq!(rects.len(), TOOLBAR_BUTTONS.len());
                let mut state = AppState::new();
                state.toolbar_rects = rects;
                state.toolbar_height = height;
                for (i, (rect, button)) in state.toolbar_rects.iter().zip(TOOLBAR_BUTTONS).enumerate() {
                    let text: Vec<u16> = button.label.encode_utf16().collect();
                    let mut size: SIZE = zeroed();
                    assert_ne!(GetTextExtentPoint32W(hdc, text.as_ptr(), text.len() as i32, &mut size), 0);
                    assert!(rect.right - rect.left >= size.cx + 20);
                    assert!(rect.bottom - rect.top >= size.cy + 2);
                    assert!(rect.bottom - rect.top <= size.cy + 6);
                    assert!(rect.right <= width && rect.bottom < height);
                    assert_eq!(hit_test_toolbar(&state, (rect.left + rect.right) / 2,
                        (rect.top + rect.bottom) / 2), Some(button.id));
                    for other in &state.toolbar_rects[..i] {
                        assert!(rect.left >= other.right || rect.right <= other.left ||
                            rect.top >= other.bottom || rect.bottom <= other.top);
                    }
                }
                let (controls,info,status_height)=status_layout(hdc,width,dpi,&state);
                assert!(info.right>info.left && info.bottom>info.top);
                state.status_controls=controls;state.statusbar_height=status_height;
                for (index,control) in state.status_controls.iter().enumerate() {
                    let text:Vec<u16>=control.label.encode_utf16().collect();let mut size:SIZE=zeroed();
                    GetTextExtentPoint32W(hdc,text.as_ptr(),text.len() as i32,&mut size);
                    let rect=&control.rect;
                    assert!(rect.right-rect.left>=size.cx+10 && rect.bottom-rect.top>=size.cy+6);
                    assert!(rect.left>=0 && rect.right<=width && rect.bottom<=status_height);
                    assert_eq!(hit_test_status_bar(&state,(rect.left+rect.right)/2,(rect.top+rect.bottom)/2),Some(control.id));
                    assert!(rect.left>=info.right || rect.right<=info.left || rect.top>=info.bottom || rect.bottom<=info.top);
                    for other in &state.status_controls[..index] {
                        let other=&other.rect;
                        assert!(rect.left>=other.right || rect.right<=other.left || rect.top>=other.bottom || rect.bottom<=other.top);
                    }
                }
            }
        }
        SelectObject(hdc, old_font);
        DeleteDC(hdc);
    }
}

// One test owns PDFium's process-global lifetime; no parallel initialization.
#[test]
fn pdf_open_render_search_edit_save_roundtrip() {
    struct Library;
    impl Drop for Library {
        fn drop(&mut self) { unsafe { FPDF_DestroyLibrary(); } }
    }
    unsafe { FPDF_InitLibrary(); }
    let _library = Library;
    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output");
    fs::create_dir_all(&output).unwrap();
    let mut state = AppState::new();
    assert!(state.show_sidebar);
    assert!(state.sidebar_tab == SidebarTab::Thumbnails);
    state.show_sidebar = false;
    state.sidebar_tab = SidebarTab::Search;
    assert!(state.save_pdf_to_path(output.join("empty.pdf").to_str().unwrap(), None).is_err());
    state.load_file(concat!(env!("CARGO_MANIFEST_DIR"), "/test-한글.pdf")).unwrap();
    assert_eq!(state.page_count, 2);
    assert!(state.show_sidebar);
    assert!(state.sidebar_tab == SidebarTab::Thumbnails);
    assert!(state.extract_page_text_at(0).unwrap().contains("DaPDF Rendering Test"));
    state.search_query = "Rendering".into();
    state.search_query_changed();
    assert!(state.submitted_search.is_none());
    assert!(state.search_matches.is_empty());
    state.perform_search(true);
    assert_eq!(state.search_matches.len(), 1);
    assert_eq!(state.search_page_counts, vec![1, 1]);
    assert_eq!(state.search_summary(), "문서 전체: 총 2건 · 현재 1번째");
    state.search_query = "not-present-in-this-document".into();
    state.search_query_changed();
    assert_eq!(state.search_summary(), "Enter를 눌러 검색하세요");
    state.perform_search(true);
    assert_eq!(state.search_summary(), "문서 전체: 총 0건");
    state.search_query = "Rendering".into();
    state.perform_search(true);
    assert_eq!(state.build_text_selection(0, 0, 4).unwrap().text, "DaPDF");
    for (spread, rotation) in [(false, 0), (true, 0), (false, 1)] {
        state.spread_mode = spread;
        state.rotation = rotation;
        state.pixels.clear();
        state.render_current_page(1000, 800);
        assert!(state.bmp_width > 0 && state.bmp_height > 0);
        assert!(!state.pixels.is_empty());
        assert!(state.pixels.chunks_exact(4).any(|pixel| pixel[0] < 128));
    }
    assert!(state.get_or_render_thumbnail(0).is_some());
    assert!(state.thumb_cache.contains_key(&0));
    let small = state.get_or_render_thumbnail(0).unwrap();
    state.sidebar_width = 480;
    let large = state.get_or_render_thumbnail(0).unwrap();
    assert!(large.width > small.width && large.height > small.height);
    state.sidebar_width = 200;
    let reduced = state.get_or_render_thumbnail(0).unwrap();
    assert!(reduced.width <= 160);
    unsafe {
        let page = FPDF_LoadPage(state.doc, 0);
        assert!(!page.is_null());
        assert!(AppState::insert_pdf_text_object(state.doc, page, "Roundtrip marker", 72.0, 620.0, 14.0));
        assert!(AppState::insert_pdf_text_object(state.doc, page, "한글 삽입 확인 ABC", 72.0, 590.0, 14.0));
        assert!(AppState::insert_pdf_text_object(state.doc, page, "두 번째 한글 줄", 72.0, 560.0, 14.0));
        assert_ne!(FPDFPage_GenerateContent(page), 0);
        FPDF_ClosePage(page);
        let blank = FPDFPage_New(state.doc, 2, 595.0, 842.0);
        assert!(!blank.is_null());
        assert_ne!(FPDFPage_GenerateContent(blank), 0);
        FPDF_ClosePage(blank);
    }
    state.history.native_cache=None;
    for (version, header) in [(14, b"%PDF-1.4"), (17, b"%PDF-1.7")] {
        let path = output.join(format!("저장-{}.pdf", version));
        state.save_pdf_to_path(path.to_str().unwrap(), Some(version)).unwrap();
        assert!(fs::read(&path).unwrap().starts_with(header));
        let mut reopened = AppState::new();
        reopened.load_file(path.to_str().unwrap()).unwrap();
        assert_eq!(reopened.page_count, 3);
        let reopened_text = reopened.extract_page_text_at(0).unwrap();
        assert!(reopened_text.contains("Roundtrip marker"));
        assert!(reopened_text.contains("한글 삽입 확인 ABC"));
        assert!(reopened_text.contains("두 번째 한글 줄"));
        let saved = fs::read(&path).unwrap();
        let embedded_fonts = saved.windows(b"/FontFile2".len()).filter(|w| *w == b"/FontFile2").count();
        assert_eq!(embedded_fonts, 1, "Korean font should be embedded once per document");
        let previous_path = reopened.current_path.clone();
        assert!(reopened.save_pdf_to_path(output.to_str().unwrap(), None).is_err());
        assert_eq!(reopened.current_path, previous_path);
        assert!(reopened.load_file(output.to_str().unwrap()).is_err());
        assert_eq!(reopened.page_count, 3);
    }
    state.overlays = [OverlayKind::Highlight, OverlayKind::AreaHighlight, OverlayKind::Underline,
        OverlayKind::Strikeout, OverlayKind::Pencil].iter().enumerate().map(|(index, kind)| {
        let y = 0.25 + index as f64 * 0.08;
        UserOverlay { page_index: 0, kind: *kind, x1: 0.2, y1: y, x2: 0.5, y2: y + 0.04,
            points: if *kind == OverlayKind::Pencil { vec![(0.2,y),(0.35,y+0.02),(0.5,y+0.04)] } else { vec![] },
            label: String::new(), checked: false }
    }).collect();
    let annotation_path = output.join("annotations.pdf");
    for _ in 0..2 {
        state.save_pdf_to_path(annotation_path.to_str().unwrap(), None).unwrap();
        let bytes = fs::read(&annotation_path).unwrap();
        unsafe {
            let native = annotations::PdfDocument::from_bytes(&bytes,None).unwrap();
            assert_eq!(annotations::annotation_count(native.0, 0), 5);
            let page = FPDF_LoadPage(native.0, 0);
            let bitmap = FPDFBitmap_Create(612,792,1);
            FPDFBitmap_FillRect(bitmap,0,0,612,792,0xffffffff);
            FPDF_RenderPageBitmap(bitmap,page,0,0,612,792,0,FPDF_ANNOT);
            let pixels = std::slice::from_raw_parts(FPDFBitmap_GetBuffer(bitmap), FPDFBitmap_GetStride(bitmap) as usize * 792);
            assert!(pixels.chunks_exact(4).filter(|p| p[0] < 180 && p[1] > 100 && p[2] > 150).count() > 100, "native PDF highlight is visible");
            FPDFBitmap_Destroy(bitmap);
            FPDF_ClosePage(page);
        }
    }
    let mut reopened = AppState::new();
    reopened.load_file(annotation_path.to_str().unwrap()).unwrap();
    assert!(reopened.overlays == state.overlays);
    assert_eq!(unsafe { annotations::annotation_count(reopened.doc,0) }, 0);
    reopened.overlays.remove(0);
    reopened.save_pdf_to_path(annotation_path.to_str().unwrap(),None).unwrap();
    let bytes = fs::read(&annotation_path).unwrap();
    let native = unsafe { annotations::PdfDocument::from_bytes(&bytes,None).unwrap() };
    assert_eq!(unsafe { annotations::annotation_count(native.0,0) },4);
    assert!(!reopened.is_dirty());
    assert!(reopened.record_edit());
    reopened.overlays.pop();
    assert!(reopened.is_dirty());
    reopened.undo_redo(false);
    assert_eq!(reopened.overlays.len(),4);
    assert!(!reopened.is_dirty());
    reopened.undo_redo(true);
    assert_eq!(reopened.overlays.len(),3);
    assert!(reopened.is_dirty());
    assert!(reopened.record_edit());
    unsafe {
        let page=FPDFPage_New(reopened.doc,reopened.page_count,595.0,842.0);
        FPDFPage_GenerateContent(page);FPDF_ClosePage(page);
    }
    reopened.page_count+=1;
    reopened.history.native_cache=None;
    reopened.undo_redo(false);
    assert_eq!(reopened.page_count,3);
    reopened.undo_redo(true);
    assert_eq!(reopened.page_count,4);
    let first_page=unsafe {FPDF_LoadPage(reopened.doc,0)};
    let first_width=unsafe {FPDF_GetPageWidth(first_page)};
    unsafe {FPDF_ClosePage(first_page);}
    reopened.reorder_pages(&[3,2,1,0]).unwrap();
    assert!(reopened.overlays.iter().all(|o|o.page_index==3));
    let last_page=unsafe {FPDF_LoadPage(reopened.doc,3)};
    assert_eq!(unsafe {FPDF_GetPageWidth(last_page)},first_width);
    unsafe {FPDF_ClosePage(last_page);}
    reopened.undo_redo(false);
    assert!(reopened.overlays.iter().all(|o|o.page_index==0));
    let bytes=unsafe {annotations::serialize_document(reopened.doc,None).unwrap()};
    let source=unsafe {annotations::PdfDocument::from_bytes(&bytes,None).unwrap()};
    unsafe {annotations::write_overlays(source.0,&reopened.overlays).unwrap();}
    let selection=unsafe {pages::import_selection(source.0,&[0,2]).unwrap()};
    assert_eq!(unsafe {FPDF_GetPageCount(selection.0)},2);
    assert_eq!(unsafe {annotations::annotation_count(selection.0,0)},3);
    for index in 0..4 {
        let split=unsafe {pages::import_selection(source.0,&[index]).unwrap()};
        assert_eq!(unsafe {FPDF_GetPageCount(split.0)},1);
        annotations::atomic_write(&output.join(format!("split-{}.pdf",index)),&unsafe {annotations::serialize_document(split.0,None).unwrap()}).unwrap();
    }
    saved_edits_roundtrip(&output);
    flatten_is_not_repeated(&output);
    fs::write(output.join("conversion.docx"),conversion::docx_bytes(&["한글 & <텍스트>\nSecond line".into(),"Next page".into()])).unwrap();
    if env::var_os("DAPDF_TEST_OCR").is_some() {
        let recognized=reopened.ocr_page(0).unwrap();
        println!("OCR result: {}",recognized);
        assert!(recognized.to_lowercase().contains("rendering"));
    }
    if env::var_os("DAPDF_TEST_PRINT").is_some() {
        #[link(name="gdi32")]
        extern "system" { fn CreateDCW(driver:*const u16,device:*const u16,output:*const u16,mode:*const c_void)->*mut c_void; }
        let printed=output.join("printed.pdf");
        unsafe {
            let hdc=CreateDCW(to_wstring("WINSPOOL").as_ptr(),to_wstring("Microsoft Print to PDF").as_ptr(),null(),null());
            assert!(!hdc.is_null());
            let result=printing::print_document(&reopened,hdc,0,0,Some(printed.to_str().unwrap()));
            DeleteDC(hdc);result.unwrap();
        }
        for _ in 0..100 { if printed.exists() { break; } std::thread::sleep(std::time::Duration::from_millis(100)); }
        let bytes=fs::read(printed).unwrap();
        let printed=unsafe {annotations::PdfDocument::from_bytes(&bytes,None).unwrap()};
        assert_eq!(unsafe {FPDF_GetPageCount(printed.0)},1);
    }

    // Encrypted documents: opening needs the password, and every internal
    // reload (undo, save) must reuse it because PDFium keeps the encryption.
    {
        let encrypted_path = concat!(env!("CARGO_MANIFEST_DIR"), "/test-암호.pdf");
        let mut locked = AppState::new();
        let err = locked.load_file(encrypted_path).unwrap_err();
        assert!(err.contains("비밀번호"), "{}", err);
        assert!(locked.doc.is_null());
        let bytes = fs::read(encrypted_path).unwrap();
        let wrong = CString::new("wrong").unwrap();
        assert_eq!(unsafe { annotations::PdfDocument::load(&bytes, Some(&wrong)) }.err(), Some(annotations::FPDF_ERR_PASSWORD));
        let password = CString::new("dapdf-1234").unwrap();
        let doc = unsafe { annotations::PdfDocument::load(&bytes, Some(&password)) }.unwrap();
        locked.install_document(encrypted_path, bytes, doc, Some(password.clone())).unwrap();
        assert_eq!(locked.page_count, 2);
        assert!(locked.extract_page_text_at(0).unwrap().contains("DaPDF Rendering Test"));
        assert!(!locked.is_dirty());
        assert!(locked.record_edit());
        locked.overlays.push(UserOverlay { page_index: 0, kind: OverlayKind::Highlight, x1: 0.2, y1: 0.2, x2: 0.5, y2: 0.25,
            points: vec![], label: String::new(), checked: false });
        assert!(locked.is_dirty());
        locked.undo_redo(false);
        assert!(locked.overlays.is_empty());
        locked.undo_redo(true);
        assert_eq!(locked.overlays.len(), 1);
        let saved = output.join("암호-저장.pdf");
        locked.save_pdf_to_path(saved.to_str().unwrap(), None).unwrap();
        let saved_bytes = fs::read(&saved).unwrap();
        assert_eq!(unsafe { annotations::PdfDocument::load(&saved_bytes, None) }.err(), Some(annotations::FPDF_ERR_PASSWORD));
        let native = unsafe { annotations::PdfDocument::load(&saved_bytes, Some(&password)) }.unwrap();
        assert_eq!(unsafe { annotations::annotation_count(native.0, 0) }, 1);
    }
}

fn page_text(doc: *mut c_void, index: i32) -> String {
    unsafe {
        let page = FPDF_LoadPage(doc, index);
        let text_page = FPDFText_LoadPage(page);
        let count = FPDFText_CountChars(text_page);
        let mut buffer = vec![0u16; count as usize + 1];
        FPDFText_GetText(text_page, 0, count, buffer.as_mut_ptr());
        FPDFText_ClosePage(text_page);
        FPDF_ClosePage(page);
        String::from_utf16_lossy(&buffer[..count as usize])
    }
}

fn render_pixel(doc: *mut c_void, index: i32, x: i32, y: i32) -> [u8; 4] {
    unsafe {
        let page = FPDF_LoadPage(doc, index);
        let (w, h) = (FPDF_GetPageWidth(page) as i32, FPDF_GetPageHeight(page) as i32);
        let bitmap = FPDFBitmap_Create(w, h, 1);
        FPDFBitmap_FillRect(bitmap, 0, 0, w, h, 0xffffffff);
        FPDF_RenderPageBitmap(bitmap, page, 0, 0, w, h, 0, 0);
        let offset = y as usize * FPDFBitmap_GetStride(bitmap) as usize + x as usize * 4;
        let pixel = std::slice::from_raw_parts(FPDFBitmap_GetBuffer(bitmap).add(offset), 4).try_into().unwrap();
        FPDFBitmap_Destroy(bitmap);
        FPDF_ClosePage(page);
        pixel
    }
}

fn overlay(page: i32, kind: OverlayKind, x: f64, y: f64, label: &str, checked: bool) -> UserOverlay {
    UserOverlay { page_index: page, kind, x1: x, y1: y, x2: x + 0.25, y2: y + 0.05, points: vec![], label: label.into(), checked }
}

fn sample_signature() -> SignatureStampData {
    // White paper with a dark stroke through the middle rows.
    let (w, h) = (40, 20);
    let mut raw = Vec::new();
    for y in 0..h { for _ in 0..w {
        let dark = (8..12).contains(&y);
        let (c, a) = if dark { (20, 255) } else { (255, 0) };
        raw.extend_from_slice(&[c, c, c, a]);
    } }
    content::signature_from_bgra(w, h, raw)
}

fn edited_state(output: &Path) -> AppState {
    let mut state = AppState::new();
    state.load_file(concat!(env!("CARGO_MANIFEST_DIR"), "/test-한글.pdf")).unwrap();
    state.watermark_text = Some("CONFIDENTIAL / 기밀".into());
    state.page_bg_tint = Some((252, 248, 227));
    state.signatures.push(sample_signature());
    state.overlays = vec![
        overlay(0, OverlayKind::FormText, 0.1, 0.55, "홍길동", false),
        overlay(0, OverlayKind::FormCheck, 0.1, 0.62, "Check", true),
        overlay(0, OverlayKind::FormRadio, 0.3, 0.62, "Radio", false),
        overlay(0, OverlayKind::FormDropdown, 0.1, 0.70, "선택 1: 승인", false),
        overlay(1, OverlayKind::Redaction, 0.1, 0.10, "REDACTED", false),
        overlay(1, OverlayKind::SignatureImage(0), 0.5, 0.80, "SIGNATURE", true),
        overlay(0, OverlayKind::Highlight, 0.2, 0.3, "", false),
    ];
    let _ = output;
    state
}

fn saved_edits_roundtrip(output: &Path) {
    let mut state = edited_state(output);
    let path = output.join("saved-edits.pdf");
    state.save_pdf_to_path(path.to_str().unwrap(), None).unwrap();

    // Other readers see the edits as ordinary page content.
    let bytes = fs::read(&path).unwrap();
    let saved = unsafe { annotations::PdfDocument::from_bytes(&bytes,None).unwrap() };
    for page in 0..2 { let text = page_text(saved.0, page); assert!(text.contains("CONFIDENTIAL") && text.contains("기밀"), "watermark on page {}", page + 1); }
    assert!(page_text(saved.0, 0).contains("홍길동"));
    assert!(page_text(saved.0, 0).contains("승인"));
    assert_eq!(render_pixel(saved.0, 1, 3, 3), [227, 248, 252, 255], "background colour is saved");
    let objects = [unsafe { content::object_count(saved.0, 0) }, unsafe { content::object_count(saved.0, 1) }];

    // DaPDF restores the same editable state and removes the drawn copies.
    let mut reopened = AppState::new();
    reopened.load_file(path.to_str().unwrap()).unwrap();
    assert_eq!(reopened.watermark_text.as_deref(), Some("CONFIDENTIAL / 기밀"));
    assert_eq!(reopened.page_bg_tint, Some((252, 248, 227)));
    assert_eq!(reopened.overlays.len(), state.overlays.len());
    for expected in &state.overlays {
        let found = reopened.overlays.iter().find(|o| o.page_index == expected.page_index && o.label == expected.label
            && o.x1 == expected.x1 && o.y1 == expected.y1 && o.x2 == expected.x2 && o.y2 == expected.y2 && o.checked == expected.checked);
        let found = found.unwrap_or_else(|| panic!("overlay {:?} was not restored", expected.label));
        match (found.kind, expected.kind) {
            (OverlayKind::SignatureImage(index), OverlayKind::SignatureImage(_)) => {
                let image = &reopened.signatures[index];
                assert_eq!((image.width, image.height), (40, 20));
                assert_eq!(image.raw_bgra[3], 0, "paper stays transparent");
                assert_eq!(image.raw_bgra[(10 * 40 + 5) * 4 + 3], 255, "stroke stays opaque");
            }
            (a, b) => assert!(a == b),
        }
    }
    assert!(!reopened.is_dirty());
    assert!(!page_text(reopened.doc, 0).contains("CONFIDENTIAL"), "drawn copies are lifted out while editing");

    // Saving again does not stack another copy of anything.
    reopened.save_pdf_to_path(path.to_str().unwrap(), None).unwrap();
    // PDFium reads from the buffer lazily, so it must outlive the document.
    let again_bytes = fs::read(&path).unwrap();
    let again = unsafe { annotations::PdfDocument::from_bytes(&again_bytes,None).unwrap() };
    assert_eq!([unsafe { content::object_count(again.0, 0) }, unsafe { content::object_count(again.0, 1) }], objects);
    assert_eq!(page_text(again.0, 0).matches("CONFIDENTIAL").count(), page_text(saved.0, 0).matches("CONFIDENTIAL").count());

    // Removing the watermark and background takes them out of the file.
    reopened.watermark_text = None;
    reopened.page_bg_tint = None;
    reopened.save_pdf_to_path(path.to_str().unwrap(), None).unwrap();
    // PDFium reads from the buffer lazily, so it must outlive the document.
    let cleared_bytes = fs::read(&path).unwrap();
    let cleared = unsafe { annotations::PdfDocument::from_bytes(&cleared_bytes,None).unwrap() };
    assert!(!page_text(cleared.0, 0).contains("CONFIDENTIAL"));
    assert_eq!(render_pixel(cleared.0, 1, 3, 3), [255, 255, 255, 255]);
}

fn flatten_is_not_repeated(output: &Path) {
    let mut state = edited_state(output);
    state.watermark_text = None;
    state.page_bg_tint = None;
    let before = unsafe { content::object_count(state.doc, 0) };
    let first = unsafe { state.flatten_page(0).unwrap() };
    assert_eq!(first, 5);
    assert!(state.overlays.iter().all(|o| o.page_index != 0), "flattened items leave the editable list");
    let after_first = unsafe { content::object_count(state.doc, 0) };
    assert!(after_first > before);
    assert!(page_text(state.doc, 0).contains("홍길동"));
    assert_eq!(unsafe { state.flatten_page(0).unwrap() }, 0);
    assert_eq!(unsafe { content::object_count(state.doc, 0) }, after_first, "second flatten adds nothing");

    // Saving after flattening keeps one copy, and it is no longer editable.
    let path = output.join("flattened.pdf");
    state.save_pdf_to_path(path.to_str().unwrap(), None).unwrap();
    // PDFium reads from the buffer lazily, so it must outlive the document.
    let saved_bytes = fs::read(&path).unwrap();
    let saved = unsafe { annotations::PdfDocument::from_bytes(&saved_bytes,None).unwrap() };
    assert_eq!(unsafe { content::object_count(saved.0, 0) }, after_first);
    assert_eq!(page_text(saved.0, 0).matches("홍길동").count(), 1);
    let mut reopened = AppState::new();
    reopened.load_file(path.to_str().unwrap()).unwrap();
    assert!(reopened.overlays.iter().all(|o| o.page_index != 0));
    assert_eq!(reopened.overlays.len(), 2, "page 2 items are still editable");
}
