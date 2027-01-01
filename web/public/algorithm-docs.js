/**
 * Algorithm & Methodology Reference Data (Single Source of Truth for Web UI)
 *
 * Two-layer presentation inspired by ASD-STE100 Simplified Technical English:
 * plain-language observer overview paired with exact code-verified thresholds,
 * emitted Rust reason codes, conditional fallbacks, and literature references.
 * Strictly synchronized with docs/algorithms/*.md and src/{planet,timeseries,transients,confidence}.rs.
 */

const REPO_DOC_BASE = 'https://github.com/kkollsga/roman-star-analyzer/blob/main/docs/algorithms';

export const ALGORITHM_DOCS = {
  planet_or_lens: {
    id: 'planet_or_lens',
    icon: '✦',
    title: 'Planets & Microlensing',
    kicker: 'ALGORITHM & QC · PLANET_OR_LENS',
    docUrl: `${REPO_DOC_BASE}/planets-and-lenses.md`,
    sourceModules: ['src/planet.rs', 'src/confidence.rs', 'src/timeseries.rs', 'tests/planet_tests.rs'],
    summary:
      'Roman looks for distant worlds via shallow transit-like dips or smooth, symmetric gravitational microlensing brightenings. Because current STScI commissioning sequences span only 5.0–5.4 hours (Bulge) and 21.2 hours (LMC), these entries are transit-like or lens-like candidates rather than confirmed exoplanets.',
    steps: [
      'Compute a Voronoi clock-time visit-weighted baseline (estimate_robust_baseline_flux) on DQ-clean exposures so uneven visit spacing does not bias the continuum.',
      'Transit channel: weighted two-level BLS computes box significance S (adjusted by an empirical red-noise factor). Periodic BLS requires ≥ 6 h span (128 phase bins, ≥ 3 in-box points, ≥ 2 cycles), so all 108 Bulge sectors (5.0–5.4 h) run single-event BLS. Non-EB 2-point dips can stay MEDIUM (CADENCE_LIMITED_2PT).',
      'Microlensing channel: fit Paczyński PSPL and numerical uniform-disk FSPL (241×97 quadrature table, PSPL for u/ρ ≥ 6), competing against flare, drift, and harmonic models. BINARY_CAUSTIC flags localized residual runs as a heuristic precursor.',
      'Emit explicit per-channel evidence (psfEvidence/diaEvidence: CONFIRMED, CONTRADICTED, UNAVAILABLE, INSUFFICIENT_SAMPLES) with multi_channel_ok = !psf_available || psf_confirmed || dia_confirmed, plus empirical 1-mag quiet-star uncertainty calibration when ≥ 15 quiet stars occupy a bin.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Emitted veto (reason CHIP_SYSTEMATIC): flags epochs where ≥ 3.5% of ≥ 50 reference stars dip (or ≥ 12% drop ≥ 2%).' },
      { code: 'COMPARISON_CORRELATED', desc: 'Emitted veto (det-v10): compares dip AND brightening targets on DQ-clean epochs against up to 4 quiet neighbor stars (χ²_red < 2.2, |Δm| ≤ 0.8, sep ≥ 20 px) plus local brightening pairs within 250 px (r ≥ 0.65).' },
      { code: 'APERTURE_BLEND', desc: 'Emitted veto: flags dips where r15 depth < 45% of primary, or r35 > 2.2× r15 with r15 < 50% of primary.' },
      { code: 'PSF_MISMATCH', desc: 'Emitted veto (reason PSF_CONTRADICTED): rejects ≥ 0.8% dips where PSF depth < 35% of primary (and ≥ 1.5% brightenings where PSF amplitude < 30% of primary).' },
      { code: 'Real & synthetic benchmarks', desc: 'Synthetic benchmark-recovery (30 trials, 120 pt/20 h): 83.33% transit, 100% FSPL, 0/30 FPs. Single-star real-cadence benchmark-archive (30 trials; real PSF/DIA/aperture/centroid vetting & subtype checks, excluding chip/neighbor correlation): Bulge gbtds_f1_wfi01 (5.37 h) = 0% 2.5% transit, 73.3% FSPL, 86.7% flare, 96.7% EB, 0% quiet null; LMC lmc_1018_wfi01 (21.21 h) = 40.0% 2.5% transit, 96.7% FSPL, 90.0% flare, 96.7% EB, 0% quiet null.' },
    ],
    confidence:
      'HIGH Transit (confidence.rs): ≥ 16 clean epochs, multi_channel_ok, ≥ 3 in-transit pts, BLS SNR ≥ 8, odd/even 0.80–1.25 (when measurable), secondary SNR < 4, no ambiguity (period optional). HIGH Microlensing: Δχ² ≥ 50, outside χ²_red ≤ 3, leave-two-out SNR ≥ 4.5, flare/drift/harmonic Δχ² margins ≥ 10. All 11 current uncapped det-v10 entries sit in MEDIUM (9 LMC transit, 2 ambiguity-routed Bulge brightening).',
    references: [
      {
        citation: 'Kovács, G., Zucker, S., & Mazeh, T. (2002), A box-fitting algorithm in the search for periodic transits, A&A, 391, 369.',
        url: 'https://doi.org/10.1051/0004-6361:20020802',
        label: 'DOI:10.1051/0004-6361:20020802',
      },
      {
        citation: 'Paczyński, B. (1986), Gravitational microlensing by the galactic halo, ApJ, 304, 1.',
        url: 'https://doi.org/10.1086/164140',
        label: 'DOI:10.1086/164140',
      },
      {
        citation: 'Witt, H. J., & Mao, S. (1994), Can lensed stars be regarded as pointlike for microlensing by MACHOs?, ApJ, 430, 505.',
        url: 'https://doi.org/10.1086/174426',
        label: 'DOI:10.1086/174426',
      },
      {
        citation: 'Penny, M. T., Gaudi, B. S., et al. (2019), Predictions of the WFIRST Microlensing Survey. I. Bound Planet Detection Rates, ApJS, 241, 3.',
        url: 'https://doi.org/10.3847/1538-4365/aafb69',
        label: 'DOI:10.3847/1538-4365/aafb69',
      },
      {
        citation: 'Pont, F., Zucker, S., & Queloz, D. (2006), The effect of red noise on planetary transit detection, MNRAS, 373, 231.',
        url: 'https://doi.org/10.1111/j.1365-2966.2006.11012.x',
        label: 'DOI:10.1111/j.1365-2966.2006.11012.x',
      },
      {
        citation: 'Bryson, S. T., et al. (2013), Identification of Background False Positives from Kepler Data, PASP, 125, 889.',
        url: 'https://doi.org/10.1086/671767',
        label: 'DOI:10.1086/671767',
      },
      {
        citation: 'Coughlin, J. L., et al. (2016), Planetary Candidates Observed by Kepler. VII., ApJS, 224, 12.',
        url: 'https://doi.org/10.3847/0067-0049/224/1/12',
        label: 'DOI:10.3847/0067-0049/224/1/12',
      },
    ],
  },

  solar_system_mover: {
    id: 'solar_system_mover',
    icon: '☄',
    title: 'Asteroids & Solar System Movers',
    kicker: 'ALGORITHM & QC · SOLAR_SYSTEM_MOVER',
    docUrl: `${REPO_DOC_BASE}/asteroids-and-movers.md`,
    sourceModules: ['src/transients.rs', 'src/share.rs', 'src/confidence.rs', 'src/cutout.rs', 'tests/transients_tests.rs'],
    summary:
      'Distant stars stay fixed over hours, while Solar System asteroids step steadily across the sky. Subtracting a static reference removes fixed stars and reveals moving objects as straight tracks. Short 5–21 hour arcs measure sky speed only, never a solved orbit.',
    steps: [
      'RCTD1 extraction (scalar scaling, separate from 4-basis catalog-star DIA): compute D = I − p_t R against a 1-frame bootstrap (then 5-frame median) reference. Require D ≥ 6s, valid 5×5 patch, ≥ 2 neighbors > 8% peak, concentration ≤ 0.62; retain up to 2,000 detections and 256 9×9 stamps per epoch.',
      'Reject detector-pixel artifacts recurring within 0.45 px across ≥ 3 epochs, and mask optional v5 master-frame saturated cores (area ≥ 240 px) via circular halo expansion.',
      'Single-detector linking seeds linear motion in registered reference-pixel coordinates (≥ 5 frames) and refits surviving tracks with inverse-variance SNR² weighting on an exact RA-wrap-aware gnomonic TAN tangent plane (when GWCS is present), emitting tangentSpeedArcsecHr and tangentRmsArcsec. Trail axis ratio and PA come from the best clean 9×9 stamp.',
      'Cross-detector stitching (share.rs) merges non-overlapping tracks across adjacent WFI chips in RA-wrap-aware tangent-plane coordinates (gap ≤ 6 h, speed within 15%, angle within 12°, RMS ≤ 0.35″; e.g., F1/WFI10→WFI01: 19 pts, 0.109″ RMS).',
      'Optional JPL Small-Body Identification lookup (--enrich-jpl) uses a verified geocentric ICRF spacecraft state vector (xobs=x,y,z[,vx,vy,vz] from roman-l2-v5 manifests, requiring an explicit geocentric frame — GCRS, GEOCENTRIC, GEOCENTRIC_ICRF, or GEOCENTRIC_ICRS — and norm in [100, 5,000,000] km, since MPC 289 is not yet in JPL’s obscode table), whole-second UTC obs-time (YYYY-MM-DD_HH:MM:SS), and center + half-width sexagesimal FOV queries (M-prefix negative Dec). Legacy shards lacking ephemeris emit UNAVAILABLE_NO_EPHEMERIS; non-geocentric or ambiguous frames (including current Roman L2 ICRS/BCRS ~1 AU barycentric headers or bare ICRS) fail closed with UNAVAILABLE_UNVERIFIED_EPHEMERIS; API errors, count mismatches, and malformed rows fail closed (jplStatus: ERROR). Orbit readiness requires ≥ 5 unique obs IDs, valid UTC, finite ICRS observer position & velocity vectors, WCS, bounded RMS, and ≥ 6 h arc or 2 tracklets ≥ 2 h apart. ADES output is marked DRAFT (omitting spacecraft vectors).',
    ],
    vetoes: [
      { code: 'Dipole filter', desc: 'Extraction check: rejects residuals with neg_dipole_ratio ≥ 0.45 over bright reference pixels.' },
      { code: 'Detector recurrence', desc: 'Extraction check: filters static hot pixels/residuals repeating within 0.45 px across ≥ 3 epochs.' },
      { code: 'Saturated cores', desc: 'Extraction check: circular halo mask around optional master-frame saturated components (no spike geometry).' },
      { code: 'Neutral orbit policy', desc: 'Presentation rule: rate buckets (< 8, 8–55, 55–110, > 110″/hr). Rust tags elevated/fast tracks "Unassessed · Follow-up" / "Watch · Needs Orbit"; the web viewer normalizes all unmatched tracks to "Unassessed · Needs Orbit".' },
    ],
    confidence:
      'HIGH (confidence.rs): ≥ 7 linked detections, WCS, RMS ≤ 1.0 px, displacement ≥ 12 px, disp/RMS ≥ 25, median SNR ≥ 8, and 0 or ≥ 2 clean stamps. MEDIUM: ≥ 5 detections, WCS, RMS ≤ 1.25 px, disp ≥ 6 px, disp/RMS ≥ 12, median SNR ≥ 6. LOW: ≥ 5 detections failing a MEDIUM cut (e.g. missing WCS). RCTD1 coverage is partial.',
    references: [
      {
        citation: 'Holler, B. J., Milam, S. N., Bauer, J. M., et al. (2018), Solar system science with the Wide-Field Infrared Survey Telescope, JATIS, 4(3), 034003.',
        url: 'https://doi.org/10.1117/1.JATIS.4.3.034003',
        label: 'DOI:10.1117/1.JATIS.4.3.034003',
      },
      {
        citation: 'Alard, C., & Lupton, R. H. (1998), A Method for Optimal Image Subtraction, ApJ, 503, 325.',
        url: 'https://doi.org/10.1086/305984',
        label: 'DOI:10.1086/305984',
      },
      {
        citation: 'Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), Proper Image Subtraction, ApJ, 830, 27.',
        url: 'https://doi.org/10.3847/0004-637X/830/1/27',
        label: 'DOI:10.3847/0004-637X/830/1/27',
      },
      {
        citation: 'Bernstein, G., & Khushalani, B. (2000), Orbit Fitting and Uncertainties for Kuiper Belt Objects, AJ, 120, 3323.',
        url: 'https://doi.org/10.1086/316868',
        label: 'DOI:10.1086/316868',
      },
    ],
  },

  explosion_transient: {
    id: 'explosion_transient',
    icon: '✴',
    title: 'Supernovae & Transients',
    kicker: 'ALGORITHM & QC · EXPLOSION_TRANSIENT',
    docUrl: `${REPO_DOC_BASE}/supernovae-and-transients.md`,
    sourceModules: ['src/transients.rs', 'src/timeseries.rs', 'src/confidence.rs', 'tests/phase3_forced_multivisit_tests.rs'],
    summary:
      'Collects stationary new-source candidates detected in scalar-scaled difference images (RCTD1) and large sustained outbursts (≥ 0.8 mag) on cataloged stars. The code identifies transient candidates without performing supernova subtype classification.',
    steps: [
      'Cluster stationary RCTD1 (≥ 6σ) residuals within 0.75 px reference-coordinate radius (circular RA averaging), requiring ≥ 3 distinct epochs and positional scatter < 0.35 px. Inventory isNewSource copies the blank-sky flag.',
      'Optional forced photometry (--forced-new-sources, default false): measures local advisory r25 aperture flux at registered centroids across historical frames (3σ upper limit = 3 × flux_err), verifying historical ASDF SHA-256 hashes when expected digests exist.',
      'Cross-visit linking (Phase 3C / det-v10): computes a 3σ MAD-clipped interVisitZpRatio and zpRatioErr across matched non-extended catalog stars within 0.25″ (SNR ≥ 40), requiring ≥ 25 surviving calibration stars (otherwise calibrated=false, zpRatio=null, sensitivityValidated=false; all same-filter pairs including 0-match pairs are emitted). Earlier-visit sensitivity uses the 10th-percentile extrapolated 8σ stellar flux limit.',
      'Catalog-star sustained outbursts: estimate_robust_baseline_flux applies a floor guard when amplitude ≥ 0.8 mag, median > 1.8× min, reference anchor is closer logarithmically to min than max, and ≥ 2 floor points sit ≤ 2× min.',
    ],
    vetoes: [
      { code: 'Stamp & scatter gates', desc: 'Cluster checks: inspects 9×9 stamps for dipoles/artifacts and rejects scatter ≥ 0.35 px.' },
      { code: 'Saturated-core mask', desc: 'Extraction check: circular halo mask around optional master-frame saturated components.' },
      { code: 'Digest-verified backfill', desc: 'Input check: verifies historical ASDF SHA-256 when expected digest is present; missing files emit valid: false placeholders.' },
      { code: 'Optional TNS cache', desc: 'Enrichment: checks an optional local TNS CSV within 2.5″ (does not auto-query Gaia/VSX per stationary detection).' },
    ],
    confidence:
      'Stationary HIGH (confidence.rs): ≥ 6 detections, ≥ 3 detector placements, WCS, scatter ≤ 0.20 px, peak SNR ≥ 10, ≥ 2 clean stamps, reference flux ≤ 1.5. MEDIUM: ≥ 4 detections, ≥ 1 clean stamp, WCS, scatter < 0.35 px, peak SNR ≥ 6. LOW: ≥ 1 clean stamp with 3 detections or ≥ 4 failing a MEDIUM cut (0 clean stamps = INSUFFICIENT / MISSING_MORPHOLOGY; < 3 detections with clean stamps = INSUFFICIENT / INSUFFICIENT_CLEAN_EPOCHS). Catalog outburst HIGH: ≥ 16 clean epochs, multi_channel_ok, amplitude ≥ 0.8 mag, no periodic/flare fit.',
    references: [
      {
        citation: 'Hounsell, R., et al. (2018), Simulations of the WFIRST Supernova Survey and Forecasts of Cosmological Constraints, ApJ, 867, 23.',
        url: 'https://doi.org/10.3847/1538-4357/aac08b',
        label: 'DOI:10.3847/1538-4357/aac08b',
      },
      {
        citation: 'Zackay, B., Ofek, E. O., & Gal-Yam, A. (2016), Proper Image Subtraction—Optimal Transient Detection, ApJ, 830, 27.',
        url: 'https://doi.org/10.3847/0004-637X/830/1/27',
        label: 'DOI:10.3847/0004-637X/830/1/27',
      },
      {
        citation: 'Alard, C., & Lupton, R. H. (1998), A Method for Optimal Image Subtraction, ApJ, 503, 325.',
        url: 'https://doi.org/10.1086/305984',
        label: 'DOI:10.1086/305984',
      },
    ],
  },

  stellar_flare: {
    id: 'stellar_flare',
    icon: '✧',
    title: 'Stellar Flares',
    kicker: 'ALGORITHM & QC · STELLAR_FLARE',
    docUrl: `${REPO_DOC_BASE}/stellar-flares.md`,
    sourceModules: ['src/planet.rs', 'src/timeseries.rs', 'src/confidence.rs', 'tests/confidence_tests.rs'],
    summary:
      'A stellar flare is a rapid magnetic eruption on a star, producing a quick brightness jump followed by a slower exponential decay back to baseline.',
    steps: [
      'Anchor the quiet continuum with the Voronoi clock-time visit-weighted baseline on DQ-clean exposures.',
      'Fit positive excursions (≥ 3% peak and fitted amplitude) with a two-sided exponential FRED profile constraining rise time τ_r ≤ 0.45 τ_d (standalone fit runs when no accepted microlensing fit exists).',
      'Require ≥ 2 event points, noise-adjusted Δχ² ≥ 25, leave-one-out SNR ≥ 4, and preference over step, quadratic drift, sinusoidal, two-harmonic, and sawtooth models.',
      'Check explicit per-channel evidence (psfEvidence/diaEvidence: CONFIRMED, CONTRADICTED, UNAVAILABLE, INSUFFICIENT_SAMPLES) with multi_channel_ok = !psf_available || psf_confirmed || dia_confirmed, plus empirical per-magnitude-bin quiet-star uncertainty calibration when ≥ 15 quiet stars occupy a bin.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Emitted veto (reason CHIP_SYSTEMATIC): flags epochs with ≥ 5% upward detector outliers (≥ 2× dips) or ≥ 15% brightening ≥ 2%; vetoes targets when amplitude ≤ 0.15 mag or excursion ≤ 2.5× chip systematic.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Emitted veto (det-v10): rejects positive brightenings correlated with DQ-clean quiet comparison stars (≥ 50% amplitude & ≥ 1.2%, or ≥ 2 co-bright hits) or local co-brightening packets within 250 px (r ≥ 0.65, ≥ 2 shared peak epochs).' },
      { code: 'PSF_MISMATCH', desc: 'Emitted veto (reason PSF_CONTRADICTED): rejects brightening events whose PSF amplitude is < 30% of primary amplitude when enough PSF samples exist.' },
      { code: 'Mover crossing', desc: 'Veto check: rejects brightening-dominated events if a linked RCTD1 mover crosses within 3.5 px at peak epoch.' },
    ],
    confidence:
      'HIGH (confidence.rs): ≥ 16 clean epochs, no hard veto, multi_channel_ok, accepted FRED fit, Δχ² ≥ 50, leave-one-out SNR ≥ 4, and no ambiguity flag. MEDIUM holds incomplete-baseline or lower-SNR candidates; LOW marks 6–15 clean epochs.',
    references: [
      {
        citation: 'Davenport, J. R. A., Hawley, S. L., et al. (2014), Kepler Flares. II. The Temporal Morphology of White-Light Flares on GJ 1243, ApJ, 797, 122.',
        url: 'https://doi.org/10.1088/0004-637X/797/2/122',
        label: 'DOI:10.1088/0004-637X/797/2/122',
      },
      {
        citation: 'Davenport, J. R. A. (2016), The Kepler Catalog of Stellar Flares, ApJ, 829, 23.',
        url: 'https://doi.org/10.3847/0004-637X/829/1/23',
        label: 'DOI:10.3847/0004-637X/829/1/23',
      },
      {
        citation: 'Stetson, P. B. (1987), DAOPHOT: A computer program for crowded-field stellar photometry, PASP, 99, 191.',
        url: 'https://doi.org/10.1086/131977',
        label: 'DOI:10.1086/131977',
      },
    ],
  },

  eclipsing_binary: {
    id: 'eclipsing_binary',
    icon: '◎',
    title: 'Eclipsing Binaries',
    kicker: 'ALGORITHM & QC · ECLIPSING_BINARY (DET-V10)',
    docUrl: `${REPO_DOC_BASE}/eclipsing-binaries.md`,
    sourceModules: ['src/planet.rs', 'src/timeseries.rs', 'src/lookup.rs', 'src/confidence.rs', 'tests/confidence_tests.rs'],
    summary:
      'An eclipsing binary is a pair of stars orbiting nearly edge-on so one star periodically blocks light from the other. In 5.0–5.4 h Bulge and 21.2 h LMC sequences, we separate interior eclipses showing recovery on both flanks from partial one-sided edge drops.',
    steps: [
      'Split exposures into visits on gaps > 0.15 h. With ≥ 4 usable visits, weight clean visit medians by centered trapezoidal clock-time intervals (falling back to a standard clean median otherwise).',
      'Apply the time-reversal-symmetric wide-eclipse continuum guard: if raw amplitude ≥ 0.65 mag, initial baseline < 85% max, bright plateau (≥ 88% max) spans ≥ 2 visits, and interior minimum recovers ≥ 15% of range on both flanks, anchor baseline to the plateau.',
      'Fit a lightweight Gaia DR3-style (Mowlavi+ 2023) geometric model (primary inverted Gaussian with jointly optimized ellipsoidal cosine over 0.25–2.5× span and nested comparison against a distinct secondary Gaussian requiring ≥ 2 dipped points and Δχ² ≥ 16; rejects permanent step jumps; outputs detached_primary, detached_double, or ellipsoidal_binary) on ≥ 6% dips alongside BLS/blended-binary/≥ 6σ dip classification.',
      'Unless periodic BLS succeeds at SNR ≥ 8, test shoulder recovery (≥ 25% of larger shoulder depth and ≥ 3σ on each side); one-sided edge drops receive PARTIAL_ECLIPSE_EDGE.',
    ],
    vetoes: [
      { code: 'PSF_MISMATCH', desc: 'Emitted veto (reason PSF_CONTRADICTED): runs before BLENDED_BINARY so aperture-only dips (< 35% PSF depth) cannot bypass vetting.' },
      { code: 'APERTURE_BLEND', desc: 'Emitted veto: compares r15, r25, and r35 depths on DQ-clean epochs to flag blended neighbor eclipses.' },
      { code: 'EPOCH_SYSTEMATIC', desc: 'Emitted veto (reason CHIP_SYSTEMATIC): rejects synchronized detector drops and resets confidence.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Emitted veto: checks up to 4 quiet nearby stars for correlated dips.' },
      { code: 'SINGLE_EPOCH_OUTLIER', desc: 'Emitted veto: requires ≥ 2 genuinely dipped clean epochs (and leave-one-out multi-epoch support) so single-frame glitches in DATA + DUMO cannot promote as binaries.' },
    ],
    confidence:
      'HIGH (confidence.rs): ≥ 16 clean epochs, no hard vetoes, multi_channel_ok, at least one of {periodic BLS SNR ≥ 8, amplitude ≥ 0.12 mag, BLENDED_BINARY}, and no ambiguity cap. Non-periodic edge drops cap at MEDIUM (PARTIAL_ECLIPSE_EDGE).',
    references: [
      {
        citation: 'Kirk, B., Conroy, K., Prša, A., et al. (2016), Kepler Eclipsing Binary Stars. VII., AJ, 151, 68.',
        url: 'https://doi.org/10.3847/0004-6256/151/3/68',
        label: 'DOI:10.3847/0004-6256/151/3/68',
      },
      {
        citation: 'Prša, A., et al. (2022), TESS Eclipsing Binary Stars. I., ApJS, 258, 16.',
        url: 'https://doi.org/10.3847/1538-4365/ac324a',
        label: 'DOI:10.3847/1538-4365/ac324a',
      },
      {
        citation: 'Mowlavi, N., et al. (2023), Gaia Data Release 3: The first Gaia catalogue of eclipsing binary candidates, A&A, 674, A16.',
        url: 'https://doi.org/10.1051/0004-6361/202245330',
        label: 'DOI:10.1051/0004-6361/202245330',
      },
      {
        citation: 'Bryson, S. T., et al. (2013), Identification of Background False Positives from Kepler Data, PASP, 125, 889.',
        url: 'https://doi.org/10.1086/671767',
        label: 'DOI:10.1086/671767',
      },
    ],
  },

  pulsating_rotating_variable: {
    id: 'pulsating_rotating_variable',
    icon: '•',
    title: 'Pulsating & Rotating Variables',
    kicker: 'ALGORITHM & QC · PULSATING_ROTATING_VARIABLE',
    docUrl: `${REPO_DOC_BASE}/variable-stars.md`,
    sourceModules: ['src/planet.rs', 'src/timeseries.rs', 'src/confidence.rs', 'src/lookup.rs'],
    summary:
      'Collects periodic and smoothly varying stellar candidates (such as pulsating RR Lyrae / δ Scuti or rotating spotted stars) across our 5.0–5.4 h Bulge and 21.2 h LMC commissioning spans. Subtype classification is not yet performed.',
    steps: [
      'Normalize each light curve with the Voronoi clock-time visit-weighted baseline on DQ-clean exposures.',
      'Fit a floating-mean weighted sinusoid across 65 coarse frequencies + two-stage adaptive local refinement (≥ 10 valid points, 0.2% floor), reporting periodUncertaintyHr and spectral windowAliasPower W(f) ∈ [0, 1]. Accept when noise-adjusted Δχ² ≥ 25, semi-amplitude ≥ 0.004, ≥ 0.7 cycles covered, and separated from a step model.',
      'Smoothness fallback: stars without an accepted periodic fit can still enter this group (typically MEDIUM) when von Neumann η < 1.1 and reduced χ² ≥ 2.5.',
      'Persistent positional matches to Gaia DR3 and AAVSO VSX live in discovery_catalog_ids.json (496 archive-wide associations, 0.035″ median on that matched subset); live per-run catalog queries are often skipped.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Emitted veto (reason CHIP_SYSTEMATIC): prevents synchronized detector shifts from promoting.' },
      { code: 'APERTURE_BLEND', desc: 'Emitted veto: flags dip-like aperture discrepancies across r15/r25/r35.' },
      { code: 'PSF_MISMATCH', desc: 'Emitted veto (reason PSF_CONTRADICTED): rejects strong aperture-only dips contradicted by PSF.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Emitted veto: screens dip trends correlated with DQ-clean steady neighbors.' },
    ],
    confidence:
      'HIGH (confidence.rs): ≥ 16 clean epochs, no hard vetoes, multi_channel_ok, accepted periodic fit covering ≥ 1.5 cycles, and Δχ² ≥ 50. MEDIUM uses INCOMPLETE_PERIOD as the general fallback (including smooth von Neumann trends).',
    references: [
      {
        citation: 'VanderPlas, J. T. (2018), Understanding the Lomb–Scargle Periodogram, ApJS, 236, 16.',
        url: 'https://doi.org/10.3847/1538-4365/aab766',
        label: 'DOI:10.3847/1538-4365/aab766',
      },
      {
        citation: 'Gaia Collaboration, Vallenari, A., et al. (2023), Gaia Data Release 3: Summary of the content and survey properties, A&A, 674, A1.',
        url: 'https://doi.org/10.1051/0004-6361/202243940',
        label: 'DOI:10.1051/0004-6361/202243940',
      },
      {
        citation: 'Stetson, P. B. (1987), DAOPHOT: A computer program for crowded-field stellar photometry, PASP, 99, 191.',
        url: 'https://doi.org/10.1086/131977',
        label: 'DOI:10.1086/131977',
      },
    ],
  },

  unexplained_signal: {
    id: 'unexplained_signal',
    icon: '◈',
    title: 'Unexplained Signals',
    kicker: 'ALGORITHM & QC · UNEXPLAINED_SIGNAL',
    docUrl: `${REPO_DOC_BASE}/unexplained-signals.md`,
    sourceModules: ['src/timeseries.rs', 'src/confidence.rs', 'src/share.rs'],
    summary:
      'An unclassified variability candidate requiring human review: a vetted shortlisted star whose variation does not earn a transit, microlensing, flare, eclipsing-binary, or periodic/smooth-variable label.',
    steps: [
      'Screen all catalog stars with ≥ ~75% usable epochs and, in uncapped default mode (top_candidates = 0), run full template competition on every statistically qualifying star and retain all vetted eligible discoveries without an arbitrary per-sector packet cap.',
      'Route vetted candidates that do not match a named class into unexplained_signal as the final fallback (some ambiguous lens/flare ties route into named groups at MEDIUM).',
      'Provide tapered 15×15 Roman F146 cutouts (where retained) and comparison-star curves for manual visual QC.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Emitted veto (reason CHIP_SYSTEMATIC): clears chip-wide systematic checks.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Emitted veto: clears quiet comparison-star correlation checks on dips.' },
      { code: 'APERTURE_BLEND', desc: 'Emitted veto: clears multi-aperture depth consistency checks on dips.' },
      { code: 'PSF_MISMATCH', desc: 'Emitted veto (reason PSF_CONTRADICTED): clears PSF contradiction checks.' },
      { code: 'SINGLE_EPOCH_OUTLIER', desc: 'Emitted veto: requires ≥ 2 deviating clean epochs or a multi-epoch template fit so single-frame cosmic-ray spikes are rejected.' },
    ],
    confidence:
      'HIGH is explicitly disabled (confidence.rs:501). MEDIUM requires ≥ 16 clean epochs, multi_channel_ok, multi-epoch support (clears SINGLE_EPOCH_OUTLIER), and a maximum excursion ≥ 6σ. Otherwise LOW remains possible even with ≥ 16 epochs.',
    references: [
      {
        citation: 'Coughlin, J. L., et al. (2016), Planetary Candidates Observed by Kepler. VII., ApJS, 224, 12.',
        url: 'https://doi.org/10.3847/0067-0049/224/1/12',
        label: 'DOI:10.3847/0067-0049/224/1/12',
      },
      {
        citation: 'Pont, F., Zucker, S., & Queloz, D. (2006), The effect of red noise on planetary transit detection, MNRAS, 373, 231.',
        url: 'https://doi.org/10.1111/j.1365-2966.2006.11012.x',
        label: 'DOI:10.1111/j.1365-2966.2006.11012.x',
      },
      {
        citation: 'Spergel, D., et al. (2015), Wide-Field InfraRed Survey Telescope (WFIRST-AFTA) 2015 Report (mission study report).',
        url: 'https://arxiv.org/abs/1503.03757',
        label: 'arXiv:1503.03757',
      },
    ],
  },
};

export const ALGORITHM_OVERVIEW_DOC_URL = `${REPO_DOC_BASE}/README.md`;
