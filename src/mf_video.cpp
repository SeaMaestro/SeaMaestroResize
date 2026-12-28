// Media Foundation is optional even on Windows. No MF imports in the PE loader.
// The caller owns the file selection, schedule, memory budget and output.
#define NOMINMAX
#include <windows.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mferror.h>
#include <mfreadwrite.h>
#include <wrl/client.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <new>

using Microsoft::WRL::ComPtr;
#define CHECK(x) do { HRESULT hr_ = (x); if (FAILED(hr_)) return hr_; } while (0)

struct VideoInfo {
    UINT32 width, height, rotation, par_x, par_y;
    UINT32 matrix, range, transfer, nv12;
    INT64 duration;
};

static UINT32 attr(IMFMediaType *t, REFGUID k, UINT32 fallback = 0) {
    UINT32 v;
    return SUCCEEDED(t->GetUINT32(k, &v)) ? v : fallback;
}

// At most one read outstanding. The callback owns the sample until handoff,
// and never accesses the consumer or any Rust allocation during shutdown.
struct Callback final : IMFSourceReaderCallback {
    volatile LONG refs = 1;
    HANDLE ready = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    HANDLE flushed = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    ComPtr<IMFSample> sample;
    HRESULT status = E_PENDING;
    DWORD flags = 0;
    LONGLONG pts = 0;
    ~Callback() {
        if (ready) CloseHandle(ready);
        if (flushed) CloseHandle(flushed);
    }
    ULONG STDMETHODCALLTYPE AddRef() override { return InterlockedIncrement(&refs); }
    ULONG STDMETHODCALLTYPE Release() override {
        LONG n = InterlockedDecrement(&refs);
        if (!n) delete this;
        return n;
    }
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID id, void **out) override {
        if (!out) return E_POINTER;
        *out = nullptr;
        if (id != __uuidof(IUnknown) && id != __uuidof(IMFSourceReaderCallback))
            return E_NOINTERFACE;
        *out = static_cast<IMFSourceReaderCallback *>(this);
        AddRef();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnReadSample(HRESULT hr, DWORD, DWORD f, LONGLONG t, IMFSample *s) override {
        status = hr;
        flags = f;
        pts = t;
        sample = s;
        SetEvent(ready);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnFlush(DWORD) override {
        SetEvent(flushed);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnEvent(DWORD, IMFMediaEvent *) override { return S_OK; }
};

struct Layout {
    UINT32 width = 0, height = 0, left = 0, top = 0;
    LONG stride = 0;
    UINT32 matrix = 0, range = 0;
};

struct Reader {
    decltype(&MFShutdown) shutdown = nullptr;
    bool com = false, started = false, reading = false, eof = false, fixed = false;
    ComPtr<Callback> cb;
    ComPtr<IMFSourceReader> src;
    ComPtr<IMFSample> current;
    Layout active{}, pending{};
    UINT32 coded_w = 0, coded_h = 0;
    MFVideoArea native_area{};
    bool nv = false;
    VideoInfo info{};

    ~Reader() {
        current.Reset();
        src.Reset();
        cb.Reset();
        if (started) shutdown();
        if (com) CoUninitialize();
    }

    bool can_nv12() const {
        // The coded frame may be even while its displayed subrectangle
        // does not align with the 2x2 chroma grid. Negotiate RGB up front.
        return !((coded_w | coded_h | native_area.Area.cx | native_area.Area.cy |
                  native_area.OffsetX.value | native_area.OffsetY.value) & 1);
    }

    HRESULT visible(Layout& next, MFVideoArea area, bool reported) {
        if (!reported) {
            area = {};
            // The decoder can supply the entire coded surface, or deliver
            // the visible rectangle already cropped. Never crop twice.
            if (native_area.Area.cx > 0 && native_area.Area.cy > 0) {
                if (next.width == coded_w && next.height == coded_h) {
                    area = native_area;
                } else if (next.width == UINT32(native_area.Area.cx) &&
                           next.height == UINT32(native_area.Area.cy)) {
                    area.Area = native_area.Area;
                }
            }
            if (!area.Area.cx) {
                area.Area.cx = LONG(next.width);
                area.Area.cy = LONG(next.height);
                if (info.width != next.width || info.height != next.height)
                    return MF_E_INVALIDMEDIATYPE;
            }
        }
        {
            if (area.OffsetX.value < 0 || area.OffsetY.value < 0 ||
                area.OffsetX.fract || area.OffsetY.fract || area.Area.cx <= 0 || area.Area.cy <= 0)
                return MF_E_INVALIDMEDIATYPE;
            // HEVC can announce the coded (padded) extent as its native size.
            // Accept a smaller display aperture until the first sample only.
            const auto w = UINT32(area.Area.cx), h = UINT32(area.Area.cy);
            if (w > coded_w || h > coded_h || (nv && ((w | h) & 1)) ||
                (fixed && (w != info.width || h != info.height))) return MF_E_INVALIDMEDIATYPE;
            info.width = w;
            info.height = h;
            next.left = area.OffsetX.value;
            next.top = area.OffsetY.value;
        }
        if (next.left + info.width > next.width || next.top + info.height > next.height ||
            (nv && ((next.left | next.top) & 1))) return MF_E_INVALIDMEDIATYPE;
        return S_OK;
    }

    HRESULT layout() {
        ComPtr<IMFMediaType> t;
        CHECK(src->GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM, &t));
        GUID sub{};
        CHECK(t->GetGUID(MF_MT_SUBTYPE, &sub));
        if (sub != (nv ? MFVideoFormat_NV12 : MFVideoFormat_RGB32)) return MF_E_INVALIDMEDIATYPE;
        UINT64 size = 0;
        CHECK(t->GetUINT64(MF_MT_FRAME_SIZE, &size));
        Layout next{};
        next.width = UINT32(size >> 32);
        next.height = UINT32(size);
        if (next.width > 32768 || next.height > 32768 ||
            (nv && ((next.width | next.height) & 1))) return MF_E_INVALIDMEDIATYPE;
        // H.264 may expose padded surfaces only on the first ReadSample.
        MFVideoArea area{};
        const auto hr = t->GetBlob(MF_MT_MINIMUM_DISPLAY_APERTURE, reinterpret_cast<BYTE*>(&area), sizeof(area), nullptr);
        CHECK(visible(next, area, SUCCEEDED(hr)));
        next.stride = LONG(attr(t.Get(), MF_MT_DEFAULT_STRIDE, nv ? next.width : next.width * 4));
        next.matrix = attr(t.Get(), MF_MT_YUV_MATRIX);
        next.range = attr(t.Get(), MF_MT_VIDEO_NOMINAL_RANGE);
        const auto transfer = attr(t.Get(), MF_MT_TRANSFER_FUNCTION);
        if (transfer == MFVideoTransFunc_2084 || transfer == MFVideoTransFunc_HLG) return MF_E_UNSUPPORTED_FORMAT;
        pending = next;
        return S_OK;
    }

    HRESULT open(const wchar_t *path) {
        CHECK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
        com = true;
        // COM cleanup can still read mfreadwrite after the reader is gone.
        // Load on the first video only and keep one reference per process.
        // Each reader still balances its own MFStartup and CoInitializeEx.
        static const HMODULE plat = LoadLibraryExW(L"mfplat.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        static const HMODULE rw = LoadLibraryExW(L"mfreadwrite.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!plat || !rw) return HRESULT_FROM_WIN32(ERROR_MOD_NOT_FOUND);
#define GET(lib, fn) auto p##fn = reinterpret_cast<decltype(&fn)>(GetProcAddress(lib, #fn)); \
        if (!p##fn) return HRESULT_FROM_WIN32(ERROR_PROC_NOT_FOUND)
        GET(plat, MFStartup);
        GET(plat, MFShutdown);
        GET(plat, MFCreateAttributes);
        GET(plat, MFCreateFile);
        GET(plat, MFCreateMediaType);
        GET(rw, MFCreateSourceReaderFromByteStream);
#undef GET
        shutdown = pMFShutdown;
        CHECK(pMFStartup(MF_VERSION, MFSTARTUP_LITE));
        started = true;
        ComPtr<IMFByteStream> stream;
        CHECK(pMFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST,
                           MF_FILEFLAGS_NONE, path, &stream));
        cb.Attach(new(std::nothrow) Callback);
        if (!cb || !cb->ready || !cb->flushed) return E_OUTOFMEMORY;
        ComPtr<IMFAttributes> opts;
        CHECK(pMFCreateAttributes(&opts, 3));
        CHECK(opts->SetUnknown(MF_SOURCE_READER_ASYNC_CALLBACK, cb.Get()));
        CHECK(opts->SetUINT32(MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, TRUE));
        CHECK(opts->SetUINT32(MF_SOURCE_READER_DISABLE_DXVA, TRUE));
        CHECK(pMFCreateSourceReaderFromByteStream(stream.Get(), opts.Get(), &src));
        constexpr DWORD video = MF_SOURCE_READER_FIRST_VIDEO_STREAM;
        CHECK(src->SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS, FALSE));
        CHECK(src->SetStreamSelection(video, TRUE));

        ComPtr<IMFMediaType> native, type, output;
        CHECK(src->GetNativeMediaType(video, 0, &native));
        info.transfer = attr(native.Get(), MF_MT_TRANSFER_FUNCTION);
        if (info.transfer == MFVideoTransFunc_2084 || info.transfer == MFVideoTransFunc_HLG)
            return MF_E_UNSUPPORTED_FORMAT;
        info.rotation = attr(native.Get(), MF_MT_VIDEO_ROTATION);
        UINT64 size = 0;
        CHECK(native->GetUINT64(MF_MT_FRAME_SIZE, &size));
        info.width = UINT32(size >> 32);
        info.height = UINT32(size);
        if (!info.width || !info.height || info.width > 32768 || info.height > 32768 ||
            UINT64(info.width) * info.height > 100000000) return MF_E_INVALIDMEDIATYPE;
        coded_w = info.width;
        coded_h = info.height;
        if (FAILED(native->GetBlob(MF_MT_MINIMUM_DISPLAY_APERTURE,
            reinterpret_cast<BYTE*>(&native_area), sizeof(native_area), nullptr))) native_area = {};
        UINT64 aspect = 0;
        native->GetUINT64(MF_MT_PIXEL_ASPECT_RATIO, &aspect);
        info.par_x = UINT32(aspect >> 32);
        info.par_y = UINT32(aspect);
        if (!info.par_x || !info.par_y) info.par_x = info.par_y = 1;
        CHECK(pMFCreateMediaType(&type));
        CHECK(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
        CHECK(type->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12));
        if (!can_nv12() || FAILED(src->SetCurrentMediaType(video, nullptr, type.Get()))) {
            CHECK(type->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_RGB32));
            CHECK(src->SetCurrentMediaType(video, nullptr, type.Get()));
        }
        CHECK(src->GetCurrentMediaType(video, &output));
        GUID sub{};
        CHECK(output->GetGUID(MF_MT_SUBTYPE, &sub));
        nv = sub == MFVideoFormat_NV12;
        if (!nv && sub != MFVideoFormat_RGB32) return MF_E_INVALIDMEDIATYPE;
        info.nv12 = nv;
        CHECK(layout());
        info.range = attr(native.Get(), MF_MT_VIDEO_NOMINAL_RANGE, attr(output.Get(), MF_MT_VIDEO_NOMINAL_RANGE));
        info.matrix = attr(native.Get(), MF_MT_YUV_MATRIX, attr(output.Get(), MF_MT_YUV_MATRIX));
        PROPVARIANT v{};
        if (SUCCEEDED(src->GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE, MF_PD_DURATION, &v))
            && v.vt == VT_UI8 && v.uhVal.QuadPart <= INT64_MAX)
            info.duration = INT64(v.uhVal.QuadPart);
        PropVariantClear(&v);
        return S_OK;
    }
};

// Bound delayed shutdown to one reader, even for a whole folder of bad
// streams. An MF work-queue callback must never call MFShutdown itself.
static volatile LONG draining = 0;
extern "C" HRESULT sm_video_open(const wchar_t *path, Reader **p, VideoInfo *info) {
    if (InterlockedCompareExchange(&draining, 0, 0)) return MF_E_NOTACCEPTING;
    auto *reader = new(std::nothrow) Reader;
    if (!reader) return E_OUTOFMEMORY;
    HRESULT hr = reader->open(path);
    if (FAILED(hr)) { delete reader; return hr; }
    *info = reader->info;
    *p = reader;
    return S_OK;
}
extern "C" HRESULT sm_video_close(Reader *r) {
    if (!r->reading) { delete r; return S_OK; }
    // ReadSample is outstanding only on cancellation, timeout or wait error.
    // A failed Flush need not notify OnFlush. Wait for the read in that case.
    ResetEvent(r->cb->flushed);
    const auto hr = r->src->Flush(MF_SOURCE_READER_FIRST_VIDEO_STREAM);
    const auto done = SUCCEEDED(hr) ? r->cb->flushed : r->cb->ready;
    if (WaitForSingleObject(done, 2000) == WAIT_OBJECT_0) {
        delete r;
        return hr;
    }
    // A stuck codec cannot make us unload code under an active callback.
    // Balance this thread's COM apartment here; the cleanup runs in its own
    // MTA on a Windows thread-pool thread once the event actually fires.
    InterlockedExchange(&draining, 1);
    r->com = false;
    const auto cleanup = [](PTP_CALLBACK_INSTANCE, PVOID context, PTP_WAIT wait, TP_WAIT_RESULT) {
        CloseThreadpoolWait(wait);
        if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED))) return;
        delete static_cast<Reader*>(context);
        CoUninitialize();
        InterlockedExchange(&draining, 0);
    };
    const auto wait = CreateThreadpoolWait(cleanup, r, nullptr);
    const auto error = wait ? ERROR_TIMEOUT : GetLastError();
    if (wait) SetThreadpoolWait(wait, done, nullptr);
    CoUninitialize();
    return HRESULT_FROM_WIN32(error);
}

extern "C" HRESULT sm_video_seek(Reader *r, INT64 at) {
    PROPVARIANT pos{};
    pos.vt = VT_I8;
    pos.hVal.QuadPart = at;
    CHECK(r->src->SetCurrentPosition(GUID_NULL, pos));
    r->eof = false;
    r->current.Reset();
    return S_OK;
}

// 0 sample, 1 EOF, 2 still waiting, 3 gap/no sample. The previous sample is
// available for rendering up to the next handoff, including at EOF.
extern "C" HRESULT sm_video_read(Reader *r, INT64 *pts, INT64 *duration, VideoInfo *display) {
    if (r->eof) return 1;
    if (!r->reading) {
        CHECK(r->src->ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM, 0, nullptr, nullptr, nullptr, nullptr));
        r->reading = true;
    }
    auto *cb = r->cb.Get();
    const DWORD wait = WaitForSingleObject(cb->ready, 100);
    if (wait == WAIT_TIMEOUT) return 2;
    if (wait != WAIT_OBJECT_0) return E_FAIL;
    r->reading = false;
    CHECK(cb->status);
    if (cb->flags & MF_SOURCE_READERF_ERROR) return E_FAIL;
    if (cb->flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) CHECK(r->layout());
    r->eof = (cb->flags & MF_SOURCE_READERF_ENDOFSTREAM) != 0;
    if (!cb->sample) return r->eof ? 1 : 3;
    r->fixed = true;
    *display = r->info;
    *pts = cb->pts;
    *duration = 0;
    cb->sample->GetSampleDuration(duration);
    return S_OK;
}
extern "C" void sm_video_advance(Reader *r) {
    r->active = r->pending;
    r->current = std::move(r->cb->sample);
}

// Convert only frames selected by the display schedule. Lock produces a
// contiguous representation for 2D buffers, independent of decoder pitch.
// Dispatch is synchronous. All stripes finish before Unlock, and only the
// caller touches the COM buffer object. Each stripe owns whole output rows.
using Rows = void (*)(const void *, UINT32, UINT32);
using Dispatch = int (*)(Rows, const void *, UINT32, UINT32);
struct Pixels {
    const BYTE *src;
    BYTE *dst;
    VideoInfo i;
    Layout layout;
};

static void nv12_rows(const void *ctx, UINT32 begin, UINT32 end) {
    const auto &pixels = *static_cast<const Pixels *>(ctx);
    const auto &i = pixels.i;
    const auto &layout = pixels.layout;
    const auto *src = pixels.src;
    auto *dst = pixels.dst + size_t(begin) * i.width * 3;
    const bool full = i.range == MFNominalRange_0_255;
    double kr = 0.299, kb = 0.114;
    if (i.matrix == MFVideoTransferMatrix_BT709 || (!i.matrix && (i.height >= 720 || i.width >= 1280))) {
        kr = 0.2126; kb = 0.0722;
    } else if (i.matrix == MFVideoTransferMatrix_BT2020_10 || i.matrix == MFVideoTransferMatrix_BT2020_12) {
        kr = 0.2627; kb = 0.0593;
    }
    const double scale = 16384.0 * (full ? 1.0 : 255.0 / 224.0);
    const int yscale = full ? 16384 : 19077;
    const int rv = int(std::round(2 * (1 - kr) * scale));
    const int bu = int(std::round(2 * (1 - kb) * scale));
    const int gu = int(std::round(2 * kb * (1 - kb) * scale / (1 - kb - kr)));
    const int gv = int(std::round(2 * kr * (1 - kr) * scale / (1 - kb - kr)));
    const BYTE *chroma = src + size_t(layout.width) * layout.height;
    for (UINT32 y = begin; y < end; ++y) {
        auto px = src + (y + layout.top) * layout.width + layout.left;
        auto uv = chroma + ((y + layout.top) / 2) * layout.width + layout.left;
        for (UINT32 x = 0; x < i.width; x += 2) {
            const int u = int(uv[x]) - 128, v = int(uv[x+1]) - 128;
            const int red = rv*v, green = -gu*u - gv*v, blue = bu*u;
            for (int p = 0; p < 2; ++p) {
                const int lum = (int(*px++) - (full ? 0 : 16)) * yscale + 8192;
                *dst++ = BYTE(std::clamp((lum+red)>>14, 0, 255));
                *dst++ = BYTE(std::clamp((lum+green)>>14, 0, 255));
                *dst++ = BYTE(std::clamp((lum+blue)>>14, 0, 255));
            }
        }
    }
}

extern "C" HRESULT sm_video_rgb(Reader *r, BYTE *dst, size_t len, BYTE matrix_hint, Dispatch dispatch = nullptr) {
    const auto &a = r->active;
    if (!r->current || len != size_t(r->info.width) * r->info.height * 3) return E_INVALIDARG;
    ComPtr<IMFMediaBuffer> buf;
    CHECK(r->current->ConvertToContiguousBuffer(&buf));
    BYTE *data = nullptr;
    DWORD used = 0;
    CHECK(buf->Lock(&data, nullptr, &used));
    HRESULT hr = S_OK;
    if (r->nv) {
        if (used != size_t(a.width) * a.height * 3 / 2) hr = MF_E_INVALIDMEDIATYPE;
        else {
            auto color = r->info;
            if (a.matrix) color.matrix = a.matrix;
            if (!color.matrix) {
                if (matrix_hint == 1) color.matrix = MFVideoTransferMatrix_BT709;
                if (matrix_hint == 5 || matrix_hint == 6) color.matrix = MFVideoTransferMatrix_BT601;
                if (matrix_hint == 9) color.matrix = MFVideoTransferMatrix_BT2020_10;
            }
            if (a.range) color.range = a.range;
            const Pixels pixels{data, dst, color, a};
            if (!dispatch) nv12_rows(&pixels, 0, color.height);
            else if (!dispatch(nv12_rows, &pixels, color.width, color.height)) hr = E_FAIL;
        }
    } else {
        const size_t pitch = used == size_t(a.width)*a.height*4 ? a.width*4 : size_t(std::abs(INT64(a.stride)));
        if (pitch < size_t(a.width)*4 || pitch*a.height > used) hr = MF_E_INVALIDMEDIATYPE;
        else for (UINT32 y = 0; y < r->info.height; ++y) {
            auto p = data + size_t(a.stride < 0 ? a.height-1-y-a.top : y+a.top)*pitch + a.left*4;
            for (UINT32 x = 0; x < r->info.width; ++x, p += 4) {
                *dst++ = p[2]; *dst++ = p[1]; *dst++ = p[0];
            }
        }
    }
    CHECK(buf->Unlock());
    return hr;
}
