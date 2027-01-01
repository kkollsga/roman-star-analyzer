# Unexplained Signals (`unexplained_signal`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/share.rs`](../../src/share.rs)

---

## 1. Plain-Language Overview

Sometimes a real star changes brightness clearly and passes every instrumental quality check, yet its light curve does not cleanly match a planet transit, microlensing curve, stellar flare, eclipsing binary, or smooth pulsation.

Instead of forcing an ambiguous signal into an exciting label — or throwing it away — we place it honestly in **Unexplained Signals** for human inspection and future multi-season follow-up.

---

## 2. How the Algorithm Triages Unexplained Signals

1. **Statistical significance gate:** The star shows strong, multi-epoch flux variation well above local photometric noise and comparison-star scatter.
2. **Template competition:** Every significant star is tested against all physical models: periodic box transit (BLS), Paczyński / FSPL microlensing, FRED stellar flare, eclipsing binary (complete or partial edge), and periodic pulsation.
3. **Residual / ambiguity routing:** If the signal passes all false-positive vetoes (`PASS`), but no single physical template achieves a clean win — for example, a slow asymmetric brightening, an irregular dipper/YSO-like drop, or a multi-component outburst — the engine assigns `unexplained_signal`.

---

## 3. How We Reject False Positives

Unexplained signals must clear the **exact same strict vetting gates** as named astrophysical classes:

- **`EPOCH_SYSTEMATIC`:** Rejects synchronized chip-wide jumps or drops.
- **`COMPARISON_CORRELATED`:** Rejects local background or zeropoint drift shared with DQ-clean comparison stars.
- **`APERTURE_BLEND` & `PSF_MISMATCH`:** Rejects aperture-only artifacts and blended-neighbor contamination.
- **Visual stamp QC:** Every unexplained candidate includes `15×15` pixel cutouts across all epochs so reviewers can inspect the star directly for subtle crowding or diffraction spikes.

---

## 4. Confidence Tiers & Current Limits

- **No unmodeled `HIGH` promotions:** By design, `unexplained_signal` candidates stay in **`MEDIUM`** (deep `≥ 16`-epoch sectors) or **`LOW`** (`< 16` epochs). Earning a `HIGH` label requires a physical model match or external multi-epoch confirmation.
- **Why this matters for science:** Many real astrophysical phenomena — young stellar object (YSO) dippers, cataclysmic variables, heartbeat stars, and blended binary microlensing — first appear as "unexplained" in a short 5-day baseline before longer Roman monitoring reveals their true nature.

---

## 5. Peer-Reviewed References

1. **Automated triage & false-positive vetting:** Coughlin, J. L., Mullally, F., Thompson, S. E., et al. (2016), *Planetary Candidates Observed by Kepler. VII. The First Fully Uniform Catalog Based on the Entire 48-Month Data Set (Q1–Q17 DR24)*, *ApJS*, 224, 12 — [DOI:10.3847/0067-0049/224/1/12](https://doi.org/10.3847/0067-0049/224/1/12).
2. **Correlated noise & anomaly thresholds:** Pont, F., Zucker, S., & Queloz, D. (2006), *The effect of red noise on planetary transit detection*, *MNRAS*, 373, 231–242 — [DOI:10.1111/j.1365-2966.2006.11012.x](https://doi.org/10.1111/j.1365-2966.2006.11012.x).
3. **Roman Wide-Field Time-Domain Survey context:** Spergel, D., et al. (2015), *WFIRST-AFTA 2015 Report*, [arXiv:1503.03757](https://arxiv.org/abs/1503.03757).
