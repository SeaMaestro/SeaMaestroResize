# LibRaw in SeaMaestro

This directory contains source files from [LibRaw 81b02b2d1a20fccdf6cc957fe4a689671be37554](https://github.com/LibRaw/LibRaw/tree/81b02b2d1a20fccdf6cc957fe4a689671be37554).
The development snapshot reports version 0.23.0. The archive used to import it
has SHA-256 `0390fdb411af022a47110c422989d9beaa4784dd31a9dd943c00ea028e0c6a53`.

The upstream `LIB_OBJECTS` list in `Makefile.msvc` defines the 81 translation
units listed in `sources.txt`. The headers from `internal/` and `libraw/` are
included. SeaMaestro modified only the scheduling of Bayer AHD and X-Trans
on 2026-12-18 in `internal/dcraw_defs.h`, `src/demosaic/ahd_demosaic.cpp`
and `src/demosaic/xtrans_demosaic.cpp`. The SEAMAESTRO_RAYON switch lets
both kernels use the existing bounded application pool without OpenMP. SeaMaestro's `build.rs` builds them statically with
`LIBRAW_NODLL`, `LIBRAW_BUILDLIB` and `USE_X3FTOOLS`. The C++ bridge is
in `src/libraw.cpp` at the repository root. No runtime download is involved.

See `COPYRIGHT`, `LICENSE.CDDL`, `LICENSE.LGPL` and the repository's
`THIRD_PARTY_LICENSES.md` for notices.
