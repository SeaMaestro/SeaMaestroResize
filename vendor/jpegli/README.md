# Jpegli encoder subset

Upstream https://github.com/google/jpegli at c7d342c25d3587ac0110c915989ad94f414b6c8d.
The files under lib/ are unmodified except for LF line endings. The source
list in build.rs follows the static target with the decoder units excluded.
The shared internal headers are required by the encoder. No libjpeg symbol
alias layer or separate Jpegli decoder is built.

include/ contains jpeglib.h, jmorecfg.h and the generated jconfig.h for the
pinned libjpeg-turbo headers (8ecba3647edb6dd940463fedf38ca33a8e2a73d1,
JPEG_LIB_VERSION 62) from the upstream static Windows build. The headers
are private to this target. Link Highway from the same x64-windows-static
vcpkg installation as libjxl. See licenses/ for upstream notices.

Keep the headers, commit, file list, CPU dispatch and notices together on
refresh. Re-run the marker, exact-limit and PDF tests and compare size,
speed and quality against the original calibration set before recalibrating.
The default q85 uses distance 1.40, with one proportional distance curve
for all quality values. No runtime configuration or download is required.
