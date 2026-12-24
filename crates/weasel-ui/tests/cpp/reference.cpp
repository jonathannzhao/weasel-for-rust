// Runs the original C++ window code on test cases written by tests/against_cpp.rs and
// writes down its rectangles and pixels. The sources under upstream/ are compiled as they
// are; this file only replaces what surrounds them: the DPI of the screen and the screen.
//
// Usage: reference.exe cases.bin results.bin first-case
//
// Each result: number of integers, integers, width, height, pixels (premultiplied BGRA).

#define NOMINMAX_NOT
#include <windows.h>
#include <atltypes.h>
#include <d2d1_2.h>
#include <d3d11_2.h>
#include <dcomp.h>
#include <dwrite_2.h>
#include <dxgi1_3.h>
#include <wincodec.h>
#include <resource.h>
#include <windowsx.h>
#include <wrl.h>
#include <wrl/client.h>
#include <algorithm>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <functional>
#include <iomanip>
#include <map>
#include <memory>
#include <mutex>
#include <regex>
#include <sstream>
#include <string>
#include <thread>
#include <vector>

#define private public
#define protected public
// Compiled as part of this file: access rights are part of the names of member functions.
#include "../../../../upstream/weasel/WeaselUI/WeaselPanel.cpp"
#undef private
#undef protected

using namespace weasel;

// Presenting is the only thing the panel wants from its swap chain while painting. Not doing
// it leaves the picture in the buffer, where it can be read.
struct NoScreen : IDXGISwapChain1 {
  STDMETHODIMP QueryInterface(REFIID, void**) override { return E_NOINTERFACE; }
  STDMETHODIMP_(ULONG) AddRef() override { return 2; }
  STDMETHODIMP_(ULONG) Release() override { return 1; }
  STDMETHODIMP SetPrivateData(REFGUID, UINT, const void*) override { return E_NOTIMPL; }
  STDMETHODIMP SetPrivateDataInterface(REFGUID, const IUnknown*) override { return E_NOTIMPL; }
  STDMETHODIMP GetPrivateData(REFGUID, UINT*, void*) override { return E_NOTIMPL; }
  STDMETHODIMP GetParent(REFIID, void**) override { return E_NOTIMPL; }
  STDMETHODIMP GetDevice(REFIID, void**) override { return E_NOTIMPL; }
  STDMETHODIMP Present(UINT, UINT) override { return S_OK; }
  STDMETHODIMP GetBuffer(UINT, REFIID, void**) override { return E_NOTIMPL; }
  STDMETHODIMP SetFullscreenState(BOOL, IDXGIOutput*) override { return E_NOTIMPL; }
  STDMETHODIMP GetFullscreenState(BOOL*, IDXGIOutput**) override { return E_NOTIMPL; }
  STDMETHODIMP GetDesc(DXGI_SWAP_CHAIN_DESC*) override { return E_NOTIMPL; }
  STDMETHODIMP ResizeBuffers(UINT, UINT, UINT, DXGI_FORMAT, UINT) override { return E_NOTIMPL; }
  STDMETHODIMP ResizeTarget(const DXGI_MODE_DESC*) override { return E_NOTIMPL; }
  STDMETHODIMP GetContainingOutput(IDXGIOutput**) override { return E_NOTIMPL; }
  STDMETHODIMP GetFrameStatistics(DXGI_FRAME_STATISTICS*) override { return E_NOTIMPL; }
  STDMETHODIMP GetLastPresentCount(UINT*) override { return E_NOTIMPL; }
  STDMETHODIMP GetDesc1(DXGI_SWAP_CHAIN_DESC1*) override { return E_NOTIMPL; }
  STDMETHODIMP GetFullscreenDesc(DXGI_SWAP_CHAIN_FULLSCREEN_DESC*) override { return E_NOTIMPL; }
  STDMETHODIMP GetHwnd(HWND*) override { return E_NOTIMPL; }
  STDMETHODIMP GetCoreWindow(REFIID, void**) override { return E_NOTIMPL; }
  STDMETHODIMP Present1(UINT, UINT, const DXGI_PRESENT_PARAMETERS*) override { return S_OK; }
  STDMETHODIMP_(BOOL) IsTemporaryMonoSupported() override { return FALSE; }
  STDMETHODIMP GetRestrictToOutput(IDXGIOutput**) override { return E_NOTIMPL; }
  STDMETHODIMP SetBackgroundColor(const DXGI_RGBA*) override { return E_NOTIMPL; }
  STDMETHODIMP GetBackgroundColor(DXGI_RGBA*) override { return E_NOTIMPL; }
  STDMETHODIMP SetRotation(DXGI_MODE_ROTATION) override { return E_NOTIMPL; }
  STDMETHODIMP GetRotation(DXGI_MODE_ROTATION*) override { return E_NOTIMPL; }
};

struct Reader {
  std::vector<uint8_t> data;
  size_t at = 0;
  uint8_t u8() { return data.at(at++); }
  bool flag() { return u8() != 0; }
  int32_t i32() {
    int32_t v;
    memcpy(&v, &data.at(at + 3) - 3, 4);
    at += 4;
    return v;
  }
  std::wstring str() {
    std::wstring s(i32(), L'\0');
    for (auto& c : s) {
      c = u8();
      c |= u8() << 8;
    }
    return s;
  }
  Text text() {
    Text t(str());
    for (int n = u8(); n > 0; --n) {
      TextAttribute a;
      a.range.start = i32();
      a.range.end = i32();
      a.range.cursor = i32();
      a.type = (TextAttributeType)u8();
      t.attributes.push_back(a);
    }
    return t;
  }
  std::vector<Text> texts() {
    std::vector<Text> v(i32());
    for (auto& t : v)
      t = text();
    return v;
  }
  // Field order of UIStyle::encode in weasel-ipc.
  UIStyle style() {
    UIStyle s;
    for (auto p : {&s.font_face, &s.label_font_face, &s.comment_font_face, &s.current_zhung_icon,
                   &s.current_ascii_icon, &s.current_half_icon, &s.current_full_icon,
                   &s.label_text_format, &s.mark_text})
      *p = str();
    for (auto p : {&s.inline_preedit, &s.display_tray_icon, &s.ascii_tip_follow_cursor,
                   &s.paging_on_scroll, &s.enhanced_position, &s.click_to_capture,
                   &s.vertical_text_left_to_right, &s.vertical_text_with_wrap,
                   &s.vertical_right_to_left, &s.vertical_auto_reverse})
      *p = flag();
    s.hover_type = (UIStyle::HoverType)i32();
    s.antialias_mode = (UIStyle::AntiAliasMode)i32();
    s.preedit_type = (UIStyle::PreeditType)i32();
    s.layout_type = (UIStyle::LayoutType)i32();
    s.align_type = (UIStyle::LayoutAlignType)i32();
    for (auto p :
         {&s.font_point, &s.label_font_point, &s.comment_font_point,
          &s.candidate_abbreviate_length, &s.min_width, &s.max_width, &s.min_height,
          &s.max_height, &s.border, &s.margin_x, &s.margin_y, &s.spacing, &s.candidate_spacing,
          &s.hilite_spacing, &s.hilite_padding_x, &s.hilite_padding_y, &s.round_corner,
          &s.round_corner_ex, &s.shadow_radius, &s.shadow_offset_x, &s.shadow_offset_y,
          &s.text_color, &s.candidate_text_color, &s.candidate_back_color,
          &s.candidate_shadow_color, &s.candidate_border_color, &s.label_text_color,
          &s.comment_text_color, &s.back_color, &s.shadow_color, &s.border_color,
          &s.hilited_text_color, &s.hilited_back_color, &s.hilited_shadow_color,
          &s.hilited_candidate_text_color, &s.hilited_candidate_back_color,
          &s.hilited_candidate_shadow_color, &s.hilited_candidate_border_color,
          &s.hilited_label_text_color, &s.hilited_comment_text_color, &s.hilited_mark_color,
          &s.prevpage_color, &s.nextpage_color, &s.client_caps, &s.baseline, &s.linespacing})
      *p = i32();
    return s;
  }
};

static std::vector<int32_t> out;

static void rect(const CRect& r) {
  out.insert(out.end(), {r.left, r.top, r.right, r.bottom});
}

static int flags(const IsToRoundStruct& r) {
  return r.IsTopLeftNeedToRound | r.IsBottomLeftNeedToRound << 1 | r.IsTopRightNeedToRound << 2 |
         r.IsBottomRightNeedToRound << 3 | r.Hemispherical << 4;
}

// Field order of `numbers` in offscreen.rs.
static void numbers(Layout& l, int n) {
  auto size = l.GetContentSize();
  out.insert(out.end(), {size.cx, size.cy, l.offsetX, l.offsetY, l.mark_width, l.mark_height,
                         l.mark_gap});
  rect(l.GetContentRect());
  rect(l.GetPreeditRect());
  rect(l.GetAuxiliaryRect());
  rect(l.GetPreeditBeforeRect());
  rect(l.GetPreeditHiliteRect());
  rect(l.GetPreeditAfterRect());
  rect(l.GetAuxBeforeRect());
  rect(l.GetAuxHiliteRect());
  rect(l.GetAuxAfterRect());
  rect(l.GetStatusIconRect());
  rect(l.GetPrepageRect());
  rect(l.GetNextpageRect());
  for (int i = 0; i < n; ++i) {
    rect(l.GetCandidateRect(i));
    rect(l.GetCandidateLabelRect(i));
    rect(l.GetCandidateTextRect(i));
    rect(l.GetCandidateCommentRect(i));
  }
  out.push_back(flags(l.GetTextRoundInfo()));
  for (int i = 0; i < n; ++i)
    out.push_back(flags(l.GetRoundInfo(i)));
}

static volatile int current = -1;

static const wchar_t* results;

static bool save() {
  FILE* f = _wfopen(results, L"wb");
  if (!f)
    return false;
  fwrite(out.data(), 4, out.size(), f);
  return fclose(f) == 0;
}

// Some contents keep the font search of the full-screen layouts busy for ever. Then this
// writes down what there is and the other side starts again behind that case.
static void watch() {
  for (int last = -1;; last = current) {
    Sleep(2000);
    if (current == last) {
      printf("case %d: stuck\n", last);
      fflush(stdout);
      save();
      TerminateProcess(GetCurrentProcess(), 9);
    }
  }
}

static int run(int argc, wchar_t** argv) {
  if (argc < 4)
    return 2;
  results = argv[2];
  const int first = _wtoi(argv[3]);
  std::thread(watch).detach();
  CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
  Reader in;
  if (FILE* f = _wfopen(argv[1], L"rb")) {
    uint8_t buf[65536];
    while (size_t n = fread(buf, 1, sizeof buf, f))
      in.data.insert(in.data.end(), buf, buf + n);
    fclose(f);
  }
  // The original finds the monitor through a dangling reference; tell the other side which
  // screen it will have got. There is one per run.
  RECT work{};
  SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0);
  const int count = in.i32();
  out = {work.right - work.left, work.bottom - work.top, GetSystemMetrics(SM_CXICON)};
  static NoScreen no_screen;
  double paint_ms = 0;
  for (int k = 0; k < count; ++k) {
    current = k;
    const int dpi = in.i32();
    const bool pixels = in.flag();
    const bool reversed = in.flag();
    const int hover = in.i32();
    // Leaked on purpose: the destructor of a panel throws the shared device away, and
    // making a new one for every case would take minutes.
    UI& ui = *new UI;
    ui.InServer() = in.flag();
    ui.style() = in.style();
    ui.ctx().preedit = in.text();
    ui.ctx().aux = in.text();
    auto& info = ui.ctx().cinfo;
    info.currentPage = in.i32();
    info.is_last_page = in.flag();
    info.totalPages = in.i32();
    info.highlighted = in.i32();
    info.candies = in.texts();
    info.comments = in.texts();
    info.labels = in.texts();
    auto& status = ui.status();
    status.schema_name = in.str();
    status.schema_id = in.str();
    status.ascii_mode = in.flag();
    status.composing = in.flag();
    status.disabled = in.flag();
    status.full_shape = in.flag();
    status.type = (IconType)in.u8();

    if (k < first)
      continue;

    // The window exists but is never shown.
    WeaselPanel& panel = *new WeaselPanel(ui);
    if (!panel.Create(nullptr, false))
      return 3;
    auto& d2d = *panel.m_pD2D;
    d2d.m_dpiX = d2d.m_dpiY = (float)dpi;
    d2d.m_dpiScaleFontPoint = d2d.m_dpiY / 72.0f;
    d2d.m_dpiScaleLayout = d2d.m_dpiY / 96.0;
    d2d.textFormatCache.clear();
    d2d.InitDirectWriteResources();
    panel.m_ostyle = ui.style();
    const auto begin = std::chrono::steady_clock::now();
    panel._UpdateHideCandidates();
    panel._CreateLayout();
    panel.m_layout->DoLayout();
    const size_t mark = out.size();
    out.push_back(0);
    numbers(*panel.m_layout, panel.m_candidateCount);
    out[mark] = (int32_t)(out.size() - mark - 1);
    if (!pixels || !panel._ResizeWindow()) {
      out.insert(out.end(), {0, 0});
      panel.DestroyWindow();
      continue;
    }
    // The device context is created with the antialias mode of the style.
    auto real = d2d.swapChain;
    d2d.swapChain = &no_screen;
    panel.m_istorepos = reversed;
    panel.m_hoverIndex = hover;
    panel.DoPaint();
    paint_ms += std::chrono::duration<double, std::milli>(std::chrono::steady_clock::now() - begin)
                    .count();
    d2d.swapChain = real;
    const auto size = d2d.bitmap->GetPixelSize();
    out.insert(out.end(), {(int32_t)size.width, (int32_t)size.height});
    D2D1_BITMAP_PROPERTIES1 props = {};
    props.pixelFormat = d2d.bitmap->GetPixelFormat();
    props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
    ComPtr<ID2D1Bitmap1> copy;
    D2D1_MAPPED_RECT map{};
    if (FAILED(d2d.dc->CreateBitmap(size, nullptr, 0, props, &copy)) ||
        FAILED(copy->CopyFromBitmap(nullptr, d2d.bitmap.Get(), nullptr)) ||
        FAILED(copy->Map(D2D1_MAP_OPTIONS_READ, &map)))
      return 4;
    for (UINT y = 0; y < size.height; ++y) {
      auto row = reinterpret_cast<int32_t*>(map.bits + y * map.pitch);
      out.insert(out.end(), row, row + size.width);
    }
    copy->Unmap();
    panel.DestroyWindow();
  }
  if (!save())
    return 5;
  printf("%d cases, %.3f ms layout and painting per case\n", count, paint_ms / count);
  fflush(stdout);
  // An ordinary exit trips over the leaked panels.
  TerminateProcess(GetCurrentProcess(), 0);
  return 0;
}

int wmain(int argc, wchar_t** argv) {
  try {
    return run(argc, argv);
  } catch (const ComException& e) {
    printf("case %d: HRESULT %08lx\n", current, e.result);
  } catch (const std::exception& e) {
    printf("case %d: %s\n", current, e.what());
  }
  return 1;
}
