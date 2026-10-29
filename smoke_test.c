/* Integration check: real PDF loading, rendering and viewer transitions. */
#define wWinMain viewer_entry
#include "main.c"
#undef wWinMain
#include <assert.h>
int main(void) {
    FPDF_InitLibrary();
    WNDCLASSW wc={0}; wc.lpfnWndProc=proc; wc.hInstance=GetModuleHandleW(NULL); wc.lpszClassName=L"DaPDFTest";
    assert(RegisterClassW(&wc));
    window=CreateWindowW(wc.lpszClassName,L"Test",WS_OVERLAPPEDWINDOW,0,0,1100,800,NULL,NULL,wc.hInstance,NULL);
    assert(window);
    open_path(L"test-한글.pdf"); assert(doc && page && bitmap && count==2);
    assert(bw>100 && bh>100);
    unsigned char *pixels=FPDFBitmap_GetBuffer(bitmap);
    int stride=FPDFBitmap_GetStride(bitmap), dark=0;
    for(int y=0;y<bh;y++) for(int x=0;x<bw;x++) if(pixels[y*stride+x*4]<100) dark++;
    assert(dark>20);
    command(NEXT); assert(index_==1 && bitmap);
    command(NEXT); assert(index_==1);
    command(PREV); assert(index_==0);
    command(PLUS); assert(!fit && bitmap);
    command(ROTATE); assert(rotation==1 && bitmap);
    command(FIT); assert(fit && bitmap);
    DestroyWindow(window); FPDF_DestroyLibrary();
    puts("PASS: Unicode path, 2 pages, visible pixels, navigation bounds, zoom, rotation, fit, cleanup");
    return 0;
}
