# Asteroids & Solar System Movers (`solar_system_mover`)

> **Code modules:** [`src/transients.rs`](../../src/transients.rs) · [`src/share.rs`](../../src/share.rs) · [`tests/phase3_science_tests.rs`](../../tests/phase3_science_tests.rs)

---

## 1. Plain-Language Overview

While distant stars stay fixed in place over hours, Solar System asteroids, Kuiper Belt objects, and comets move steadily across the sky.

When we subtract a reference image of the static stars from each Roman exposure, stationary stars disappear and moving asteroids stand out as bright points stepping along a straight path from frame to frame.

---

## 2. How the Algorithm Detects and Links Movers

1. **Difference-Image Analysis (`RCTD1`):** For each accepted exposure, the engine builds a 4-basis Alard–Lupton / Bramich kernel against the sector's median reference image and extracts every `≥ 5σ` positive residual peak with its `9×9` pixel stamp (`RCTD1` binary archive).
2. **Static-artifact removal:** Any residual that repeats at the same detector pixel across epochs (`DET_RECUR_RADIUS_PX = 0.45 px` with `SKY_DITHER_THRESH_PX = 0.75 px`), or sits inside a saturated-star core/halo mask, is removed before track linking.
3. **Linear sky-motion linking (`link_movers_from_archive()`):** The linker pairs detections across epochs on the celestial sphere (handling RA `0°/360°` wrap-around cleanly) and fits constant angular velocity tracks $(\dot{\alpha}\cos\delta, \dot{\delta})$ requiring at least **`MIN_MOVER_LINK_EPOCHS = 5`** distinct exposures.
4. **Cross-detector stitching (`src/share.rs`):** During community inventory synthesis, trajectories that cross the gap between adjacent Roman WFI detectors are linked into unified multi-chip tracks (for example, `F1/WFI10 → WFI01` with 19 points and `0.109″` RMS, and `F4/WFI17 → WFI14` with 21 points and `0.092″` RMS).
5. **Trail morphology (`Phase 3B`):** Second-order image moments on each `9×9` stamp measure elongation (axis ratio) and position angle so fast-moving trailed asteroids are characterized accurately.
6. **Known-object matching & orbit readiness (`Phase 3D`):** Tracks are checked against NASA JPL Horizons (observatory code `-211` for Roman at L2) and evaluated for Minor Planet Center (MPC) ADES orbit readiness: unique observation IDs, valid ISO-8601 UTC timestamps, finite ICRS spacecraft position vectors, valid WCS, astrometric RMS, and minimum arc length (`≥ 2 h`).

---

## 3. How We Reject False Positives

- **Dipole veto:** Misaligned bright stars leave positive-negative dipole pairs in difference images. The extractor measures `neg_dipole_ratio` on each `9×9` stamp and rejects dipole-dominated residuals.
- **Saturated-star halo veto:** Saturated cores (`SAT_DQ_BIT = 0x0002`, area `≥ 240 px`) and their diffraction wings are masked across every epoch, including intermediate mover positions.
- **Strict RMS and cadence gates:** Random noise alignments fail tight linear-fit astrometric RMS bounds and monotonic time-order checks.
- **Honest hazard labeling:** Apparent sky speed alone cannot prove whether an asteroid is a Near-Earth Object (NEO) or Main-Belt Asteroid without a solved orbit. Every un-matched track is explicitly labeled **`Unassessed · Needs Orbit`**, never as a confirmed hazard.

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Clean, high-SNR linear track with `≥ 5` verified `RCTD1` epochs, low astrometric RMS, clean stamp morphology, and strong multi-epoch consistency.
- **`MEDIUM`:** Real linear track with lower SNR, shorter time arc, or crowded-field proximity requiring follow-up epochs before orbit fitting.
- **Orbit-fit requirement:** A single 2–5 hour arc gives sky-plane velocity, not a full 6-element Keplerian orbit. True orbit determination requires multi-night linkage across separate visits.

---

## 5. Peer-Reviewed References

1. **Solar System science with Roman:** Holler, B. J., Milam, S. N., Lunine, J. I., et al. (2018), *Solar system science with the Wide-Field Infrared Survey Telescope*, *JATIS*, 4(3), 034003 — [DOI:10.1117/1.JATIS.4.3.034003](https://doi.org/10.1117/1.JATIS.4.3.034003).
2. **Optimal image subtraction (DIA):** Alard, C., & Lupton, R. H. (1998), *A Method for Optimal Image Subtraction*, *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984); Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *Proper Image Subtraction*, *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
3. **Short-arc orbit determination & uncertainties:** Bernstein, G., & Khushalani, B. (2000), *Orbit Fitting and Uncertainties for Kuiper Belt Objects*, *The Astronomical Journal*, 120, 3323–3332 — [DOI:10.1086/316868](https://doi.org/10.1086/316868).
