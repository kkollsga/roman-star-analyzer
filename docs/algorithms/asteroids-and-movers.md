# Asteroids & Solar System Movers (`solar_system_mover`)

> **Code modules:** [`src/transients.rs`](../../src/transients.rs) · [`src/share.rs`](../../src/share.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`src/cutout.rs`](../../src/cutout.rs) · [`tests/transients_tests.rs`](../../tests/transients_tests.rs) · [`tests/phase3_forced_multivisit_tests.rs`](../../tests/phase3_forced_multivisit_tests.rs)

---

## 1. Observer Overview

Distant stars remain fixed over hours, while Solar System asteroids and comets move steadily across the sky. When we subtract a static reference frame of fixed stars from each Roman exposure, stationary stars vanish and moving objects appear as points stepping along a straight line.

With only a few hours of commissioning observations, we can measure an asteroid's apparent sky speed, **not** its full orbit around the Sun. Unmatched tracks stay labeled **`Unassessed · Needs Orbit`**.

---

## 2. Technical Detection & Linking Pipeline (`src/transients.rs`, `src/share.rs`)

1. **`RCTD1` scalar difference extraction (`transients.rs:1419–1525`):**
   - For each accepted exposure $I$, the extractor subtracts a scalar-scaled reference $R$ (initially 1 frame, then 5-frame median): $D_i = I_i - p_t R_i$.
   - Detections require $D_i \ge 6 s_i$ where $s_i = \max(\sigma_I, \sigma_R, 10^{-4}, 2\,\mathrm{MAD}_{R,i}, 0.10 |R_i|)$, a valid `5×5` neighborhood, `≥ 2` supporting pixels `> 8%` of peak, and concentration `≤ 0.62`.
   - Each epoch archive stores up to **`2,000` detections and `256` `9×9` stamps**. *(Note: `RCTD1` uses scalar scaling, not the 4-basis convolution kernel used by catalog-star DIA.)*
2. **Artifact & saturation masking (`transients.rs:1158, 1891`):**
   - Detector-coordinate residuals recurring within `DET_RECUR_RADIUS_PX = 0.45 px` across `≥ 3` distinct epochs are filtered out before mover linking.
   - Optional `roman-l2-v5` master-frame saturated/invalid components (`SAT_DQ_BIT = 0x0002`, area `≥ 240 px`) are masked via circular halo expansion (diffraction spikes are not geometrically modeled).
3. **Single-detector track linking & weighted tangent-plane refit (`src/transients.rs`):**
   - Links seed pairs in registered **reference-pixel coordinates** using linear motion over elapsed hours, requiring at least **`MIN_MOVER_LINK_EPOCHS = 5`** distinct frames.
   - Refits every surviving track with **inverse-variance `SNR²` weighting** (`w_i = clamp(SNR_i, 3, 200)²`). When all detections carry valid GWCS sky coordinates (`TRANSIENT_FLAG_HAS_WCS`), refits on an exact RA-wrap-aware gnomonic TAN tangent plane `(ξ, η)` centered at the circular mean `(ra0, dec0)` to measure true sky-plane speed (`tangentSpeedArcsecHr`, used as `speedArcsecPerHour`) and weighted astrometric RMS (`tangentRmsArcsec`).
4. **Cross-detector trajectory stitching (`src/share.rs`):**
   - During community inventory synthesis, non-overlapping track segments across adjacent WFI chips are stitched in RA-wrap-aware tangent-plane coordinates when the time gap is `≤ 6 h`, speeds agree within `15%`, directions agree within `12°`, and combined RMS is `≤ 0.35″` (verified in the inventory on `F1/WFI10 → WFI01` with 19 detections and `0.109″` RMS).
5. **Trail morphology (`src/transients.rs`, `src/cutout.rs`):**
   - Second-order image moments (axis ratio and position angle) are measured from the **best clean `9×9` stamp** of the track rather than a joint multi-epoch trail fit.
6. **Optional known-object lookup & orbit readiness (`src/registry.rs`, `src/main.rs`, `src/transients.rs`):**
   - Optional enrichment (`--enrich-jpl`) queries the **NASA JPL Small-Body Identification API** (`sb_ident.api`) using a verified geocentric ICRF spacecraft state vector (`xobs=x,y,z[,vx,vy,vz]` in km and km/s from `roman-l2-v5` manifests, requiring an explicit geocentric frame — `GCRS`, `GEOCENTRIC`, `GEOCENTRIC_ICRF`, or `GEOCENTRIC_ICRS` — and norm in `[100, 5_000_000]` km, because MPC observatory code `289` is not yet registered in JPL's `obscode` table), whole-second UTC `obs-time` (`YYYY-MM-DD_HH:MM:SS`), and JPL's hyphen-delimited sexagesimal center + half-width parameters (`fov-ra-center`, `fov-dec-center` with `M` prefix for southern declinations, `fov-ra-hwidth`, `fov-dec-hwidth`). Legacy shards without spacecraft position vectors emit `jplStatus: "UNAVAILABLE_NO_EPHEMERIS"`; non-geocentric or ambiguous frames (including current Roman L2 ASDF `ICRS/BCRS` ~1 AU barycentric headers or bare `ICRS`) fail closed with `jplStatus: "UNAVAILABLE_UNVERIFIED_EPHEMERIS"`; HTTP/API errors, count mismatches, and malformed/incomplete responses fail closed (`jplStatus: "ERROR"` with `jplError`) rather than collapsing to no-match. The response parser handles JPL's native `dd mm'ss"` declination punctuation, `Visual magnitude (V)`, and scientific-notation RA/Dec rates. (Roman's JPL Horizons ID is `-211`; its MPC observatory code is `289`.)
   - `assess_mover_orbit_readiness()` requires **`≥ 5` unique observation IDs**, valid ISO-8601 UTC timestamps, finite ICRS spacecraft position **and velocity** vectors, valid WCS, bounded astrometric RMS, and **either `≥ 6 h` of arc or two tracklets separated by `≥ 2 h`**.
   - Exported MPC ADES tables are explicitly marked **`DRAFT`** and currently omit spacecraft position columns.

---

## 3. Quality-Control Filters & Coverage Notes

- **Conditional dipole filter (`transients.rs:1516`):** Computes `neg_dipole_ratio` from the most negative pixel in the `5×5` neighborhood and rejects residuals with `neg_dipole_ratio ≥ 0.45` over bright reference pixels.
- **Rate-regime labeling (`transients.rs:1785`):** Apparent angular speed buckets (`< 8″/hr` Slow/Outer-Belt, `8–55″/hr` Main-Belt-Like, `55–110″/hr` Elevated, `> 110″/hr` Fast Rate · Possible NEO) are preliminary rate descriptions only. In Rust, `classify_mover_regime_and_threat` emits `Unassessed · Follow-up` (`55–110″/hr`) and `Watch · Needs Orbit` (`> 110″/hr`), while the web viewer normalizes all un-matched tracks without orbital elements to **`Unassessed · Needs Orbit`**.
- **Partial `RCTD1` sky coverage:** Older stellar-only shards without `transients/*.rctd1.lz4` contribute 0 mover epochs until upgraded with `RCTD1` extraction.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:542–600`)

- **`HIGH`:** Requires **`≥ 7` linked detections**, valid WCS, linear fit RMS `≤ 1.0 px`, total displacement `≥ 12 px`, `displacement / RMS ≥ 25`, median SNR `≥ 8`, and either `0` stored stamps or `≥ 2` clean stamps.
- **`MEDIUM`:** Requires **`≥ 5` linked detections**, valid WCS, linear fit RMS `≤ 1.25 px`, total displacement `≥ 6 px`, `displacement / RMS ≥ 12`, and median SNR `≥ 6` (without meeting all `HIGH` cuts).
- **`LOW`:** `≥ 5` linked detections failing one or more `MEDIUM` quality cuts (for example, missing WCS, RMS `> 1.25 px`, displacement `< 6 px`, `displacement / RMS < 12`, or median SNR `< 6`). Fewer than `5` detections are `INSUFFICIENT`.

---

## 5. Literature & Standards References

1. **Solar System science with Roman:** Holler, B. J., Milam, S. N., Bauer, J. M., et al. (2018), *Solar system science with the Wide-Field Infrared Survey Telescope*, *JATIS*, 4(3), 034003 — [DOI:10.1117/1.JATIS.4.3.034003](https://doi.org/10.1117/1.JATIS.4.3.034003).
2. **Short-arc orbit determination & uncertainties:** Bernstein, G., & Khushalani, B. (2000), *Orbit Fitting and Uncertainties for Kuiper Belt Objects*, *AJ*, 120, 3323–3332 — [DOI:10.1086/316868](https://doi.org/10.1086/316868).
3. **Difference-image analysis background:** Alard, C., & Lupton, R. H. (1998), *ApJ*, 503, 325 — [DOI:10.1086/305984](https://doi.org/10.1086/305984); Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), *ApJ*, 830, 27 — [DOI:10.3847/0004-637X/830/1/27](https://doi.org/10.3847/0004-637X/830/1/27).
4. **MPC ADES specification:** Minor Planet Center — [ADES Format Documentation](https://docs.minorplanetcenter.net/mpc-ops-docs/observations/ades-format/).
