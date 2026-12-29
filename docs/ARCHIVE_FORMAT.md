# Condensed Roman L2 Archive Format (`RCE3` / `roman-l2-v4-mjy-rce3`)

Roman's Wide Field Instrument (WFI) produces ~207–330 MB calibrated L2 `.asdf` files per detector per exposure (~188 TB per 72-day GBTDS season across 6 fields × 18 detectors). `roman-star-analyzer` condenses raw exposures into **content-addressed, independently verifiable, mergeable `RCE3` shards** (~400–650 KB per 10,000-star epoch without stamps; ~4.65 MB per 7-epoch sector) designed for distributed citizen-science processing and zero-redownload offline reanalysis.

## Distributed Storage Split

- **GitHub (Git):** Rust & WebGL2 source, schemas, verification policies, tests, verified community shards (`contributions/<sector>/<handle>/`), and the canonical inventory index (`inventory/community_inventory.json`).
- **STScI MAST S3 (`s3://stpubdata/roman/public/`):** Immutable original raw `.asdf` exposures (pinned by `input_sha256`, `ETag`, and `x-amz-version-id`, re-fetched only for targeted zero-trust replay verification or native cutout extraction).
- **Local Optional Fast-Lookup Databases (`out/`):** Star-major `timeseries.rcts1` + `timeseries.rcts1.meta.json` and separate tiled native-resolution `RCI1` image DB (`roman_images/`).

## Directory Layout

```text
<archive-dir>/
├── manifest.json                 # Human-readable ledger + SHA-256 digests + profile/catalog/snapshot digests
├── catalog.rcc1                  # Canonical spatially-indexed binary master catalog (bound by catalog_digest)
├── contribution.json             # Optional sanitized PR metadata (sectorId, regionId, contributor, bounds)
├── verification.json             # Minted ONLY by trusted post-merge CI after live STScI S3 replay passes
├── epochs/
│   ├── <obs_id_0>.rce3.lz4       # 72 B/star calibrated multi-aperture + PSF + matched-kernel DIA photometry
│   └── <obs_id_1>.rce3.lz4
├── stamps/                       # Optional (opt-in via --stamps; omitted in <=25 MiB community PR shards)
│   └── <obs_id_0>.stamps.lz4     # Bilinearly-aligned 15×15 float16 cutouts (RCS1)
├── timeseries.rcts1              # Optional O(1) star-major delta-vs-base lookup DB (built by `db-pack`)
├── timeseries.rcts1.meta.json    # Snapshot/catalog digest guard (invalidated automatically on new ingest)
├── conflicts/                    # Created only on merge payload conflict (never overwrites!)
└── analysis/                     # Purely derived outputs regenerated offline by `reanalyze`
    ├── run_summary.json
    ├── proof_packets.json        # Ranked 3-queue Proof Packets (det-v4-ofir128-veto)
    ├── candidate_registry.json   # Gaia DR3 (PM-propagated), 2MASS, VSX, & NASA Exoplanet cross-matches
    └── lightcurves.csv           # Opt-in via --export-csv
```

## Binary Format: `RCE3` (`epochs/<obs_id>.rce3.lz4`)

| Offset | Type | Description |
|---:|---|---|
| `0..4` | `[u8; 4]` | ASCII magic `RCE3` (legacy `RCE2` / `RCE1` still decoded safely for read-only inspection) |
| `4..8` | `u32` LE | Number of stars `N` (validated `<= 1,000,000` before decompression) |
| `8..12` | `u32` LE | Declared uncompressed byte count (must equal `N × 72` before LZ4 decode) |
| `12..` | bytes | LZ4 block payload (`lz4_flex::compress_prepend_size`) |

Each star occupies **72 little-endian bytes** in calibrated `MJy/sr` (converted once from L2 `DN/s` using STScI `photometry.conversion_megajanskys`):

| Offset | Type | Name | Description |
|---:|---|---|---|
| `0` | `f32` | `flux_r15` | Sub-pixel circular aperture flux (`r = 1.5 px`) |
| `4` | `f32` | `flux_r25` | Sub-pixel circular aperture flux (`r = 2.5 px`) |
| `8` | `f32` | `flux_r35` | Sub-pixel circular aperture flux (`r = 3.5 px`) |
| `12` | `f32` | `err_r15` | Propagated photometric + sky uncertainty (`r = 1.5 px`) |
| `16` | `f32` | `err_r25` | Propagated photometric + sky uncertainty (`r = 2.5 px`) |
| `20` | `f32` | `err_r35` | Propagated photometric + sky uncertainty (`r = 3.5 px`) |
| `24` | `f32` | `sky_bg` | Local sky annulus background (`r ∈ [5.5, 8.0] px`, 40th percentile) |
| `28` | `f32` | `sky_rms` | Robust local sky annulus scatter |
| `32` | `f32` | `dx_px` | Sub-pixel centroid residual X relative to affine-mapped position |
| `36` | `f32` | `dy_px` | Sub-pixel centroid residual Y relative to affine-mapped position |
| `40` | `u32` | `dq_r15` | Bitwise OR of Roman WFI DQ flags inside `r = 1.5 px` |
| `44` | `u32` | `dq_r25` | Bitwise OR of Roman WFI DQ flags inside `r = 2.5 px` |
| `48` | `u32` | `dq_r35` | Bitwise OR of Roman WFI DQ flags inside `r = 3.5 px` |
| `52` | `u32` | `flags` | Bit `0`=`in_bounds`, `1`=`clean_r15`, `2`=`clean_r25`, `3`=`clean_r35`, `4`=`has_psf_dia`, `5`=`has_dia` |
| `56` | `f32` | `flux_psf` | Optimal 2D Gaussian-PSF weighted flux (`MJy/sr`) |
| `60` | `f32` | `err_psf` | Propagated 2D PSF flux uncertainty |
| `64` | `f32` | `flux_dia` | 4-basis Alard-Lupton/Bramich matched-kernel difference-image flux (`MJy/sr`) |
| `68` | `f32` | `err_dia` | Propagated difference-image flux uncertainty |

## Companion Binary Formats

- **`RCC1` (`catalog.rcc1`):** Spatially indexed, byte-transposed LZ4 binary star catalog (`~10–14×` smaller than `catalog.json`, `< 1 ms` cone searches and O(1) star-ID lookups). Quantized deterministically before initial epoch extraction so replay matches bit-for-bit across architectures.
- **`RCTS1` (`timeseries.rcts1`):** Star-major, delta-vs-base (`i16` 0.1 mmag steps + `f32` escape table for high-magnification microlensing spikes) LZ4 lookup database paired with `timeseries.rcts1.meta.json` digest verification.
- **`RCI1` (`<image_db>/<obs_id>.rci1`):** Tiled `256×256` lossless LZ4 native-resolution (`0.11"/px`) Roman image database enabling `< 2 ms` Original / Extracted Model / Residual side-by-side cutouts.

## Authentication, Replay Verification & Merge Rules

1. **Canonical Profile & Catalog Binding:** Every shard records `profile_digest` (`roman-l2-v4-mjy-rce3`, `CANONICAL_MAX_STARS = 10_000`), `catalog_digest`, and `snapshot_digest`. `ingest-l2` rejects appending to legacy profiles, and `merge` rejects any digest mismatch.
2. **Untrusted-Input Security Boundary:** `validate` checks `schema_version`, rejects absolute paths / `..` / symlink escapes, validates declared LZ4 lengths before allocation, and verifies `catalog_digest`, `profile_digest`, `snapshot_digest`, and every epoch's `artifact_sha256` and compression-independent `payload_sha256`.
3. **Post-Commitment Independent Replay:** `verify --archive <dir> --replay <k>` (and `verify-contribution` / `verify-batch`) deterministically selects `k` challenge exposures from `snapshot_digest`, re-downloads them from STScI S3, verifies `input_sha256`, re-extracts all stars, and checks exact `payload_sha256` parity plus calibrated scientific tolerance (`|x - x_ref| <= max(1e-4, 1e-3*|x_ref|, 0.05*sig_ref)`). Any shard claiming a planet candidate forces **100% bit-exact full-epoch replay**.
4. **Deterministic Merge Semantics (`merge --into <dataset> <shard_a> <shard_b>`):**
   - Identical `(obs_id, input_sha256, payload_sha256)` → deduplicated.
   - Disjoint `(obs_id, input_sha256)` → unioned atomically.
   - Conflicting `payload_sha256` for the same `(obs_id, input_sha256)` → **quarantined to `conflicts/`** (never silently overwritten).

## Reading `.rce3.lz4` in Python

```python
import struct, lz4.block  # pip install lz4

with open("contributions/gbtds_f1_wfi03/kkollsga/epochs/<obs_id>.rce3.lz4", "rb") as f:
    blob = f.read()

magic = blob[:4]
assert magic in (b"RCE3", b"RCE2"), f"Unexpected magic: {magic!r}"
n_stars = struct.unpack_from("<I", blob, 4)[0]
raw = lz4.block.decompress(blob[8:])

if magic == b"RCE3":
    assert len(raw) == n_stars * 72
    records = list(struct.iter_unpack("<ffffffffffIIIIffff", raw))
    # (flux_r15, flux_r25, flux_r35, err_r15, err_r25, err_r35, sky_bg, sky_rms,
    #  dx_px, dy_px, dq_r15, dq_r25, dq_r35, flags, flux_psf, err_psf, flux_dia, err_dia)
else:
    assert len(raw) == n_stars * 56
    records = list(struct.iter_unpack("<ffffffffffIIII", raw))
```
