# Roman Star Analyzer — Algorithm & Methodology Guide

This guide explains how **Roman Star Analyzer** extracts, vets, and ranks candidate signals in public NASA Nancy Grace Roman Space Telescope commissioning data.

We structure every guide in two layers:
- **Observer overview:** short, plain sentences explaining what the astronomical signal looks like (inspired by ASD-STE100 Simplified Technical English).
- **Technical specification:** exact thresholds, conditional fallbacks, emitted reason codes, source modules, and literature references for professional quality control (QC).

> **Important Scope Note:** NASA's Roman Space Telescope launched on **August 30, 2026**. The current 126-sector benchmark uses two public STScI commissioning time-series sequences:
> - **September Galactic Bulge sequence** (`108` sectors, 35 exposures each, **5.01–5.37 hours**): STScI documents that this sequence preceded the first telescope focus adjustment and includes a 0.1 Hz attitude oscillation and dither anomalies.
> - **November 29–30 LMC sequence (`CAR-166.1`)** (`18` sectors, 35 of 579 exposures each, **21.21 hours**): acquired post-WFI dryout with a separately documented dither design.
>
> Accordingly, the current inventory is a **ranked commissioning-data candidate catalog**, not a statistically calibrated discovery survey.

---

## Discovery Types (Per-Class Methodology Pages)

| # | Discovery Type | What the Code Measures | Guide |
|---|---|---|---|
| 1 | **Planets & Microlensing** | Weighted BLS (single-event `< 6 h`, periodic `≥ 6 h`) and numerical Paczyński / uniform-disk FSPL | [planets-and-lenses.md](planets-and-lenses.md) |
| 2 | **Asteroids & Solar System Movers** | Scalar-scaled `RCTD1` (`≥ 6σ`) reference-pixel track linking and tangent-plane cross-chip stitching | [asteroids-and-movers.md](asteroids-and-movers.md) |
| 3 | **Supernovae & Transients** | Stationary `RCTD1` clusters, optional `--forced-new-sources` photometry, and sustained catalog-star outbursts | [supernovae-and-transients.md](supernovae-and-transients.md) |
| 4 | **Stellar Flares** | Two-sided exponential FRED fits with model competition and conditional chip-wide spike vetoes | [stellar-flares.md](stellar-flares.md) |
| 5 | **Eclipsing Binaries** | Clock-time Voronoi visit-weighted baseline, wide-eclipse continuum guard, and shoulder recovery checks (`det-v9`) | [eclipsing-binaries.md](eclipsing-binaries.md) |
| 6 | **Pulsating & Rotating Variables** | Floating-mean 65-frequency sinusoidal fitting and von Neumann smoothness screening | [variable-stars.md](variable-stars.md) |
| 7 | **Unexplained Signals** | Conservative fallback bucket for vetted candidates without a physical template winner (`HIGH` disabled) | [unexplained-signals.md](unexplained-signals.md) |

---

## Shared Pipeline Architecture (Zero-Rescan Design)

The pipeline separates **immutable archive extraction** from **offline reclassification**. Reanalysis runs directly on archived `RCE3` photometry and `RCTD1` transient binaries without re-downloading original `.asdf` exposures from NASA STScI S3.

### Stage 1 — Extraction & Provenance (`src/timeseries.rs`, `src/archive.rs`, `src/io/asdf.rs`)
1. **Temporary raw handling:** By default, downloaded Roman Level-2 `.asdf` exposures are deleted via RAII guards after extraction (`--keep-raw` and local input paths retain files).
2. **Alignment & GWCS:** Coarse `±64 px` translation voting plus affine refinement (`≥ 15` matched stars and RMS `≤ 0.75 px` under the standard profile). GWCS parsing is optional when missing from headers.
3. **Catalog-star photometry (`RCE3`):** Fresh extractions default to uncapped SNR-thresholded detection (`max_stars = 0`, `use_dumo = true` adding NASA's ramp-jump compensation plane; legacy committed `v4` shards retain `10,000` stars/detector for zero-rescan digest parity). Each star record stores three circular apertures (`r15 = 1.5 px`, `r25 = 2.5 px`, `r35 = 3.5 px`), 2D empirical PSF photometry (a `2×2` spatial ePSF grid built when `≥ 16` catalog stars and `≥ 10` usable training stars exist, fitting up to 4 neighbors within `4.5 px`; falling back to Gaussian-weighted or `r25` flux otherwise), catalog-star DIA flux, sky statistics, centroid offsets, and DQ bitfields.
   - The fatal DQ mask is `0x0000_0003` (missing DQ arrays are permitted).
   - Aperture sums inherit image surface-brightness units (`MJy/sr`); conversion to Jy multiplies by pixel solid angle.
4. **Two distinct Difference-Image Analysis (DIA) pipelines (`src/timeseries.rs:940`):**
   - **Catalog-star DIA (`timeseries.rs:6708`):** Uses a **4-basis convolution kernel** ($K = c_0 B_0 + c_1 B_x + c_2 B_y + c_3 B_{\mathrm{diag}}$) fit on `≥ 10` eligible stars (`SNR ≥ 40`, falling back to scalar scaling) against the master reference with Lanczos-3 resampling. `flux_dia` stores reconstructed total flux $F_{\mathrm{ref}} + \Delta F / p_t$ when the DIA availability flag is set.
   - **`RCTD1` transient extraction (`src/transients.rs`):** Uses **scalar photometric scaling** ($D_i = I_i - p_t R_i$) against a 1-frame bootstrap (then 5-frame median) reference, requiring $D_i \ge 6 s_i$ where $s_i = \max(\sigma_I, \sigma_R, 10^{-4}, 2\,\mathrm{MAD}_{R,i}, 0.10 |R_i|)$, a valid `5×5` neighborhood, `≥ 2` supporting neighbors `> 8%` of peak, concentration `≤ 0.62`, and conditional dipole rejection. Storage is capped at **`2,000` detections and `256` `9×9` stamps per epoch**. Note: `RCTD1` coverage across the 126-sector inventory is partial (`114/126` sectors: `113` sectors at `34` transient epochs, `1` sector at `6` transient epochs, and `12` older stellar-only shards at `0`).
5. **Postage stamps (`candidate_stamps.json`):** Ingest retains `15×15` cutouts for up to `CANDIDATE_STAMP_BUFFER = 36` top candidates (extended by `backfill-stamps`). Retained stamps apply a radial taper from `3.6` to `5.0 px`, zero pixels beyond `5.0 px`, and round values to two decimal places (`timeseries.rs:392`). Some entries or epochs can lack stamps.
6. **Profiles & digests:** Existing committed shards preserve `roman-l2-v4-mjy-rce3`; newly ingested shards default to `roman-l2-v5` (which adds optional spacecraft ICRS ephemeris vectors when present in ASDF headers, master-frame saturated-core geometry at manifest level, and `ROMAN-SNAPSHOT-V4` manifest-level SHA-256 commitments).

### Stage 2 — Selection Function, Baselines & Verification (`src/timeseries.rs`, `src/confidence.rs`, `src/share.rs`)
- **Selection function disclosure:** Reanalysis (`reanalyze_archive`) requires `≥ ~75%` usable measurements before Pass 1 screening and defaults to uncapped mode (`top_candidates = 0`), fitting **every** statistically qualifying star and retaining **every** vetted eligible `HIGH`, `MEDIUM`, or `LOW` discovery without an arbitrary shortlist or per-sector packet cap (while excluding rejected `VETOED`/`INSUFFICIENT`/`quiet_star` rows from `proof_packets.json`). Legacy committed `v4` shards still reflect their original 10,000-star catalogs and 35-epoch LMC sampling until deepened under `roman-l2-v5`.
- **Empirical quiet-star uncertainty calibration (`det-v10`, `src/timeseries.rs`, `src/lookup.rs`):** When a sector contains `≥ 15` quiet stars (`MIN_EMPIRICAL_NOISE_BIN_STARS`) in a 1-mag bin (`≥ 4` epochs), Pass 1a (`compute_empirical_noise_bins`) measures the MAD-clipped quiet-bulk epoch-to-epoch scatter (`1.4826 × MAD`) and median excess variance above formal `flux_err`, inflating the per-bin systematic floor (bounded between `cfg.sys_floor_frac` and `15%`) before screening and template fitting (`run_summary.json` stores `empiricalNoiseBins`). Standard non-detrended `lookup_object` shares this exact empirical calibration and executes read-only forced-target `reanalyze_archive` for uncached lookups when raw `RCE3` epoch files are present (and recovers formal errors without double-counting on `RCTS1`-only archives).
- **Clock-time Voronoi visit-weighted baseline (`estimate_robust_baseline_flux`):** Epochs split into visits on timestamp gaps `> 0.15 h`. With `≥ 4` usable visits, each clean visit median receives a Voronoi/trapezoidal clock-time weight (falling back to a standard clean median otherwise).
- **Explicit per-channel evidence states (`det-v10`, `src/confidence.rs`, `src/timeseries.rs`):** Each `ProofPacket` records explicit `psfEvidence` and `diaEvidence` states (`CONFIRMED`, `CONTRADICTED`, `UNAVAILABLE`, or `INSUFFICIENT_SAMPLES`) — evaluated for both passing and already-vetoed packets when genuine RCE3 `FLAG_HAS_PSF_DIA` / `FLAG_HAS_DIA` flags are present — alongside the authoritative `multi_channel_ok = !psf_available || psf_confirmed || dia_confirmed` rule, so missing or under-sampled channels are never conflated with `CONFIRMED`.
- **Three distinct verification concepts:**
  1. *Extraction reproducibility:* CI runs `verify-contribution.yml` with `--replay 1` on ordinary PRs (full-epoch replay for planet claims), producing `ci_replay_verified` or `full_replay_verified` trust tiers.
  2. *Candidate observational confidence:* `HIGH`, `MEDIUM`, or `LOW` from `src/confidence.rs` (vetoed and insufficient records are excluded from public discovery counts).
  3. *Astrophysical confirmation & catalog verification:* External catalog matching is **not** universally completed across the committed inventory (`UNVERIFIED_CATALOG_SKIPPED` / `UNVERIFIED_CATALOG_ERROR` remain common). Persistent Gaia DR3 (`484` matches, `0.034″` median) and AAVSO VSX (`12` matches, `0.195″` median) associations (`496` combined, `0.035″` median) live in `inventory/discovery_catalog_ids.json` and represent positional associations for that matched subset, not universal astrometric calibration.

---

## Authoritative Confidence Policy Summary (`src/confidence.rs`)

| Tier | Stellar Channels (`RCE3`) | Moving Objects (`RCTD1`) | Stationary Transients (`RCTD1`) |
|---|---|---|---|
| **Excluded** | Hard vetoes (`VETOED`) or `< 6` clean epochs (`INSUFFICIENT`) | `< 5` linked frames (`INSUFFICIENT`) | `0` clean stamps (`INSUFFICIENT`: `MISSING_MORPHOLOGY`) or `< 3` detections with clean stamps (`INSUFFICIENT`: `INSUFFICIENT_CLEAN_EPOCHS`) |
| **`LOW`** | `6–15` clean epochs (`SPARSE_COVERAGE`), or `≥ 16` epochs failing `MEDIUM` thresholds (e.g. unexplained `< 6σ`) | `≥ 5` frames failing one or more `MEDIUM` quality cuts (e.g., missing WCS, RMS `> 1.25 px`, displacement `< 6 px`, disp/RMS `< 12`, or median SNR `< 6`) | `≥ 1` clean stamp and (`3` detections, OR `≥ 4` detections failing one or more `MEDIUM` cuts such as missing WCS, scatter `≥ 0.35 px`, or peak SNR `< 6`) |
| **`MEDIUM`** | `≥ 16` clean epochs passing vetoes, with ambiguity cap (e.g. `PARTIAL_ECLIPSE_EDGE`, `LENS_VS_HARMONIC`, `CADENCE_LIMITED_2PT`, `INCOMPLETE_PERIOD`, or `unexplained_signal ≥ 6σ`) | `≥ 5` frames, WCS, RMS `≤ 1.25 px`, displacement `≥ 6 px`, disp/RMS `≥ 12`, median SNR `≥ 6` (not meeting `HIGH`) | `≥ 4` detections, `≥ 1` clean stamp, WCS, scatter `< 0.35 px`, peak SNR `≥ 6` (not meeting `HIGH`) |
| **`HIGH`** | `≥ 16` clean epochs passing class-specific criteria in `confidence.rs` (disabled for `unexplained_signal`) | `≥ 7` frames, WCS, RMS `≤ 1.0 px`, displacement `≥ 12 px`, disp/RMS `≥ 25`, median SNR `≥ 8`, and `0` or `≥ 2` clean stamps | `≥ 6` detections, `≥ 3` detector placements, WCS, scatter `≤ 0.20 px`, peak SNR `≥ 10`, `≥ 2` clean stamps, reference flux `≤ 1.5` |

---

## Core Pipeline References

### Peer-Reviewed Journal Articles
- **Crowded-field PSF and aperture photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
- **Optimal image subtraction (kernel basis background):** Alard, C., & Lupton, R. H. (1998), *A Method for Optimal Image Subtraction*, *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984); Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *Proper Image Subtraction—Optimal Transient Detection, Photometry, and Hypothesis Testing*, *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
- **Astrometric reference catalog:** Gaia Collaboration, Vallenari, A., et al. (2023), *Gaia Data Release 3: Summary of the content and survey properties*, *A&A*, 674, A1 — [DOI:10.1051/0004-6361/202243940](https://doi.org/10.1051/0004-6361/202243940).

### Mission Study Reports & Official STScI Documentation
- **Mission design report (non-refereed study report):** Spergel, D., Gehrels, N., Baltay, C., et al. (2015), *Wide-Field InfraRed Survey Telescope—Astrophysics Focused Telescope Assets (WFIRST-AFTA) 2015 Report*, [arXiv:1503.03757](https://arxiv.org/abs/1503.03757).
- **Commissioning time-series datasets & caveats:** STScI Roman Documentation — [High-Cadence Time-Series Commissioning Datasets](https://roman-docs.stsci.edu/roman-news-hub/roman-commissioning-datasets/high-cadence-time-series-datasets).
