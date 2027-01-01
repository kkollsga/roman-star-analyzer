# Unexplained Signals (`unexplained_signal`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`src/confidence.rs`](../../src/confidence.rs) · [`src/share.rs`](../../src/share.rs)

---

## 1. Observer Overview

When a shortlisted star varies clearly and passes instrumental vetting, yet does not match our transit, microlensing, flare, eclipsing-binary, or smooth-variable criteria, we place it in **Unexplained Signals** as an **unclassified variability candidate requiring human review**.

Keeping ambiguous signals in a conservative bucket avoids forcing uncertain light curves into premature astrophysical labels during short **5.0–5.4 hour** Bulge and **21.2 hour** LMC commissioning windows.

---

## 2. Technical Routing Behavior (`src/timeseries.rs:5833`, `src/confidence.rs:501`)

1. **Screening scope:** Reanalysis screens all catalog stars with `≥ ~75%` usable epochs and, in uncapped default mode (`top_candidates = 0`), runs full template competition on **every** statistically qualifying star and retains every vetted eligible discovery (an explicit `--top-candidates N` cap remains optional for bounded runs).
2. **Fallback assignment (`timeseries.rs:5833–5838`):** If a vetted shortlisted candidate does not earn a transit, microlensing, FRED flare, eclipsing-binary, or periodic/smooth-variable assignment, it falls through to `unexplained_signal`. *(Note: some ambiguous lens and flare candidates are intentionally redirected into `planet_or_lens` or `stellar_flare` at `MEDIUM` via `timeseries.rs:4570–4601`, so `unexplained_signal` is the final fallback rather than the sole destination for all model-competition ties.)*
3. **No dedicated exotic templates yet:** The current code does not fit explicit physical young-stellar-object (YSO) dipper, cataclysmic-variable, or heartbeat-star models.

---

## 3. Emitted Vetting Codes & Review Aids

- **Shared hard vetoes:** Must clear `EPOCH_SYSTEMATIC`, `COMPARISON_CORRELATED` (for dips), `APERTURE_BLEND`, and `PSF_MISMATCH` (`PSF_CONTRADICTED`).
- **Multi-channel check (`confidence.rs:275`):** Uses `!psf_available || psf_confirmed || dia_confirmed`.
- **Visual stamp review:** Where retained in `candidate_stamps.json`, `15×15` tapered Roman F146 cutouts help reviewers check for crowding, diffraction spikes, or neighbor contamination.

---

## 4. Authoritative Confidence Policy (`src/confidence.rs:501–527`)

- **`HIGH`:** Explicitly **disabled** for `unexplained_signal`.
- **`MEDIUM`:** Requires `≥ 16` clean epochs, no hard veto (including `SINGLE_EPOCH_OUTLIER`, which requires `≥ 2` deviating clean epochs or a multi-epoch model fit), `multi_channel_ok`, and a maximum excursion **`≥ 6σ`**.
- **`LOW`:** `6–15` clean epochs (`SPARSE_COVERAGE`), or `≥ 16` clean epochs whose excursion is `< 6σ` or fails `multi_channel_ok`.

---

## 5. Literature References

1. **Automated vetting & triage:** Coughlin, J. L., Mullally, F., Thompson, S. E., et al. (2016), *Planetary Candidates Observed by Kepler. VII.*, *ApJS*, 224, 12 — [DOI:10.3847/0067-0049/224/1/12](https://doi.org/10.3847/0067-0049/224/1/12).
2. **Correlated noise & false-alarm control:** Pont, F., Zucker, S., & Queloz, D. (2006), *The effect of red noise on planetary transit detection*, *MNRAS*, 373, 231–242 — [DOI:10.1111/j.1365-2966.2006.11012.x](https://doi.org/10.1111/j.1365-2966.2006.11012.x).
3. **Mission design report (non-refereed study report):** Spergel, D., et al. (2015), *WFIRST-AFTA 2015 Report*, [arXiv:1503.03757](https://arxiv.org/abs/1503.03757).
