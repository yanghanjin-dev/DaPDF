use super::*;

#[test]
fn ui_icons_exist_in_the_segoe_mdl2_font() {
    use windows_sys::Win32::Graphics::Gdi::{GetGlyphIndicesW, GetTextFaceW, GGI_MARK_NONEXISTING_GLYPHS};
    unsafe {
        let hdc = CreateCompatibleDC(null_mut());
        assert!(!hdc.is_null());
        let glyphs: Vec<_> = TOOLBAR_BUTTONS.iter().map(|button| button.icon)
            .chain(SIDEBAR_TABS.iter().map(|&(_, glyph, _)| glyph))
            .chain([IDM_TB_FIRST_PAGE, IDM_TB_PREV_PAGE, IDM_TB_NEXT_PAGE, IDM_TB_LAST_PAGE,
                IDM_VIEW_ZOOM_OUT, IDM_VIEW_ZOOM_IN, IDM_VIEW_FULLSCREEN].into_iter().filter_map(status_control_icon))
            .chain([CLOSE_ICON, 0xE71B, 0xED5E])
            .collect();
        for dpi in [96, 120, 192] {
            let font = create_icon_font(toolbar_scale(SIDEBAR_RAIL_ICON_SIZE, dpi));
            assert!(!font.is_null());
            let old_font = SelectObject(hdc, font);
            let mut name = [0u16; 64];
            assert!(GetTextFaceW(hdc, name.len() as i32, name.as_mut_ptr()) > 0);
            let end = name.iter().position(|&ch| ch == 0).unwrap();
            assert_eq!(String::from_utf16_lossy(&name[..end]), "Segoe MDL2 Assets");
            let mut indices = vec![0; glyphs.len()];
            let count = GetGlyphIndicesW(hdc, glyphs.as_ptr(), glyphs.len() as i32, indices.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS);
            assert_eq!(count as usize, glyphs.len());
            for (&glyph, index) in glyphs.iter().zip(indices) {
                assert_ne!(index, u16::MAX, "Unmapped icon U+{glyph:04X}");
            }
            SelectObject(hdc, old_font);
            DeleteObject(font);
        }
        DeleteDC(hdc);
    }
}

#[test]
fn sidebar_icons_toggle_switch_and_keep_the_resize_boundary_aligned() {
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let hwnd = CreateWindowExW(
            0, to_wstring("STATIC").as_ptr(), to_wstring("").as_ptr(),
            WS_OVERLAPPEDWINDOW, 0, 0, 1000, 700, null_mut(), null_mut(),
            GetModuleHandleW(null()), null(),
        );
        assert!(!hwnd.is_null());
        let mut state = AppState::new();
        state.refresh_view(hwnd, false);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut state as *mut _ as isize);
        let mouse = |msg, x, y| wnd_proc(hwnd, msg, 0, ((y << 16) | x) as LPARAM);
        let top = state.top_bar_offset();
        let rail_width = state.sidebar_rail_width();
        let row_height = state.sidebar_rail_row_height();
        assert!(!state.show_sidebar);
        for (slot, &(tab, _, _)) in SIDEBAR_TABS.iter().enumerate() {
            let y = top + slot as i32 * row_height + 10;
            mouse(WM_LBUTTONDOWN, 20, y);
            assert!(state.show_sidebar);
            mouse(WM_LBUTTONDOWN, 20, y);
            assert!(!state.show_sidebar);
            assert!(state.sidebar_tab == tab);
        }
        assert_eq!(state.sidebar_offset(), rail_width);
        mouse(WM_LBUTTONDOWN, 20, top + 10);
        mouse(WM_LBUTTONDOWN, 20, top + 2 * row_height + 10);
        assert!(state.show_sidebar && state.sidebar_tab == SidebarTab::Bookmarks);
        mouse(WM_LBUTTONDOWN, state.sidebar_offset(), top + 70);
        mouse(WM_MOUSEMOVE, rail_width + 420, top + 70);
        mouse(WM_LBUTTONUP, rail_width + 420, top + 70);
        assert_eq!(state.sidebar_width, 420);
        mouse(WM_LBUTTONDOWN, state.sidebar_offset(), top + 70);
        mouse(WM_MOUSEMOVE, rail_width + 240, top + 70);
        mouse(WM_LBUTTONUP, rail_width + 240, top + 70);
        assert_eq!(state.sidebar_width, 240);
        mouse(WM_LBUTTONDOWN, state.sidebar_offset() - 16, top + 10);
        assert!(!state.show_sidebar);
        mouse(WM_LBUTTONDOWN, 20, top + 10);
        assert_eq!(state.sidebar_offset(), rail_width + 240);
        state.toggle_fullscreen(hwnd);
        assert!(state.is_fullscreen);
        assert!(!state.show_sidebar);
        mouse(WM_LBUTTONDOWN, 20, 10);
        assert!(state.show_sidebar);
        state.toggle_fullscreen(hwnd);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
}

#[test]
fn thumbnail_viewport_maps_clipped_document_to_preview() {
    let mut state = AppState::new();
    state.show_sidebar = true;
    state.sidebar_width = 280;
    state.toolbar_height = 50;
    state.statusbar_height = 30;
    state.last_draw_x = 180 + SIDEBAR_RAIL_WIDTH;
    state.last_draw_y = -150;
    state.p1_rect_in_bmp = RECT { left: 0, top: 0, right: 1000, bottom: 2000 };
    let visible = state.thumbnail_viewport(0, 20, 100, 200, 400, 1080 + SIDEBAR_RAIL_WIDTH, 880).unwrap();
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
                let icon_size = toolbar_scale(ICON_SIZE, dpi);
                draw_top_toolbar(hdc, width, dpi, &state);
                for (i, (rect, button)) in state.toolbar_rects.iter().zip(TOOLBAR_BUTTONS).enumerate() {
                    let text: Vec<u16> = button.label.encode_utf16().collect();
                    let mut size: SIZE = zeroed();
                    assert_ne!(GetTextExtentPoint32W(hdc, text.as_ptr(), text.len() as i32, &mut size), 0);
                    let content_width = size.cx + icon_size + toolbar_icon_gap(button.label, dpi);
                    let content_height = size.cy.max(icon_size);
                    assert!(rect.right - rect.left >= content_width + toolbar_scale(10, dpi) * 2);
                    assert_eq!(rect.bottom - rect.top, content_height + toolbar_scale(2, dpi));
                    assert!(rect.right <= width && rect.bottom < height);
                    assert_eq!(hit_test_toolbar(&state, (rect.left + rect.right) / 2,
                        (rect.top + rect.bottom) / 2), Some(button.id));
                    for other in &state.toolbar_rects[..i] {
                        assert!(rect.left >= other.right || rect.right <= other.left ||
                            rect.top >= other.bottom || rect.bottom <= other.top);
                    }
                }
                let (controls,info,status_height)=status_layout(hdc,width,dpi,&state);
                for zoom in [0.66, 1.0, 5.0] {
                    state.displayed_zoom = zoom;
                    let (zoom_controls, _, zoom_height) = status_layout(hdc, width, dpi, &state);
                    assert_eq!(zoom_height, status_height);
                    for (before, after) in controls.iter().zip(&zoom_controls) {
                        assert_eq!(before.id, after.id);
                        let coords = |r: &RECT| (r.left, r.top, r.right, r.bottom);
                        assert_eq!(coords(&before.rect), coords(&after.rect));
                    }
                }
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
    check_a4_reference_zoom();
    check_highlight_drag();
    check_save_stability();
    check_text_insertion();
    unsafe { text_edit::check_roundtrip(); }
    unsafe { text_edit::check_original_stream_kept(); }
    unsafe { text_edit::check_formats(); }
    check_protected_documents();
    check_view_geometry();
    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output");
    fs::create_dir_all(&output).unwrap();
    let mut state = AppState::new();
    assert!(!state.show_sidebar);
    assert!(state.sidebar_tab == SidebarTab::Thumbnails);
    state.show_sidebar = true;
    state.sidebar_tab = SidebarTab::Search;
    assert!(state.save_pdf_to_path(output.join("empty.pdf").to_str().unwrap(), None).is_err());
    state.load_file(concat!(env!("CARGO_MANIFEST_DIR"), "/test-한글.pdf")).unwrap();
    assert_eq!(state.page_count, 2);
    assert!(!state.show_sidebar);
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
    // The same watermark settings must alter the live raster, with different
    // ordering for marks in front of and behind PDF content.
    state.spread_mode = false;
    state.rotation = 0;
    state.pixels.clear();state.render_current_page(1000,800);
    let plain = state.pixels.clone();
    state.watermark_text = Some("Watermark".into());
    state.watermark_settings.tile = true;
    state.watermark_settings.page_ratio = false;
    state.watermark_settings.size = 40.;
    state.watermark_settings.color = 0x000000ff;
    state.watermark_settings.opacity = 100.;
    state.pixels.clear();state.render_current_page(1000,800);
    let front = state.pixels.clone();
    assert_ne!(front,plain);
    state.watermark_settings.behind = true;
    state.pixels.clear();state.render_current_page(1000,800);
    assert_ne!(state.pixels,front);
    assert_ne!(state.pixels,plain);
    state.watermark_text = None;
    state.watermark_settings = watermark::Settings::default();
    state.pixels.clear();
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
        let page = bake::Page::load(state.doc, 0).unwrap();
        text::insert(state.doc, &page, &[("Roundtrip marker", 72.0, 172.0)], 14.0).unwrap();
        drop(page);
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
        assert!(reopened.extract_page_text_at(0).unwrap().contains("Roundtrip marker"));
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
            label: String::new(), checked: false,
            highlight_color: if *kind == OverlayKind::Highlight { 0x00F4DDA0 } else { highlight::LEGACY_COLOR },
            pencil_style: if *kind == OverlayKind::Pencil { pencil::Style { color: 0x2020DB, half_points: 10 } } else { pencil::Style::default() } }
    }).collect();
    let annotation_path = output.join("annotations.pdf");
    for _ in 0..2 {
        state.save_pdf_to_path(annotation_path.to_str().unwrap(), None).unwrap();
        let bytes = fs::read(&annotation_path).unwrap();
        unsafe {
            let native = annotations::PdfDocument::from_bytes(&bytes).unwrap();
            assert_eq!(annotations::annotation_count(native.0, 0), 5);
            let rows = annotations::sidebar_pdf_rows(native.0);
            assert_eq!(rows.len(), 5);
            assert!(rows.iter().all(|(page, label)| *page == 0 && !label.is_empty()));
            let page = FPDF_LoadPage(native.0, 0);
            let bitmap = FPDFBitmap_Create(612,792,1);
            FPDFBitmap_FillRect(bitmap,0,0,612,792,0xffffffff);
            FPDF_RenderPageBitmap(bitmap,page,0,0,612,792,0,FPDF_ANNOT);
            let pixels = std::slice::from_raw_parts(FPDFBitmap_GetBuffer(bitmap), FPDFBitmap_GetStride(bitmap) as usize * 792);
            assert!(pixels.chunks_exact(4).filter(|p| p[0] < 180 && p[1] > 100 && p[2] > 150).count() > 100, "native PDF highlight is visible");
            assert!(pixels.chunks_exact(4).filter(|p| p[0] < 80 && p[1] < 80 && p[2] > 180).count() > 300,
                "native PDF ink retains the chosen color and thickness");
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
    let native = unsafe { annotations::PdfDocument::from_bytes(&bytes).unwrap() };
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
    let source=unsafe {annotations::PdfDocument::from_bytes(&bytes).unwrap()};
    unsafe {annotations::write_overlays(source.0,&reopened.overlays).unwrap();}
    let selection=unsafe {pages::import_selection(source.0,&[0,2]).unwrap()};
    assert_eq!(unsafe {FPDF_GetPageCount(selection.0)},2);
    assert_eq!(unsafe {annotations::annotation_count(selection.0,0)},3);
    for index in 0..4 {
        let split=unsafe {pages::import_selection(source.0,&[index]).unwrap()};
        assert_eq!(unsafe {FPDF_GetPageCount(split.0)},1);
        annotations::atomic_write(&output.join(format!("split-{}.pdf",index)),&unsafe {annotations::serialize_document(split.0,None).unwrap()}).unwrap();
    }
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
        let printed=unsafe {annotations::PdfDocument::from_bytes(&bytes).unwrap()};
        assert_eq!(unsafe {FPDF_GetPageCount(printed.0)},1);
    }
}

fn check_a4_reference_zoom() {
    let mut state = AppState::new();
    state.primary_screen_height = 1200;
    state.doc = unsafe { FPDF_CreateNewDocument() };
    assert!(!state.doc.is_null());
    for (index, width_mm, height_mm) in [(0, 210.0, 297.0), (1, 182.0, 257.0)] {
        unsafe {
            let page = FPDFPage_New(state.doc, index, width_mm * 72.0 / 25.4, height_mm * 72.0 / 25.4);
            assert!(!page.is_null());
            FPDF_ClosePage(page);
        }
    }
    state.page_count = 2;
    state.is_fullscreen = true;
    state.render_current_page(1920, 1200);
    let a4 = (state.bmp_width, state.bmp_height);
    assert_eq!(a4, (832, 1176));
    assert_eq!(state.displayed_zoom, 1.0);

    state.is_fullscreen = false;
    state.render_current_page(960, 1000);
    assert_eq!((state.bmp_width, state.bmp_height), a4);
    state.current_page = 1;
    state.pixels.clear();
    state.render_current_page(960, 1000);
    assert_eq!((state.bmp_width, state.bmp_height), (721, 1018));
    assert_eq!(state.displayed_zoom, 1.0);

    state.fit_mode = FitMode::Width;
    state.show_sidebar = true;
    state.render_current_page(960, 1000);
    let fit_zoom = state.displayed_zoom;
    assert!(fit_zoom < 1.0);
    state.render_current_page(1200, 1000);
    assert!(state.displayed_zoom > fit_zoom);

    state.fit_mode = FitMode::Height;
    state.toolbar_height = 52;
    state.statusbar_height = 24;
    state.render_current_page(960, 1000);
    assert_eq!(state.bmp_height, 900);
    let height_zoom = state.displayed_zoom;
    state.render_current_page(1200, 1000);
    assert_eq!(state.displayed_zoom, height_zoom);
    state.render_current_page(1200, 800);
    assert_eq!(state.bmp_height, 700);
    assert!(state.displayed_zoom < height_zoom);

    state.current_page = 0;
    state.spread_mode = true;
    state.cover_mode = false;
    state.rotation = 1;
    state.pixels.clear();
    state.render_current_page(1200, 800);
    assert_eq!(state.bmp_height, 700);
    let second = state.p2_rect_in_bmp.unwrap();
    assert_eq!(second.bottom - second.top, 607);
}

fn check_highlight_drag() {
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let hwnd = CreateWindowExW(
            0, to_wstring("STATIC").as_ptr(), to_wstring("").as_ptr(),
            WS_OVERLAPPEDWINDOW, 0, 0, 1400, 1000, null_mut(), null_mut(),
            GetModuleHandleW(null()), null(),
        );
        assert!(!hwnd.is_null());
        let mut state = AppState::new();
        state.load_file(concat!(env!("CARGO_MANIFEST_DIR"), "/test-한글.pdf")).unwrap();
        state.primary_screen_height = 1000;
        state.refresh_view(hwnd, true);
        state.last_draw_x = state.sidebar_offset() + 12;
        state.last_draw_y = state.top_bar_offset() + 12;
        state.active_tool = ActiveTool::Highlight;
        state.highlight_settings.style.color = highlight::COLORS[2];
        let page = FPDF_LoadPage(state.doc, 0);
        assert!(!page.is_null());
        let point = |index| {
            let glyph = state.build_text_selection(0, index, index).unwrap().rects[0];
            let (mut x, mut y) = (0, 0);
            FPDF_PageToDevice(page, 0, 0, state.bmp_width, state.bmp_height, 0,
                (glyph.left + glyph.right) / 2.0, (glyph.top + glyph.bottom) / 2.0, &mut x, &mut y);
            (state.last_draw_x + x, state.last_draw_y + y)
        };
        let (start, end) = (point(0), point(4));
        FPDF_ClosePage(page);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut state as *mut _ as isize);
        let mouse = |msg, (x, y)| wnd_proc(hwnd, msg, 0, ((y << 16) | x) as LPARAM);
        mouse(WM_LBUTTONDOWN, start);
        mouse(WM_MOUSEMOVE, (end.0, end.1 + 35));
        let selected = state.text_selection.clone().unwrap();
        assert_eq!(selected.text, "DaPDF");
        assert!(state.overlays.is_empty());
        mouse(WM_LBUTTONUP, end);
        assert!(state.text_selection.is_none());
        assert_eq!(state.overlays.len(), 1);
        let mark = &state.overlays[0];
        assert_eq!(mark.highlight_color, 0x00F4DDA0);
        let normal_height = mark.y2 - mark.y1;
        state.highlight_settings.style.half_points = 20;
        assert!(state.highlight_selection(&selected, true));
        let thick_mark = &state.overlays[1];
        assert!((thick_mark.y2 - thick_mark.y1 - 1.5 * normal_height).abs() < 1e-8);
        state.active_tool = ActiveTool::Pencil;
        state.pencil_style = pencil::Style { color: 0x2020DB, half_points: 10 };
        let start = (state.last_draw_x + 100, state.last_draw_y + 100);
        mouse(WM_LBUTTONDOWN, start);
        mouse(WM_MOUSEMOVE, (start.0 + 30, start.1 + 12));
        let trace = state.pencil_trace.as_ref().unwrap();
        assert_eq!(trace.points.len(), 2);
        assert!(trace.pencil_style == state.pencil_style);
        assert_eq!(state.overlays.len(), 2);
        mouse(WM_LBUTTONUP, (start.0 + 60, start.1));
        assert!(state.pencil_trace.is_none());
        assert_eq!(state.overlays.len(), 3);
        assert_eq!(state.overlays[2].points.len(), 3);
        assert!(state.overlays[2].pencil_style == state.pencil_style);
        state.active_tool = ActiveTool::Highlight;
        let blank = (state.last_draw_x + 30, state.last_draw_y + 30);
        mouse(WM_LBUTTONDOWN, blank);
        assert!(state.pencil_trace.is_none());
        assert!(!state.is_dragging);
        state.highlight_settings.text_only = false;
        mouse(WM_LBUTTONDOWN, blank);
        mouse(WM_MOUSEMOVE, (blank.0 + 30, blank.1 + 12));
        assert!(state.pencil_trace.as_ref().unwrap().kind == OverlayKind::FreehandHighlight);
        mouse(WM_LBUTTONUP, (blank.0 + 60, blank.1));
        assert!(state.overlays[3].kind == OverlayKind::FreehandHighlight);
        let doc = FPDF_CreateNewDocument();
        assert!(!doc.is_null());
        let page = FPDFPage_New(doc, 0, 595.0, 842.0);
        assert!(!page.is_null());
        FPDF_ClosePage(page);
        annotations::write_overlays(doc, &state.overlays[3..]).unwrap();
        let saved = annotations::serialize_document(doc, None).unwrap();
        FPDF_CloseDocument(doc);
        let reopened = annotations::PdfDocument::from_bytes(&saved).unwrap();
        assert!(annotations::take_managed_overlays(reopened.0) == state.overlays[3..]);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
}

fn sample_overlay(kind: OverlayKind, area: [f64; 4], label: &str) -> UserOverlay {
    UserOverlay { page_index: 0, kind, x1: area[0], y1: area[1], x2: area[2], y2: area[3], points: vec![],
        label: label.into(), checked: true, highlight_color: highlight::LEGACY_COLOR, pencil_style: pencil::Style::default() }
}

// Renders page `index` of a saved file at one pixel per point.
unsafe fn raster(doc: *mut c_void, index: i32) -> (i32, i32, Vec<u8>) {
    let page = bake::Page::load(doc, index).unwrap();
    let (w, h) = page.size();
    let (w, h) = (w.round() as i32, h.round() as i32);
    let bitmap = FPDFBitmap_Create(w, h, 1);
    FPDFBitmap_FillRect(bitmap, 0, 0, w, h, 0xFFFFFFFF);
    FPDF_RenderPageBitmap(bitmap, page.0, 0, 0, w, h, 0, FPDF_ANNOT);
    let stride = FPDFBitmap_GetStride(bitmap) as usize;
    let raw = std::slice::from_raw_parts(FPDFBitmap_GetBuffer(bitmap), stride * h as usize);
    let pixels = raw.chunks_exact(stride).flat_map(|row| row[..w as usize * 4].to_vec()).collect();
    FPDFBitmap_Destroy(bitmap);
    (w, h, pixels)
}
fn pixel(image: &(i32, i32, Vec<u8>), x: f64, y: f64) -> [u8; 3] {
    let (px, py) = ((x * image.0 as f64) as usize, (y * image.1 as f64) as usize);
    let at = (py * image.0 as usize + px) * 4;
    [image.2[at], image.2[at + 1], image.2[at + 2]]
}

fn check_save_stability() {
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/test-한글.pdf");
    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output");
    fs::create_dir_all(&output).unwrap();
    let path = output.join("stage1.pdf");
    let path = path.to_str().unwrap();
    let open = |file: &str| { let mut state = AppState::new(); state.load_file(file).unwrap(); state };
    let red = SignatureStampData { width: 4, height: 4, pm_bgra: [0, 0, 255, 255].repeat(16), raw_bgra: [0, 0, 255, 255].repeat(16) };

    // Every page rotation: signature position, redaction position and removal.
    for rotation in 0..4 {
        let mut state = open(source);
        unsafe {
            let page = bake::Page::load(state.doc, 0).unwrap();
            FPDFPage_SetRotation(page.0, rotation);
        }
        state.history.native_cache = None;
        state.signatures.push(red.clone());
        state.overlays.push(sample_overlay(OverlayKind::SignatureImage(0), [0.7, 0.8, 0.9, 0.9], ""));
        state.save_pdf_to_path(path, None).unwrap();
        let saved = open(path);
        let image = unsafe { raster(saved.doc, 0) };
        assert_eq!(pixel(&image, 0.8, 0.85), [0, 0, 255], "signature, rotation {rotation}");
        assert_eq!(pixel(&image, 0.6, 0.85), [255, 255, 255]);
        assert!(saved.extract_page_text_at(0).unwrap().contains("Rendering"));

        state.overlays.push(sample_overlay(OverlayKind::Redaction, [0.4, 0.4, 0.6, 0.5], "REDACTED"));
        state.save_pdf_to_path(path, None).unwrap();
        let saved = open(path);
        let image = unsafe { raster(saved.doc, 0) };
        assert_eq!(pixel(&image, 0.5, 0.45), [0, 0, 0], "redaction, rotation {rotation}");
        assert_eq!(pixel(&image, 0.8, 0.85), [0, 0, 255]);
        assert_eq!(saved.extract_page_text_at(0).unwrap().trim(), "");
        assert!(saved.extract_page_text_at(1).unwrap().contains("Rendering"), "other pages keep their text");
        assert_eq!(state.overlays.len(), 2, "editing session is unchanged");
        assert!(!state.is_dirty());
        assert!(state.extract_page_text_at(0).unwrap().contains("Rendering"));
        let mut second = sample_overlay(OverlayKind::Redaction, [0.0, 0.0, 1.0, 1.0], "REDACTED");
        second.page_index = 1;
        state.overlays.push(second);
        state.overlays.push(sample_overlay(OverlayKind::FormText, [0.4, 0.4, 0.6, 0.5], "SECRETFORM"));
        state.save_pdf_to_path(output.join("redacted.pdf").to_str().unwrap(), None).unwrap();
    }

    // Form values are visible elsewhere and editable here, without duplicates.
    let mut state = open(source);
    state.overlays = vec![sample_overlay(OverlayKind::FormText, [0.2, 0.5, 0.5, 0.55], "홍길동; (1)"),
        sample_overlay(OverlayKind::FormCheck, [0.2, 0.6, 0.25, 0.65], "Check"),
        sample_overlay(OverlayKind::FormText, [0.2, 0.7, 0.5, 0.75], "")];
    state.save_pdf_to_path(path, None).unwrap();
    let bytes = fs::read(path).unwrap();
    let native = unsafe { annotations::PdfDocument::from_bytes(&bytes).unwrap() };
    let image = unsafe { raster(native.0, 0) };
    let dark = |top: f64, bottom: f64| (0..image.1).flat_map(|y| (0..image.0).map(move |x| (x, y)))
        .filter(|&(_, y)| (top..bottom).contains(&(y as f64 / image.1 as f64)))
        .filter(|&(x, y)| image.2[((y * image.0 + x) * 4) as usize] < 128).count();
    assert!(dark(0.5, 0.55) > 20, "Korean form value is visible");
    assert!(dark(0.6, 0.65) > 5);
    assert_eq!(unsafe { annotations::annotation_count(native.0, 0) }, 3);
    let mut reopened = open(path);
    assert!(reopened.overlays == state.overlays);
    reopened.save_pdf_to_path(path, None).unwrap();
    assert!(open(path).overlays == state.overlays);

    // Flattening removes the editable items and the file can then be saved.
    state.overlays.push(sample_overlay(OverlayKind::Redaction, [0.0, 0.0, 1.0, 0.3], "REDACTED"));
    let mut other = sample_overlay(OverlayKind::FormCheck, [0.2, 0.6, 0.25, 0.65], "Check");
    other.page_index = 1;
    state.overlays.push(other);
    assert!(state.record_edit());
    state.history.native_cache = None;
    state.flatten_current_page(null_mut());
    assert_eq!(state.overlays.len(), 1, "{:?}", state.status_msg);
    state.save_pdf_to_path(path, None).unwrap();
    assert_eq!(open(path).extract_page_text_at(0).unwrap().trim(), "");
    state.undo_redo(false);
    assert_eq!(state.overlays.len(), 5);
    assert!(state.extract_page_text_at(0).unwrap().contains("Rendering"));

    // Watermark and background are in the file, then do not leak to the next one.
    for behind in [false, true] {
        let mut state = open(source);
        state.page_bg_tint = Some((252, 248, 227));
        state.watermark_text = Some("기밀".into());
        state.watermark_settings.behind = behind;
        state.watermark_settings.opacity = 60.0;
        state.save_pdf_to_path(path, None).unwrap();
        assert!(!state.is_dirty());
        let saved = open(path);
        for index in 0..2 {
            let image = unsafe { raster(saved.doc, index) };
            assert_eq!(pixel(&image, 0.02, 0.98), [227, 248, 252], "background");
            // Text outside the watermark is black; the watermark is mid grey.
            let grey = image.2.chunks_exact(4).filter(|p| (90..130).contains(&p[0]) && p[2].abs_diff(p[0]) < 30).count();
            assert!(grey > 500, "watermark, page {index}, behind {behind}: {grey}");
        }
        assert!(saved.extract_page_text_at(0).unwrap().contains("Rendering"));
        state.load_file(source).unwrap();
        assert!(state.watermark_text.is_none() && state.page_bg_tint.is_none());
        assert!(state.watermark_settings == watermark::Settings::default());
    }
    // Reordering keeps bookmarks and metadata.
    let path = output.join("bookmarks.pdf");
    fs::write(&path, bookmarked_pdf()).unwrap();
    let mut state = open(path.to_str().unwrap());
    let places = |state: &AppState| state.bookmarks.iter().map(|b| (b.title.clone(), b.page_index)).collect::<Vec<_>>();
    assert_eq!(places(&state), [("One".to_string(), 0), ("Two".to_string(), 1)]);
    state.reorder_pages(&[1, 2, 0]).unwrap();
    assert_eq!(places(&state), [("One".to_string(), 2), ("Two".to_string(), 0)]);
    assert_eq!(state.get_meta_text("Title"), "Sample");
    let target = output.join("bookmarks-saved.pdf");
    state.save_pdf_to_path(target.to_str().unwrap(), None).unwrap();
    let saved = open(target.to_str().unwrap());
    assert_eq!(places(&saved), places(&state));
    assert_eq!(saved.get_meta_text("Title"), "Sample");
    assert!(state.reorder_pages(&[0, 0, 1]).is_err());
}

fn bookmarked_pdf() -> Vec<u8> {
    let objects = ["<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R>>", "<</Type/Pages/Count 3/Kids[3 0 R 4 0 R 5 0 R]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>", "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 400 200]>>", "<</Type/Outlines/First 7 0 R/Last 8 0 R/Count 2>>",
        "<</Title(One)/Parent 6 0 R/Next 8 0 R/Dest[3 0 R/Fit]>>", "<</Title(Two)/Parent 6 0 R/Prev 7 0 R/Dest[4 0 R/Fit]>>",
        "<</Title(Sample)>>"];
    let mut pdf = String::from("%PDF-1.7\n");
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, object));
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 10\n0000000000 65535 f \n");
    for offset in offsets { pdf.push_str(&format!("{offset:010} 00000 n \n")); }
    pdf.push_str(&format!("trailer\n<</Size 10/Root 1 0 R/Info 9 0 R>>\nstartxref\n{xref}\n%%EOF\n"));
    pdf.into_bytes()
}

fn dark_pixels(image: &(i32, i32, Vec<u8>), x: std::ops::Range<f64>, y: std::ops::Range<f64>) -> usize {
    let (w, h) = (image.0 as usize, image.1 as usize);
    (0..h).filter(|&py| y.contains(&(py as f64 / h as f64)))
        .flat_map(|py| (0..w).filter(|&px| x.contains(&(px as f64 / w as f64))).map(move |px| (py * w + px) * 4).collect::<Vec<_>>())
        .filter(|&at| image.2[at] < 128).count()
}

fn check_text_insertion() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output/korean.pdf");
    let path = path.to_str().unwrap();
    for rotation in 0..4 {
        for cropped in [false, true] {
            let mut state = AppState::new();
            unsafe {
                state.doc = FPDF_CreateNewDocument();
                let page = bake::Page(FPDFPage_New(state.doc, 0, 600.0, 800.0));
                FPDFPage_SetRotation(page.0, rotation);
                if cropped { FPDFPage_SetCropBox(page.0, 50.0, 60.0, 550.0, 740.0); }
            }
            state.page_count = 1;
            unsafe {
                let page = bake::Page::load(state.doc, 0).unwrap();
                text::insert(state.doc, &page, &[("한글 삽입 Test 123 뷁€", 60.0, 80.0)], 14.0).unwrap();
            }
            state.save_pdf_to_path(path, None).unwrap();
            assert!(fs::metadata(path).unwrap().len() < 60_000, "font is reduced to the used characters");
            let mut saved = AppState::new();
            saved.load_file(path).unwrap();
            let text = saved.extract_page_text_at(0).unwrap();
            assert!(text.contains("한글 삽입 Test 123 뷁€"), "{text:?}");
            let image = unsafe { raster(saved.doc, 0) };
            let (w, h) = (f64::from(image.0), f64::from(image.1));
            let inside = dark_pixels(&image, 58.0 / w..260.0 / w, 62.0 / h..88.0 / h);
            assert!(inside > 150, "visible, rotation {rotation}: {inside}");
            assert_eq!(inside, dark_pixels(&image, 0.0..1.0, 0.0..1.0), "nothing elsewhere, rotation {rotation}");
            // Characters must differ, unlike a row of empty boxes.
            let glyph = |n: f64| dark_pixels(&image, (60.0 + n * 14.0) / w..(74.0 + n * 14.0) / w, 62.0 / h..88.0 / h);
            assert_ne!(glyph(0.0), glyph(1.0));
        }
    }
    unsafe {
        let doc = annotations::PdfDocument(FPDF_CreateNewDocument());
        let page = bake::Page(FPDFPage_New(doc.0, 0, 600.0, 800.0));
        assert!(text::insert(doc.0, &page, &[("그림 😀", 60.0, 80.0)], 14.0).is_err(), "never inserts broken text");
        assert!(text::insert(doc.0, &page, &[("", 60.0, 80.0), ("plain\ttext", 60.0, 100.0)], 14.0).is_ok());
    }
}

fn check_protected_documents() {
    let output = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output");
    for name in ["rc4", "aes128", "aes256"] {
        let source = format!("{}/src/testdata/encrypted-{name}.pdf", env!("CARGO_MANIFEST_DIR"));
        let path = output.join(format!("protected-{name}.pdf"));
        let path = path.to_str().unwrap();
        for password in ["user-pw", "owner-pw"] {
            let pw = |text: &str| Some(CString::new(text).unwrap());
            let mut state = AppState::new();
            assert!(matches!(state.load_file_with(&source, None), Err(password::OpenError::Password)));
            assert!(matches!(state.load_file_with(&source, pw("wrong")), Err(password::OpenError::Password)));
            assert!(state.doc.is_null(), "a failed attempt changes nothing");
            assert!(state.load_file_with(&source, pw(password)).is_ok());
            assert!(state.is_protected());
            assert!(state.extract_page_text_at(0).unwrap().contains("Rendering"));

            assert!(state.record_edit());
            state.history.native_cache = None;
            unsafe {
                let page = bake::Page::load(state.doc, 0).unwrap();
                text::insert(state.doc, &page, &[("암호 문서", 60.0, 80.0)], 14.0).unwrap();
            }
            state.overlays.push(sample_overlay(OverlayKind::Highlight, [0.2, 0.5, 0.4, 0.55], ""));
            state.undo_redo(false);
            assert!(!state.extract_page_text_at(0).unwrap().contains("암호"));
            state.undo_redo(true);
            assert!(state.extract_page_text_at(0).unwrap().contains("암호 문서"), "undo works on protected files");
            state.reorder_pages(&[1, 0]).unwrap();
            state.save_pdf_to_path(path, None).unwrap();

            // The saved file keeps its protection, for both passwords.
            let mut saved = AppState::new();
            assert!(matches!(saved.load_file_with(path, None), Err(password::OpenError::Password)), "{name}");
            for again in ["user-pw", "owner-pw"] {
                let mut saved = AppState::new();
                let opened = saved.load_file_with(path, pw(again)).is_ok();
                println!("{name}: opened by {password}, saved copy opens by {again}: {opened}");
                if again == password {
                    assert!(opened);
                    assert!(saved.extract_page_text_at(1).unwrap().contains("암호 문서"));
                    assert_eq!(saved.overlays.len(), 1);
                }
            }
            state.overlays.push(sample_overlay(OverlayKind::Redaction, [0.0, 0.0, 1.0, 0.4], ""));
            state.save_pdf_to_path(path, None).unwrap();
            let mut saved = AppState::new();
            assert!(matches!(saved.load_file_with(path, None), Err(password::OpenError::Password)));
            assert!(saved.load_file_with(path, pw(password)).is_ok());
            state.try_flatten(0).unwrap();
            assert!(state.extract_page_text_at(1).unwrap().contains("암호 문서"));
        }
    }
    let damaged = output.join("damaged.pdf");
    fs::write(&damaged, b"not a pdf").unwrap();
    assert!(matches!(AppState::new().load_file_with(damaged.to_str().unwrap(), None), Err(password::OpenError::Other(_))));
}

// What the window would show: the page bitmap with every overlay on top.
unsafe fn screen(state: &mut AppState, hwnd: HWND) -> (i32, i32, Vec<u8>) {
    let (w, h) = (state.bmp_width, state.bmp_height);
    let window = GetDC(hwnd);
    let dc = CreateCompatibleDC(window);
    let bitmap = CreateCompatibleBitmap(window, w, h);
    let old = SelectObject(dc, bitmap as _);
    let mut info: BITMAPINFO = zeroed();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -h;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    StretchDIBits(dc, 0, 0, w, h, 0, 0, w, h, state.pixels.as_ptr() as _, &info, DIB_RGB_COLORS, SRCCOPY);
    highlight::draw(dc, 0, 0, state);
    pencil::draw(dc, 0, 0, state);
    draw_page_overlays_and_guides(dc, 0, 0, w, h, state);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    SelectObject(dc, old);
    GetDIBits(dc, bitmap as _, 0, h as u32, pixels.as_mut_ptr() as _, &mut info, DIB_RGB_COLORS);
    DeleteObject(bitmap as _);
    DeleteDC(dc);
    ReleaseDC(hwnd, window);
    (w, h, pixels)
}

fn check_view_geometry() {
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow;
        let hwnd = CreateWindowExW(0, to_wstring("STATIC").as_ptr(), to_wstring("").as_ptr(),
            WS_OVERLAPPEDWINDOW, 0, 0, 1400, 1000, null_mut(), null_mut(), GetModuleHandleW(null()), null());
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/regression-output/geometry.pdf");
        let path = path.to_str().unwrap();
        // Left half red, right half blue: shows position and direction.
        let mut picture = Vec::new();
        for _ in 0..4 { picture.extend([[0u8, 0, 255, 255]; 4].concat()); picture.extend([[255u8, 0, 0, 255]; 4].concat()); }
        for (spread, rotation, page_turn) in [(false, 0, 0), (false, 1, 0), (false, 2, 0), (false, 3, 0), (true, 0, 0), (true, 1, 0),
            (true, 2, 0), (true, 3, 0), (false, 0, 1), (false, 1, 1), (true, 3, 3), (true, 0, 2)] {
            let case = format!("spread {spread}, view {rotation}, page {page_turn}");
            let mut state = AppState::new();
            state.doc = FPDF_CreateNewDocument();
            for index in 0..2 {
                let page = bake::Page(FPDFPage_New(state.doc, index, 600.0, 800.0));
                FPDFPage_SetRotation(page.0, page_turn);
                text::insert(state.doc, &page, &[("Find me", 100.0, 300.0)], 20.0).unwrap();
            }
            state.page_count = 2;
            state.spread_mode = spread;
            state.rotation = rotation;
            state.primary_screen_height = 900;
            state.render_current_page(1400, 1000);
            state.last_draw_x = 100;
            state.last_draw_y = 70;
            let target = i32::from(spread);
            let at = |state: &AppState, x: f64, y: f64| {
                let bounds = state.visible_pages()[target as usize].1;
                let p = state.view_pixel(bounds, x, y);
                (p.x, p.y)
            };
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, &mut state as *mut _ as isize);
            let mouse = |msg, (x, y): (i32, i32)| wnd_proc(hwnd, msg, 0, (((y + 70) << 16) | (x + 100)) as LPARAM);
            let drag = |from, to| { mouse(WM_LBUTTONDOWN, from); mouse(WM_MOUSEMOVE, to); mouse(WM_LBUTTONUP, to); };
            let near = |o: &UserOverlay, want: [f64; 4]| [o.x1, o.y1, o.x2, o.y2].iter().zip(want).all(|(a, b)| (a - b).abs() < 0.006);

            state.active_tool = ActiveTool::RedactBox;
            drag(at(&state, 0.2, 0.1), at(&state, 0.4, 0.2));
            let mark = state.overlays.last().unwrap();
            assert_eq!(mark.page_index, target, "{case}");
            assert!(near(mark, [0.2, 0.1, 0.4, 0.2]), "{case}: {} {} {} {}", mark.x1, mark.y1, mark.x2, mark.y2);

            state.signatures.push(SignatureStampData { width: 8, height: 4, pm_bgra: picture.clone(), raw_bgra: picture.clone() });
            state.active_sig_idx = Some(0);
            state.active_tool = ActiveTool::PlaceSignature;
            drag(at(&state, 0.5, 0.5), at(&state, 0.7, 0.6));
            assert!(near(state.overlays.last().unwrap(), [0.5, 0.5, 0.7, 0.6]), "{case}");
            drag(at(&state, 0.55, 0.55), at(&state, 0.65, 0.65)); // move
            assert!(near(state.overlays.last().unwrap(), [0.6, 0.6, 0.8, 0.7]), "{case}");
            drag(at(&state, 0.8, 0.7), at(&state, 0.9, 0.8)); // resize
            assert!(near(state.overlays.last().unwrap(), [0.6, 0.6, 0.9, 0.8]), "{case}");

            state.active_tool = ActiveTool::FormCheckBox;
            drag(at(&state, 0.1, 0.8), at(&state, 0.15, 0.85));
            assert_eq!(state.overlays.last().unwrap().page_index, target);
            state.active_tool = ActiveTool::Pencil;
            drag(at(&state, 0.1, 0.9), at(&state, 0.4, 0.95));
            let stroke = state.overlays.last().unwrap();
            assert!(stroke.page_index == target && near(stroke, [0.1, 0.9, 0.4, 0.95]), "{case}");

            // Dragging outside the page never creates an item on it.
            let count = state.overlays.len();
            state.active_tool = ActiveTool::RedactBox;
            drag((-60, -20), (-40, -10));
            assert_eq!(state.overlays.len(), count, "{case}");

            // The highlight follows the text on the rotated page.
            let selection = state.build_text_selection(target, 0, 6).unwrap();
            assert!(state.highlight_selection(&selection, false));
            let mark = state.overlays.last().unwrap().clone();
            let page = bake::Page::load(state.doc, target).unwrap();
            let want = page.displayed_rect(&selection.rects[0]);
            drop(page);
            assert!((mark.x1 - want[0]).abs() < 0.01 && (mark.x2 - want[2]).abs() < 0.01
                && mark.y1 < want[3] && mark.y2 > want[1], "{case}");

            state.search_query = "Find".into();
            state.record_edit();
            let before = state.overlays.len();
            state.apply_search_redaction(hwnd);
            assert_eq!(state.overlays.len() - before, if spread { 2 } else { 1 }, "{case}");
            state.overlays.truncate(before);

            // Screen and saved file agree.
            state.render_current_page(1400, 1000);
            let shown = screen(&mut state, hwnd);
            let sample = |x: f64, y: f64| {
                let (px, py) = at(&state, x, y);
                let i = ((py * shown.0 + px) * 4) as usize;
                [shown.2[i], shown.2[i + 1], shown.2[i + 2]]
            };
            assert_eq!(sample(0.3, 0.15), [0, 0, 0], "{case}: redaction on screen");
            assert_eq!(sample(0.65, 0.75), [0, 0, 255], "{case}: signature left half");
            assert_eq!(sample(0.85, 0.75), [255, 0, 0], "{case}: signature right half");
            assert_eq!(sample(0.3, 0.35), [255, 255, 255], "{case}");
            state.overlays.retain(|o| o.kind != OverlayKind::Redaction);
            state.save_pdf_to_path(path, None).unwrap();
            let mut saved = AppState::new();
            saved.load_file(path).unwrap();
            let image = raster(saved.doc, target);
            assert_eq!(pixel(&image, 0.65, 0.75), [0, 0, 255], "{case}: saved");
            assert_eq!(pixel(&image, 0.85, 0.75), [255, 0, 0], "{case}: saved");
            assert!(saved.overlays == state.overlays.iter().filter(|o| !matches!(o.kind, OverlayKind::SignatureImage(_))).cloned().collect::<Vec<_>>(), "{case}");
            // Other viewers draw the highlight on the text.
            let bytes = fs::read(path).unwrap();
            let native = annotations::PdfDocument::from_bytes(&bytes).unwrap();
            let image = raster(native.0, target);
            let colored: Vec<_> = (0..image.0 * image.1).filter(|i| {
                let at = (i * 4) as usize;
                image.2[at + 2] > image.2[at].saturating_add(30) && image.2[at + 1] > 150
            }).map(|i| (f64::from(i % image.0) / f64::from(image.0), f64::from(i / image.0) / f64::from(image.1))).collect();
            let inside = colored.iter().filter(|(x, y)| (mark.x1 - 0.01..mark.x2 + 0.01).contains(x) && (mark.y1 - 0.01..mark.y2 + 0.01).contains(y)).count();
            let area = (mark.x2 - mark.x1) * (mark.y2 - mark.y1) * f64::from(image.0 * image.1);
            assert!(inside as f64 > area * 0.4 && inside == colored.len(), "{case}: {inside} of {} in {area}", colored.len());
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }

        // Items of older versions on a cropped page stay where they were drawn.
        let doc = annotations::PdfDocument(FPDF_CreateNewDocument());
        let page = bake::Page(FPDFPage_New(doc.0, 0, 600.0, 800.0));
        let legacy = sample_overlay(OverlayKind::Highlight, [0.5, 0.5, 0.6, 0.55], "");
        annotations::write_overlays(doc.0, std::slice::from_ref(&legacy)).unwrap();
        drop(page);
        let page = bake::Page::load(doc.0, 0).unwrap();
        FPDFPage_SetCropBox(page.0, 100.0, 100.0, 500.0, 700.0);
        drop(page);
        let moved = annotations::take_managed_overlays(doc.0);
        // 0.5 of 400 pt is x 200, a quarter into the area starting at 100.
        assert_eq!(moved.len(), 1);
        assert!((moved[0].x1 - 0.25).abs() < 0.001 && (moved[0].y1 - 400.0 / 600.0).abs() < 0.001);
        DestroyWindow(hwnd);
    }
}
