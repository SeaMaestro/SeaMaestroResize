// One LibRaw instance per call. No file I/O, global callbacks or thumbnail path.
#include <libraw/libraw.h>
#include <cstdint>
#include <cstring>
#include <memory>

namespace {
bool preferred(const libraw_iparams_t &camera) {
    if (camera.dng_version) return false;
    switch (camera.maker_index) {
    case LIBRAW_CAMERAMAKER_Sigma:
    case LIBRAW_CAMERAMAKER_Leaf:
    case LIBRAW_CAMERAMAKER_Kodak:
        return true;
    case LIBRAW_CAMERAMAKER_Sony:
        return std::strcmp(camera.model, "DSC-F828") == 0;
    default:
        return false;
    }
}
}

// With no destination, read just the camera header and report decoder preference.
// The destination callback allocates RGB16 directly in a Rust-owned buffer.
extern "C" int sm_libraw(const unsigned char *data, size_t len, uint64_t limit,
                         int orient_in_pipeline, uint32_t *width, uint32_t *height,
                         uint16_t *(*reserve)(void *, size_t), void *dest) noexcept {
    try {
        auto raw = std::make_unique<LibRaw>();
        auto &d = raw->imgdata;
        if (limit < (1u << 20)) return LIBRAW_TOO_BIG;
        if (limit >> 20 < d.rawparams.max_raw_memory_mb)
            d.rawparams.max_raw_memory_mb = static_cast<unsigned>(limit >> 20);
        d.params.use_camera_wb = 1;
        d.params.output_color = 1;
        d.params.output_bps = 16;
        if (orient_in_pipeline) d.params.user_flip = 0;
        int rc = raw->open_buffer(data, len);
        if (rc) return rc;
        const auto &s = d.sizes;
        if (!s.width || !s.height || s.width > 32768 || s.height > 32768 ||
            uint64_t(s.raw_width) * s.raw_height > 125000000 ||
            uint64_t(s.width) * s.height * 6 > limit)
            return LIBRAW_TOO_BIG;
        if (!dest) {
            *width = s.width;
            *height = s.height;
            if (!orient_in_pipeline && s.flip > 0 && (s.flip & 4)) std::swap(*width, *height);
            return preferred(d.idata) ? 1 : 0;
        }
        if ((rc = raw->unpack()) != 0 || (rc = raw->dcraw_process()) != 0) return rc;
        int w = 0, h = 0, colors = 0, bits = 0;
        raw->get_mem_image_format(&w, &h, &colors, &bits);
        if (w <= 0 || h <= 0 || w > 32768 || h > 32768 || colors != 3 || bits != 16 ||
            uint64_t(w) * h > 125000000 || uint64_t(w) * h * 6 > limit)
            return LIBRAW_TOO_BIG;
        uint16_t *out = reserve(dest, size_t(w) * h * 3);
        if (!out) return LIBRAW_UNSUFFICIENT_MEMORY;
        *width = w;
        *height = h;
        return raw->copy_mem_image(out, w * 6, 0);
    } catch (...) {
        return LIBRAW_DATA_ERROR;
    }
}
