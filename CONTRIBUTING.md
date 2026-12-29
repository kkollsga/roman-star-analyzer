# Contributing to Roman Star Analyzer

Contributions are welcome — from new exoplanet/microlensing detrending algorithms to multi-band color vetting, SIMD optimizations, and interactive proof viewers.

## Prerequisites

- **Rust** (stable toolchain, edition 2021+)
- **libturbojpeg** (for DeepZoom JPEG mosaic decoding):
  - **macOS:** `brew install jpeg-turbo`
  - **Ubuntu / Debian:** `sudo apt-get install libturbojpeg0-dev`
  - **Custom location:** set `TURBOJPEG_LIB_DIR=/path/to/lib`

## Development Workflow

```bash
# Format check
cargo fmt --all -- --check

# Lint (CI denies all Clippy warnings)
cargo clippy --all-targets -- -D warnings

# Run all unit & integration tests (offline, zero network required)
cargo test

# Build optimized native binary
RUSTFLAGS="-C target-cpu=native" cargo build --release
```

## Design Guidelines

1. **Preserve offline re-analyzability:** New raw observables extracted from L2 `.asdf` frames should be stored cleanly in `src/archive.rs` (`RCE1` / `manifest.json`) so detection changes never require re-downloading gigabytes from STScI S3.
2. **Maintain parity on DeepZoom kernels:** Any optimization to `src/detect/` must preserve exact star counts, color counts, and checksums verified by `tests/parity.rs`.
3. **Keep tests self-contained:** Unit and integration tests must run offline on synthetic frames/archives without requiring network access or large external `.asdf` files.
4. **Scientific honesty:** Distinguish direct observables (e.g., transit depth $R_p/R_\star$, microlensing mass ratio $q$) from model-dependent estimates (e.g., assumed host star mass/radius).
