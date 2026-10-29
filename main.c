#ifndef UNICODE
#define UNICODE
#endif
#define _UNICODE
#include <windows.h>
#include <windowsx.h>
#include <commdlg.h>
#include <shellapi.h>
#include <stdio.h>
#include <stdlib.h>
#include <math.h>
#include "vendor/include/fpdfview.h"

enum { OPEN=100, PREV, NEXT, MINUS, PLUS, FIT, ROTATE };
static HWND window, label, buttons[7];
static FPDF_DOCUMENT doc;
static FPDF_PAGE page;
static FPDF_BITMAP bitmap;
static void *data;
static int index_, count, rotation, bw, bh, sx, sy;
static double zoom=1;
static BOOL fit=TRUE;
static wchar_t filename[32768];
static HFONT font;

static void error(const wchar_t *s) { MessageBoxW(window,s,L"DaPDF",MB_ICONERROR); }
static void clear_bitmap(void) { if(bitmap) FPDFBitmap_Destroy(bitmap); bitmap=NULL; bw=bh=0; }
static void limits(void) {
    RECT r; GetClientRect(window,&r);
    int vw=max(1,r.right), vh=max(1,r.bottom-60);
    sx=max(0,min(sx,max(0,bw-vw+40))); sy=max(0,min(sy,max(0,bh-vh+40)));
    SCROLLINFO si={sizeof(si),SIF_RANGE|SIF_PAGE|SIF_POS,0,max(0,bh+39),(UINT)vh,sy,0};
    SetScrollInfo(window,SB_VERT,&si,TRUE);
    si.nMax=max(0,bw+39); si.nPage=vw; si.nPos=sx; SetScrollInfo(window,SB_HORZ,&si,TRUE);
}
static void render(void) {
    clear_bitmap();
    if(page) {
        RECT r; GetClientRect(window,&r);
        double w=FPDF_GetPageWidth(page), h=FPDF_GetPageHeight(page);
        if(rotation%2) { double t=w; w=h; h=t; }
        if(w<=0 || h<=0) { error(L"페이지 크기가 올바르지 않습니다."); return; }
        if(fit) zoom=max(.05,min(6.0,(r.right-48)/w));
        double scale=zoom;
        // Bound allocations for exceptionally large pages (about 100 MB).
        if(w*h*scale*scale>25000000) scale=sqrt(25000000/(w*h));
        bw=max(1,(int)(w*scale)); bh=max(1,(int)(h*scale));
        bitmap=FPDFBitmap_Create(bw,bh,0);
        if(!bitmap) { bw=bh=0; error(L"페이지를 렌더링할 메모리가 부족합니다."); }
        else { FPDFBitmap_FillRect(bitmap,0,0,bw,bh,0xFFFFFFFF); FPDF_RenderPageBitmap(bitmap,page,0,0,bw,bh,rotation,FPDF_ANNOT); }
        zoom=scale;
    }
    limits();
    wchar_t text[128];
    if(doc) swprintf(text,128,L"%d / %d 페이지   ·   %.0f%%",index_+1,count,zoom*100);
    else wcscpy(text,L"PDF 파일을 열어 시작하세요");
    SetWindowTextW(label,text);
    for(int i=1;i<7;i++) EnableWindow(buttons[i],page!=NULL);
    EnableWindow(buttons[1],page && index_>0); EnableWindow(buttons[2],page && index_+1<count);
    InvalidateRect(window,NULL,FALSE);
}
static void navigate(int n) {
    if(!doc || n<0 || n>=count) return;
    FPDF_PAGE p=FPDF_LoadPage(doc,n);
    if(!p) { error(L"페이지를 읽을 수 없습니다."); return; }
    if(page) FPDF_ClosePage(page);
    page=p; index_=n; sx=sy=0; render();
}
static void open_path(const wchar_t *path) {
    // Memory loading preserves Korean and other Unicode Windows paths.
    HANDLE f=CreateFileW(path,GENERIC_READ,FILE_SHARE_READ,NULL,OPEN_EXISTING,0,NULL);
    if(f==INVALID_HANDLE_VALUE) { error(L"파일을 열 수 없습니다."); return; }
    LARGE_INTEGER size; DWORD got;
    if(!GetFileSizeEx(f,&size) || size.QuadPart<=0 || size.QuadPart>512LL*1024*1024) {
        CloseHandle(f); error(L"파일이 비어 있거나 지원 크기(512MB)를 초과합니다."); return;
    }
    void *bytes=malloc((size_t)size.QuadPart);
    if(!bytes || !ReadFile(f,bytes,(DWORD)size.QuadPart,&got,NULL) || got!=(DWORD)size.QuadPart) {
        free(bytes); CloseHandle(f); error(L"파일을 읽지 못했습니다."); return;
    }
    CloseHandle(f);
    FPDF_DOCUMENT next=FPDF_LoadMemDocument64(bytes,(size_t)size.QuadPart,NULL);
    if(!next) {
        unsigned long e=FPDF_GetLastError(); free(bytes);
        error(e==FPDF_ERR_PASSWORD?L"암호로 보호된 PDF는 현재 지원하지 않습니다.":L"올바른 PDF가 아니거나 파일이 손상되었습니다."); return;
    }
    int pages=FPDF_GetPageCount(next);
    FPDF_PAGE first=pages>0?FPDF_LoadPage(next,0):NULL;
    if(!first) { FPDF_CloseDocument(next); free(bytes); error(L"표시할 페이지가 없습니다."); return; }
    clear_bitmap(); if(page) FPDF_ClosePage(page); if(doc) FPDF_CloseDocument(doc); free(data);
    data=bytes; doc=next; page=first; count=pages; index_=rotation=sx=sy=0; fit=TRUE;
    lstrcpynW(filename,path,32768);
    const wchar_t *base=wcsrchr(path,L'\\'); wchar_t title[1024];
    swprintf(title,1024,L"DaPDF — %.950ls",base?base+1:path); SetWindowTextW(window,title); render();
}
static void choose(void) {
    wchar_t path[32768]=L"";
    OPENFILENAMEW of={0}; of.lStructSize=sizeof(of); of.hwndOwner=window;
    of.lpstrFilter=L"PDF 파일 (*.pdf)\0*.pdf\0모든 파일\0*.*\0"; of.lpstrFile=path; of.nMaxFile=32768;
    of.Flags=OFN_FILEMUSTEXIST|OFN_PATHMUSTEXIST|OFN_NOCHANGEDIR;
    if(GetOpenFileNameW(&of)) open_path(path);
}
static void command(int id) {
    if(id==OPEN) { choose(); return; } if(!page) return;
    switch(id) {
    case PREV: navigate(index_-1); return;
    case NEXT: navigate(index_+1); return;
    case MINUS: fit=FALSE; zoom=max(.1,zoom/1.2); break;
    case PLUS: fit=FALSE; zoom=min(6.0,zoom*1.2); break;
    case FIT: fit=TRUE; sx=sy=0; break;
    case ROTATE: rotation=(rotation+1)%4; sx=sy=0; break;
    default: return;
    } render();
}
static LRESULT CALLBACK proc(HWND hwnd,UINT msg,WPARAM wp,LPARAM lp) {
    switch(msg) {
    case WM_CREATE: {
        window=hwnd;
        font=CreateFontW(-16,0,0,0,FW_NORMAL,FALSE,FALSE,FALSE,DEFAULT_CHARSET,0,0,CLEARTYPE_QUALITY,0,L"Malgun Gothic");
        const wchar_t *names[]={L"PDF 열기",L"이전",L"다음",L"−",L"+",L"너비 맞춤",L"회전"};
        int widths[]={100,60,60,42,42,100,60}, x=12;
        for(int i=0;i<7;i++) { buttons[i]=CreateWindowW(L"BUTTON",names[i],WS_CHILD|WS_VISIBLE|BS_PUSHBUTTON,x,12,widths[i],34,hwnd,(HMENU)(INT_PTR)(OPEN+i),NULL,NULL); SendMessageW(buttons[i],WM_SETFONT,(WPARAM)font,TRUE); x+=widths[i]+6; }
        label=CreateWindowW(L"STATIC",L"",WS_CHILD|WS_VISIBLE,620,20,320,24,hwnd,NULL,NULL,NULL); SendMessageW(label,WM_SETFONT,(WPARAM)font,TRUE);
        DragAcceptFiles(hwnd,TRUE); return 0;
    }
    case WM_SIZE: if(page && fit) render(); else { limits(); InvalidateRect(hwnd,NULL,FALSE); } return 0;
    case WM_COMMAND: command(LOWORD(wp)); SetFocus(hwnd); return 0;
    case WM_DROPFILES: { wchar_t path[32768]; DragQueryFileW((HDROP)wp,0,path,32768); DragFinish((HDROP)wp); open_path(path); return 0; }
    case WM_KEYDOWN:
        if((GetKeyState(VK_CONTROL)&0x8000) && wp=='O') command(OPEN);
        else if(wp==VK_NEXT || wp==VK_RIGHT) command(NEXT);
        else if(wp==VK_PRIOR || wp==VK_LEFT) command(PREV);
        else if(wp==VK_HOME) navigate(0);
        else if(wp==VK_END) navigate(count-1);
        else if(wp==VK_ADD || wp==VK_OEM_PLUS) command(PLUS);
        else if(wp==VK_SUBTRACT || wp==VK_OEM_MINUS) command(MINUS);
        else if(wp=='F') command(FIT);
        else if(wp=='R') command(ROTATE);
        else if(wp==VK_DOWN || wp==VK_UP) { sy+=(wp==VK_DOWN?80:-80); limits(); InvalidateRect(hwnd,NULL,FALSE); }
        return 0;
    case WM_MOUSEWHEEL:
        if(GET_KEYSTATE_WPARAM(wp)&MK_CONTROL) command(GET_WHEEL_DELTA_WPARAM(wp)>0?PLUS:MINUS);
        else { sy-=GET_WHEEL_DELTA_WPARAM(wp); limits(); InvalidateRect(hwnd,NULL,FALSE); } return 0;
    case WM_VSCROLL: case WM_HSCROLL: {
        int bar=msg==WM_VSCROLL?SB_VERT:SB_HORZ;
        SCROLLINFO si={0}; si.cbSize=sizeof(si); si.fMask=SIF_ALL; GetScrollInfo(hwnd,bar,&si);
        int pos=si.nPos;
        switch(LOWORD(wp)) { case SB_LINEUP: pos-=50; break; case SB_LINEDOWN: pos+=50; break; case SB_PAGEUP: pos-=si.nPage; break; case SB_PAGEDOWN: pos+=si.nPage; break; case SB_THUMBTRACK: pos=si.nTrackPos; break; }
        if(bar==SB_VERT) sy=pos; else sx=pos; limits(); InvalidateRect(hwnd,NULL,FALSE); return 0;
    }
    case WM_ERASEBKGND: return 1;
    case WM_PAINT: {
        PAINTSTRUCT ps; HDC dc=BeginPaint(hwnd,&ps); RECT r; GetClientRect(hwnd,&r);
        FillRect(dc,&r,(HBRUSH)(COLOR_BTNFACE+1)); RECT view=r; view.top=60;
        HBRUSH bg=CreateSolidBrush(RGB(39,44,54)); FillRect(dc,&view,bg); DeleteObject(bg);
        if(bitmap) {
            BITMAPINFO bi={0}; bi.bmiHeader.biSize=sizeof(BITMAPINFOHEADER); bi.bmiHeader.biWidth=bw; bi.bmiHeader.biHeight=-bh; bi.bmiHeader.biPlanes=1; bi.bmiHeader.biBitCount=32; bi.bmiHeader.biCompression=BI_RGB;
            int x=max(20,(r.right-bw)/2)-sx, y=80-sy;
            IntersectClipRect(dc,0,60,r.right,r.bottom);
            SetDIBitsToDevice(dc,x,y,bw,bh,0,0,0,bh,FPDFBitmap_GetBuffer(bitmap),&bi,DIB_RGB_COLORS);
        } else {
            SelectObject(dc,font); SetBkMode(dc,TRANSPARENT); SetTextColor(dc,RGB(220,225,235));
            DrawTextW(dc,L"DaPDF\n\nPDF 파일을 여기에 놓거나\nPDF 열기 버튼을 누르세요.\n\nCtrl+O  열기  ·  Ctrl+휠  확대/축소",-1,&view,DT_CENTER|DT_VCENTER|DT_WORDBREAK);
        }
        EndPaint(hwnd,&ps); return 0;
    }
    case WM_GETMINMAXINFO: ((MINMAXINFO*)lp)->ptMinTrackSize.x=1000; ((MINMAXINFO*)lp)->ptMinTrackSize.y=400; return 0;
    case WM_DESTROY: clear_bitmap(); if(page) FPDF_ClosePage(page); if(doc) FPDF_CloseDocument(doc); free(data); DeleteObject(font); PostQuitMessage(0); return 0;
    } return DefWindowProcW(hwnd,msg,wp,lp);
}
int WINAPI wWinMain(HINSTANCE instance,HINSTANCE previous,PWSTR args,int show) {
    (void)previous; (void)args;
    SetProcessDPIAware(); FPDF_InitLibrary();
    WNDCLASSW wc={0}; wc.lpfnWndProc=proc; wc.hInstance=instance; wc.lpszClassName=L"DaPDFWindow"; wc.hCursor=LoadCursor(NULL,IDC_ARROW); wc.hIcon=LoadIcon(NULL,IDI_APPLICATION);
    if(!RegisterClassW(&wc)) { FPDF_DestroyLibrary(); return 1; }
    HWND hwnd=CreateWindowW(wc.lpszClassName,L"DaPDF",WS_OVERLAPPEDWINDOW|WS_VSCROLL|WS_HSCROLL,CW_USEDEFAULT,CW_USEDEFAULT,1120,820,NULL,NULL,instance,NULL);
    if(!hwnd) { FPDF_DestroyLibrary(); return 1; }
    ShowWindow(hwnd,show); render();
    int argc; LPWSTR *argv=CommandLineToArgvW(GetCommandLineW(),&argc); if(argv && argc>1) open_path(argv[1]); if(argv) LocalFree(argv);
    MSG msg; while(GetMessageW(&msg,NULL,0,0)>0) { TranslateMessage(&msg); DispatchMessageW(&msg); }
    FPDF_DestroyLibrary(); return 0;
}
