# Stellar Flares (`stellar_flare`)

> **Code modules:** [`src/timeseries.rs`](../../src/timeseries.rs) · [`tests/confidence_tests.rs`](../../tests/confidence_tests.rs)

---

## 1. Plain-Language Overview

A stellar flare is a sudden, intense magnetic explosion in a star's outer atmosphere — similar to a solar flare on our Sun, but often hundreds or thousands of times more energetic on active red dwarf (M-dwarf) stars.

In a Roman light curve, a classic flare shows a **sharp, fast rise** followed by a **slower exponential fade** back to the star's quiet baseline brightness.

---

## 2. How the Algorithm Detects Flares

1. **Quiescent baseline:** The engine establishes the star's quiet flux level using the clock-time Voronoi visit-weighted baseline (`estimate_robust_baseline_flux()`).
2. **FRED template fit:** Positive excursions above the baseline are fit with a **Fast-Rise, Exponential-Decay (FRED)** model and compared against a flat constant baseline ($\Delta\chi^2_{\mathrm{FRED}}$), a symmetric Paczyński microlensing curve, and a periodic sinusoid.
3. **Asymmetry & sharpness check:** A genuine flare rises rapidly and decays asymmetrically rather than oscillating smoothly like a pulsating star or rising symmetrically like a microlensing event.
4. **Cross-channel confirmation:** The flare amplitude must appear consistently in aperture photometry, 2D PSF photometry, and difference-image (`DIA`) flux on the exact target star.

---

## 3. How We Reject False Positives

Short upward spikes are one of the easiest artifacts to trigger in space-telescope photometry (cosmic rays, persistence, chip-wide sky jumps, or blended neighbors). We enforce four strict vetoes:

1. **Unbounded chip-wide spike veto (`det-v8`):** Any epoch where multiple unrelated stars on the same detector jump upward together is vetoed as `EPOCH_SYSTEMATIC`, regardless of flare amplitude. This removed dozens of false flares caused by synchronized detector jumps.
2. **Comparison-star correlation veto (`COMPARISON_CORRELATED`):** Nearby DQ-clean steady comparison stars must stay flat during the flare epochs.
3. **PSF and DIA contradiction veto (`PSF_MISMATCH`):** A cosmic ray or hot pixel hitting the edge of an aperture raises aperture flux without matching the empirical PSF or DIA core flux, triggering an immediate veto.
4. **Periodic-variable veto:** Smoothly repeating oscillations are routed to `pulsating_rotating_variable` rather than `stellar_flare`.

---

## 4. Confidence Tiers & Current Limits

- **`HIGH`:** Requires `≥ 16` DQ-clean epochs, multi-point flare structure or strong cross-channel confirmation (`aperture + PSF + DIA`), and zero systematic or comparison-star vetoes. In the full 126-sector preview dataset, only **3 clean localized flares** earn `HIGH`.
- **`MEDIUM`:** Passes vetting, but shows single-epoch peak dominance, weaker multi-channel SNR, or edge-of-window decay that prevents full FRED decay confirmation.
- **`LOW`:** Sparse coverage (`< 16` clean epochs).

---

## 5. Peer-Reviewed References

1. **Empirical stellar flare morphology (FRED):** Davenport, J. R. A., Hawley, S. L., et al. (2014), *Kepler Flares. II. The Temporal Morphology of White-Light Flares on GJ 1243*, *ApJ*, 797, 122 — [DOI:10.1088/0004-637X/797/2/122](https://doi.org/10.1088/0004-637X/797/2/122).
2. **Large-scale space-telescope flare catalog & vetting:** Davenport, J. R. A. (2016), *The Kepler Catalog of Stellar Flares*, *The Astrophysical Journal*, 829, 23 — [DOI:10.3847/0004-637X/829/1/23](https://doi.org/10.3847/0004-637X/829/1/23).
3. **Crowded-field PSF photometry:** Stetson, P. B. (1987), *DAOPHOT: A computer program for crowded-field stellar photometry*, *PASP*, 99, 191 — [DOI:10.1086/131977](https://doi.org/10.1086/131977).
