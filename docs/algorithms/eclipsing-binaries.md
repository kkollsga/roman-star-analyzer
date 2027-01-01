# Eclipsing Binaries (`eclipsing_binary`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/lookup.rs`](../../src/lookup.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Plain-Language Overview

An eclipsing binary is a pair of stars orbiting each other in a plane aligned nearly edge-on to Earth. Every time one star passes in front of its partner, the combined light drops sharply — often by `10%` to `65%` — and then recovers once the eclipse ends.

Because binary stars are common throughout the Milky Way Bulge and Large Magellanic Cloud, eclipsing binaries are the single largest class of genuine astrophysical detections in Roman's 5-day preview dataset.

---

## 2. How the Algorithm Detects Eclipsing Binaries (`det-v9`)

Uneven space-telescope sampling creates a classic trap for eclipsing binaries: in Roman's Bulge preview, visits V1–V5 contain 5 exposures per visit while visits V6–V10 contain 2 exposures per visit. An unweighted median anchors to the dense early half and misclassifies wide or early eclipses.

Our **`det-v9-visit-baseline-eb-morphology`** algorithm solves this cleanly across all three entry points (`reanalyze_archive`, `lookup_object`, and `compute_star_curve_stats_with_hours`):

1. **Clock-time Voronoi visit-weighted baseline:** Exposures are clustered into visits using timestamp gaps (`VISIT_GAP_HOURS = 0.15 h`). Each visit receives a weight proportional to its local clock-time interval (Voronoi/trapezoidal spacing), eliminating dense-visit bias.
2. **Time-reversal-symmetric wide-eclipse continuum guard:** When a deep eclipse lasts across more than 40% of the observing window, a plain weighted median can sink into the eclipse trough. If the minimum lies strictly inside the window with `≥ 15%` recovery on *both* flanks and a multi-visit bright continuum plateau (`≥ 88%` of maximum), the baseline anchors to the bright out-of-eclipse continuum. This rule is invariant under time reversal and never triggers on monotonic outbursts.
3. **Deep / V-shaped / multi-point eclipse classification:** Strong dips confirmed across aperture, 2D PSF, and DIA photometry (including deep 2-point eclipses in short visits) are classified as `eclipsing_binary` rather than falling through to `planet_or_lens`.
4. **Partial-edge eclipse morphology check (`PARTIAL_ECLIPSE_EDGE`):** Following Kepler, TESS, and Gaia DR3 eclipsing binary catalog standards, the engine tests whether the light curve captures **both ingress and egress** (a complete eclipse bracketed by continuum on both sides) or only a **partial one-sided edge drop** at the start or end of the 5-day window.

---

## 3. How We Reject False Positives

- **Blended-neighbor PSF check (`PSF_MISMATCH`):** A `BLENDED_BINARY` label cannot bypass `PSF_MISMATCH` when a deep `r15` aperture dip is contradicted by flat PSF and flat DIA fluxes.
- **Aperture growth check (`APERTURE_BLEND`):** Compares `r15`, `r25`, and `r35` depths on DQ-clean epochs to flag nearby blended eclipsing stars contaminating the outer aperture ring.
- **Chip-wide and comparison-star vetoes:** `EPOCH_SYSTEMATIC` and `COMPARISON_CORRELATED` reject synchronized detector drops.
- **Real pixel-stamp confirmation:** Every discovery carries `15×15` Roman F146 cutouts across all epochs so reviewers can visually confirm an isolated point source physically dimming and recovering.

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Requires `≥ 16` DQ-clean epochs, all vetoes passed, and a **complete eclipse** (recovery observed on both sides of minimum).
- **`MEDIUM` (`PARTIAL_ECLIPSE_EDGE`):** Genuine deep eclipse whose ingress or egress falls outside the observing window (only one side of the dip is observed). Kept honestly in `MEDIUM` until longer Roman baselines capture the full orbital period.
- **`LOW`:** Sparse coverage (`< 16` clean epochs).

---

## 5. Peer-Reviewed References

1. **Kepler Eclipsing Binary Catalog:** Kirk, B., Conroy, K., Prša, A., et al. (2016), *Kepler Eclipsing Binary Stars. VII. The Catalog of Eclipsing Binaries Found in the Entire Kepler Data-Set*, *The Astronomical Journal*, 151, 68 — [DOI:10.3847/0004-6256/151/3/68](https://doi.org/10.3847/0004-6256/151/3/68).
2. **TESS Eclipsing Binary Catalog:** Prša, A., Kochoska, A., Conroy, K. E., et al. (2022), *TESS Eclipsing Binary Stars. I. Short Cadence Observations of 4584 Eclipsing Binaries in Sectors 1–26*, *ApJS*, 258, 16 — [DOI:10.3847/1538-4365/ac324a](https://doi.org/10.3847/1538-4365/ac324a).
3. **Gaia DR3 Eclipsing Binary Catalog:** Mowlavi, N., Holl, B., Lecoeur-Taïbi, I., et al. (2023), *Gaia Data Release 3. The first Gaia catalogue of eclipsing binary candidates*, *Astronomy & Astrophysics*, 674, A16 — [DOI:10.1051/0004-6361/202245330](https://doi.org/10.1051/0004-6361/202245330).
4. **Background blend & centroid vetting:** Bryson, S. T., et al. (2013), *Identification of Background False Positives from Kepler Data*, *PASP*, 125, 889–923 — [DOI:10.1086/671767](https://doi.org/10.1086/671767).
