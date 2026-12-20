#include <csetjmp>
#include <cstdlib>

#include "lib/jpegli/encode.h"

// Keep error recovery entirely inside C++. The destination streams to a
// fallible Rust Vec, without crossing allocator boundaries or unwinding Rust.
using Append = int (*)(void*, const unsigned char*, size_t);

struct Context {
  jpeg_compress_struct c;
  jpeg_error_mgr error;
  std::jmp_buf recovery;
  jpeg_destination_mgr dest;
  void* output;
  Append append;
  unsigned char buffer[32768];
};

static void failed(j_common_ptr c) {
  std::longjmp(reinterpret_cast<Context*>(c)->recovery, 1);
}

static void init(j_compress_ptr c) {
  auto ctx = reinterpret_cast<Context*>(c);
  ctx->dest.next_output_byte = ctx->buffer;
  ctx->dest.free_in_buffer = sizeof(ctx->buffer);
}

static void flush(j_compress_ptr c) {
  auto ctx = reinterpret_cast<Context*>(c);
  size_t used = sizeof(ctx->buffer) - ctx->dest.free_in_buffer;
  if (used && !ctx->append(ctx->output, ctx->buffer, used))
    std::longjmp(ctx->recovery, 1);
}

static boolean filled(j_compress_ptr c) {
  flush(c);
  init(c);
  return TRUE;
}

extern "C" int sm_jpegli(const unsigned char* pixels, unsigned w, unsigned h, unsigned channels, unsigned quality,
                         unsigned baseline, const unsigned char* icc, size_t ilen, const unsigned char* exif, size_t elen,
                         void* output, Append append) {
  Context* ctx = static_cast<Context*>(std::calloc(1, sizeof(Context)));
  if (!ctx) return 0;
  auto c = &ctx->c;
  c->err = jpegli_std_error(&ctx->error);
  c->err->error_exit = failed;
  if (setjmp(ctx->recovery)) {
    jpegli_destroy_compress(c);
    std::free(ctx);
    return 0;
  }
  jpegli_create_compress(c);
  ctx->append = append;
  ctx->output = output;
  ctx->dest.init_destination = init;
  ctx->dest.empty_output_buffer = filled;
  ctx->dest.term_destination = flush;
  c->dest = &ctx->dest;
  c->image_width = w;
  c->image_height = h;
  c->input_components = channels;
  c->in_color_space = channels == 1 ? JCS_GRAYSCALE : JCS_RGB;
  jpegli_set_defaults(c);
  jpegli_set_progressive_level(c, baseline ? 0 : 2);
  if (channels == 3) {
    for (int i = 0; i < 3; ++i)
      c->comp_info[i].h_samp_factor = c->comp_info[i].v_samp_factor = (i == 0 ? 2 : 1);
  }
  // Use a single curve for ordinary files, PDF pages and every size-search probe.
  jpegli_set_distance(c, jpegli_quality_to_distance(quality) *
                        (1.40f / jpegli_quality_to_distance(85)), TRUE);
  c->write_JFIF_header = TRUE;
  jpegli_start_compress(c, TRUE);
  if (ilen) jpegli_write_icc_profile(c, icc, static_cast<unsigned>(ilen));
  if (elen) jpegli_write_marker(c, JPEG_APP0 + 1, exif, static_cast<unsigned>(elen));
  for (size_t y = 0; y < h; ++y) {
    JSAMPROW row = const_cast<JSAMPROW>(pixels + y * w * channels);
    if (jpegli_write_scanlines(c, &row, 1) != 1) std::longjmp(ctx->recovery, 1);
  }
  jpegli_finish_compress(c);
  jpegli_destroy_compress(c);
  std::free(ctx);
  return 1;
}
