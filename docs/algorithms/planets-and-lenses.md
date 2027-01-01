# Planets & Microlensing (`planet_or_lens`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/lookup.rs`](../../src/lookup.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Plain-Language Overview

Roman searches for distant worlds in two complementary ways:

- **Transiting exoplanets:** A planet passes directly in front of its host star from our viewpoint. The star dims slightly in a flat-bottomed box shape for a few hours, then returns to normal brightness on a repeating orbit.
- **Gravitational microlensing:** A foreground star or rogue planet drifts almost directly in front of a distant Galactic Bulge star. The foreground object's gravity bends and focuses the background starlight like a lens, causing a smooth, symmetric brightening that rises and falls once.

---

## 2. How the Algorithm Detects Candidates

### Channel A — Periodic Transit Search (Box Least Squares)
1. **Baseline normalization:** The engine computes a clock-time Voronoi visit-weighted baseline (`estimate_robust_baseline_flux()`) on DQ-clean exposures so uneven visit spacing does not distort the continuum.
2. **Box-fitting search (BLS):** The detector evaluates box-shaped dips across trial periods, transit durations, and epochs, maximizing the signal-to-noise ratio ($\Delta\chi^2$) of in-transit flux drops against out-of-transit baseline scatter.
3. **Minimum sampling gate:** A transit candidate requires **at least 3 DQ-clean in-transit observations** (`det-v7`) to eliminate 1–2 point cosmic-ray or detector dropouts.
4. **Shape check:** Shallow, flat-bottomed dips (`≤ ~3–5%` depth) separate planetary transits from deep, V-shaped eclipsing binaries.

### Channel B — Gravitational Microlensing (Paczyński / FSPL)
1. **Template fitting:** Positive brightening curves are fit against a **Paczyński point-source point-lens (PSPL)** profile and a **uniform-disk finite-source point-lens (FSPL)** model parameterized by peak time $t_0$, Einstein crossing time $t_E$, impact parameter $u_0$, and angular source radius $\rho$.
2. **Symmetry test:** True single-lens microlensing is time-symmetric around $t_0$. Fast-rise, slow-decay profiles route to `stellar_flare` instead of `planet_or_lens`.
3. **Multi-channel agreement:** The brightening must appear consistently in aperture photometry (`r15`/`r25`), 2D PSF photometry, and difference-image flux (`DIA`).

---

## 3. How We Reject False Positives

Every candidate must pass five independent quality-control vetoes:

| Veto Code | What It Catches | How It Works |
|---|---|---|
| `EPOCH_SYSTEMATIC` | Chip-wide zero-point jumps or stray light | Flags epochs where a large fraction of bright detector stars dip or spike together. |
| `COMPARISON_CORRELATED` | Local background or flat-field drift | Compares the target against DQ-clean nearby steady comparison stars of similar brightness. |
| `APERTURE_BLEND` | Background eclipsing binary contaminating the outer ring | Checks whether the fractional dip grows strongly between `r15`, `r25`, and `r35` apertures. |
| `PSF_MISMATCH` | Centroid shift or crowded-field neighbor contamination | Rejects aperture dips that are contradicted by flat PSF and flat DIA fluxes. |
| `RED_NOISE` / `STEP_JUMP` | Correlated instrumental drift (AR(1) red noise) | Validated by the locked `benchmark-recovery` suite (`83.33%` shallow transit recovery, `100%` FSPL recovery, `0` false positives across flares, steps, and AR(1) red noise). |

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Requires `≥ 16` DQ-clean epochs, all vetoes passed, AND either multiple repeating transit epochs (confirming periodicity) or a complete, well-sampled microlensing rise-and-fall curve.
- **`MEDIUM` (Current preview ceiling):** All 12 current `planet_or_lens` candidates sit honestly in **`MEDIUM`**. The public Roman preview spans ~5 days (`35` exposures), which is too short to confirm repeating planetary periods or full multi-week Einstein crossings.
- **`LOW`:** Sparse coverage (`< 16` clean epochs).

---

## 5. Peer-Reviewed References

1. **Box Least Squares (BLS) transit search:** Kovács, G., Zucker, S., & Mazeh, T. (2002), *A box-fitting algorithm in the search for periodic transits*, *Astronomy & Astrophysics*, 391, 369–377 — [DOI:10.1051/0004-6361:20020802](https://doi.org/10.1051/0004-6361:20020802).
2. **Gravitational microlensing (PSPL):** Paczyński, B. (1986), *Gravitational microlensing by the galactic halo*, *The Astrophysical Journal*, 304, 1–5 — [DOI:10.1086/164140](https://doi.org/10.1086/164140).
3. **Finite-source microlensing (FSPL):** Witt, H. J., & Mao, S. (1994), *Can lensed stars be regarded as pointlike for microlensing by MACHOs?*, *The Astrophysical Journal*, 430, 505–510 — [DOI:10.1086/174426](https://doi.org/10.1086/174426).
4. **Roman Galactic Bulge exoplanet yield:** Penny, M. T., Gaudi, B. S., Kerins, E., et al. (2019), *Predictions of the WFIRST Microlensing Survey. I. Bound Planet Detection Rates*, *ApJS*, 241, 3 — [DOI:10.3847/1538-4365/aafb69](https://doi.org/10.3847/1538-4365/aafb69).
5. **Red noise in transit surveys:** Pont, F., Zucker, S., & Queloz, D. (2006), *The effect of red noise on planetary transit detection*, *MNRAS*, 373, 231–242 — [DOI:10.1111/j.1365-2966.2006.11012.x](https://doi.org/10.1111/j.1365-2966.2006.11012.x).
6. **Centroid & background blend vetting:** Bryson, S. T., Jenkins, J. M., Gilliland, R. L., et al. (2013), *Identification of Background False Positives from Kepler Data*, *PASP*, 125, 889–923 — [DOI:10.1086/671767](https://doi.org/10.1086/671767); Coughlin, J. L., et al. (2016), *Planetary Candidates Observed by Kepler. VII.*, *ApJS*, 224, 12 — [DOI:10.3847/0067-0049/224/1/12](https://doi.org/10.3847/0067-0049/224/1/12).
