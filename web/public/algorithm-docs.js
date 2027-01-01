/**
 * Algorithm & Methodology Reference Data (Single Source of Truth for Web UI)
 *
 * Written to ~85% ASD-STE100 (Simplified Technical English):
 * short active sentences, consistent terms, and clear structure for curious
 * amateurs, paired with exact thresholds, vetting codes, source modules, and
 * peer-reviewed DOI citations for professional quality control.
 */

const REPO_DOC_BASE = 'https://github.com/kkollsga/roman-star-analyzer/blob/main/docs/algorithms';

export const ALGORITHM_DOCS = {
  planet_or_lens: {
    id: 'planet_or_lens',
    icon: '✦',
    title: 'Planets & Microlensing',
    kicker: 'ALGORITHM & QC · PLANET_OR_LENS',
    docUrl: `${REPO_DOC_BASE}/planets-and-lenses.md`,
    sourceModules: ['src/timeseries.rs', 'src/lookup.rs', 'tests/confidence_tests.rs'],
    summary:
      'Roman finds distant worlds in two ways. A transiting planet passes in front of its star and causes a shallow, flat-bottomed dip. A foreground star or rogue planet bends background starlight by gravity (microlensing) and causes a smooth, symmetric brightening.',
    steps: [
      'Compute a clock-time Voronoi visit-weighted baseline (estimate_robust_baseline_flux) on DQ-clean exposures so uneven visit spacing does not bias the continuum.',
      'Transit channel: run Box Least Squares (BLS) across trial periods and durations. Require at least 3 DQ-clean in-transit points and a shallow, flat-bottomed dip.',
      'Microlensing channel: fit Paczyński point-source (PSPL) and uniform-disk finite-source (FSPL) curves. Require time symmetry around peak t0 so asymmetric flares stay separated.',
      'Confirm the signal across aperture photometry (r15/r25), 2D empirical PSF photometry, and difference-image flux (DIA).',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Rejects epochs where many bright stars on the same detector dip or spike together.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Rejects trends shared with DQ-clean nearby steady comparison stars.' },
      { code: 'APERTURE_BLEND', desc: 'Flags background eclipsing binaries whose fractional depth grows from r15 to r35.' },
      { code: 'PSF_MISMATCH', desc: 'Rejects aperture dips contradicted by flat PSF and flat DIA fluxes.' },
      { code: 'BENCHMARK_GATE', desc: 'Verified by benchmark-recovery: 83.3% shallow-transit recovery, 100% FSPL recovery, 0 false positives on flares, step jumps, and AR(1) red noise.' },
    ],
    confidence:
      'HIGH requires ≥ 16 clean epochs, zero vetoes, and either repeating transits or a full microlensing rise-and-fall curve. All current preview candidates sit honestly in MEDIUM because a 5-day baseline cannot confirm repeating planetary periods yet.',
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
        citation: 'Penny, M. T., et al. (2019), Predictions of the WFIRST Microlensing Survey. I. Bound Planet Detection Rates, ApJS, 241, 3.',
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
    ],
  },

  solar_system_mover: {
    id: 'solar_system_mover',
    icon: '☄',
    title: 'Asteroids & Solar System Movers',
    kicker: 'ALGORITHM & QC · SOLAR_SYSTEM_MOVER',
    docUrl: `${REPO_DOC_BASE}/asteroids-and-movers.md`,
    sourceModules: ['src/transients.rs', 'src/share.rs', 'tests/phase3_science_tests.rs'],
    summary:
      'Distant stars stay fixed over hours, while Solar System asteroids step steadily across the sky. Subtracting a static reference frame removes fixed stars and reveals moving bodies as clean point-source tracks.',
    steps: [
      'Subtract each accepted Roman exposure from the sector median reference using a 4-basis Alard–Lupton / Bramich kernel and store every ≥ 5σ residual peak with a 9×9 stamp (RCTD1).',
      'Remove repeating detector artifacts (radius ≤ 0.45 px when sky dithers ≥ 0.75 px) and mask saturated-star cores (area ≥ 240 px) and diffraction halos.',
      'Link detections along constant sky-plane velocity vectors (handling RA 0°/360° wrap cleanly) requiring at least 5 distinct epochs (MIN_MOVER_LINK_EPOCHS = 5).',
      'Stitch trajectories that cross gaps between adjacent Roman WFI detectors (for example, F1/WFI10→WFI01 at 0.109″ RMS) and measure trail elongation via second-order stamp moments.',
      'Cross-match against NASA JPL Horizons (observatory code -211 for Roman at L2) and run MPC ADES orbit-readiness checks (unique IDs, valid UTC, finite ICRS ephemeris, ≥ 2 h arc).',
    ],
    vetoes: [
      { code: 'DIPOLE_VETO', desc: 'Rejects positive–negative subtraction dipoles caused by slight bright-star misalignment.' },
      { code: 'SATURATED_HALO', desc: 'Masks saturated cores and wings across all epochs, including intermediate mover positions.' },
      { code: 'RMS_AND_ORDER', desc: 'Rejects random alignments that violate tight linear astrometric RMS or monotonic timestamp order.' },
      { code: 'HONEST_ORBIT_LABEL', desc: 'Apparent sky speed cannot prove an NEO orbit alone. Unmatched tracks stay labeled "Unassessed · Needs Orbit".' },
    ],
    confidence:
      'HIGH requires ≥ 5 clean RCTD1 epochs, high SNR, tight linear astrometric RMS, and clean stamp morphology. MEDIUM marks shorter-arc or lower-SNR tracks that need multi-night linkage before orbit fitting.',
    references: [
      {
        citation: 'Holler, B. J., et al. (2018), Solar system science with the Wide-Field Infrared Survey Telescope, JATIS, 4(3), 034003.',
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
    sourceModules: ['src/transients.rs', 'src/timeseries.rs', 'tests/phase3_science_tests.rs'],
    summary:
      'Supernovae and novae are cosmic explosions where a faint or previously invisible object suddenly brightens and stays bright for days or weeks. Difference imaging detects these sources even on blank sky.',
    steps: [
      'Cluster stationary RCTD1 residuals at fixed sky coordinates (using circular vector averaging across RA wrap) after moving objects and hot pixels are removed.',
      'Require at least 3 distinct accepted epochs (MIN_NEW_SOURCE_EPOCHS = 3) to rule out cosmic rays and tag blank-sky vs extended-host context.',
      'Measure pre-explosion r25 forced photometry across all historical exposures (verifying each historical ASDF SHA-256 hash) to record upper limits and rise curves.',
      'Across multi-visit and multiband (F146/F213) runs, calibrate inter-visit zeropoints from ≥ 25 matched steady stars (SNR ≥ 40). Report null explicitly if calibration stars are absent.',
      'For cataloged stars that brighten > 2× across most visits, apply a matched-aperture sustained-outburst floor guard so the faint pre-eruption state remains the baseline.',
    ],
    vetoes: [
      { code: 'STAMP_INTEGRITY', desc: 'Inspects every supporting 9×9 stamp for dipoles, edge clipping, or negative subtraction rings.' },
      { code: 'SATURATED_MASK', desc: 'Rejects residuals sitting inside saturated-star cores or diffraction spikes.' },
      { code: 'HASH_VERIFIED_BACKFILL', desc: 'Refuses forced photometry if a historical exposure fails SHA-256 digest verification.' },
      { code: 'CATALOG_CROSSMATCH', desc: 'Checks TNS, Gaia DR3, and AAVSO VSX to separate novel transients from known variables.' },
    ],
    confidence:
      'HIGH requires ≥ 5 clean stationary new-source detections (with verified isNewSource = true) or a vetted sustained outburst with ≥ 16 clean epochs. MEDIUM covers genuine 3–4 epoch stationary candidates awaiting follow-up.',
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
    sourceModules: ['src/timeseries.rs', 'tests/confidence_tests.rs'],
    summary:
      'A stellar flare is a sudden magnetic explosion in a star\'s outer atmosphere, especially common on active red dwarfs. It produces a rapid brightness spike followed by a slower exponential fade back to normal.',
    steps: [
      'Anchor the quiet stellar continuum with the clock-time Voronoi visit-weighted baseline.',
      'Fit positive excursions with a Fast-Rise, Exponential-Decay (FRED) template and compare Δχ² against flat, symmetric microlensing, and periodic sinusoidal models.',
      'Require clear rise-vs-decay asymmetry so smooth variables and symmetric lenses route to their proper classes.',
      'Confirm that the brightening agrees across aperture photometry, 2D PSF photometry, and DIA flux on the exact target star.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Unbounded chip-wide spike veto rejects any epoch where unrelated detector stars jump upward together, regardless of amplitude.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Verifies that DQ-clean nearby steady comparison stars stay flat during the flare.' },
      { code: 'PSF_MISMATCH', desc: 'Rejects cosmic rays or edge hot pixels that boost aperture flux without matching PSF/DIA.' },
      { code: 'PERIODIC_VETO', desc: 'Routes smoothly repeating oscillations to Variable Stars instead of Flares.' },
    ],
    confidence:
      'HIGH requires ≥ 16 clean epochs, multi-channel confirmation (aperture + PSF + DIA), and zero systematic or comparison-star vetoes. MEDIUM holds weaker or single-point-dominated spikes awaiting follow-up.',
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
    kicker: 'ALGORITHM & QC · ECLIPSING_BINARY (DET-V9)',
    docUrl: `${REPO_DOC_BASE}/eclipsing-binaries.md`,
    sourceModules: ['src/timeseries.rs', 'src/lookup.rs', 'tests/confidence_tests.rs'],
    summary:
      'An eclipsing binary is a pair of stars orbiting nearly edge-on to Earth. Whenever one star passes in front of its partner, their combined light drops sharply (often 10–65%) and recovers afterward.',
    steps: [
      'Group exposures into visits using timestamp gaps (VISIT_GAP_HOURS = 0.15 h) and weight each visit by its Voronoi clock-time interval so dense early visits do not bias the baseline.',
      'Apply the time-reversal-symmetric wide-eclipse continuum guard: if a deep interior minimum recovers ≥ 15% on both flanks with a bright plateau (≥ 88% max), anchor the baseline to the out-of-eclipse continuum.',
      'Classify deep, V-shaped, or multi-point dips confirmed across aperture, PSF, and DIA photometry as eclipsing binaries (never leaking deep 2-point eclipses into planet_or_lens).',
      'Check eclipse completeness (Kepler/TESS/Gaia standard): separate full eclipses showing both ingress and egress from one-sided edge drops (PARTIAL_ECLIPSE_EDGE).',
    ],
    vetoes: [
      { code: 'PSF_MISMATCH', desc: 'Blocks aperture-only dips contradicted by flat PSF and flat DIA fluxes (even when flagged BLENDED_BINARY).' },
      { code: 'APERTURE_BLEND', desc: 'Compares r15, r25, and r35 depths on DQ-clean epochs to flag blended neighbor contamination.' },
      { code: 'EPOCH_SYSTEMATIC', desc: 'Rejects synchronized detector-wide drops and resets confidence cleanly.' },
      { code: 'STAMP_QC', desc: 'Retains real 15×15 Roman F146 pixel cutouts across all epochs for visual confirmation.' },
    ],
    confidence:
      'HIGH requires ≥ 16 clean epochs, zero vetoes, and a complete eclipse bracketed by continuum on both sides. Partial one-sided drops at the start or end of the window are capped at MEDIUM (PARTIAL_ECLIPSE_EDGE).',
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
    sourceModules: ['src/timeseries.rs', 'src/lookup.rs'],
    summary:
      'Pulsating stars (RR Lyrae, δ Scuti, Cepheids) physically expand and contract, while rotating spotted stars spin dark starspots across their face. Both create smooth, rhythmic brightness waves.',
    steps: [
      'Normalize each light curve with the clock-time Voronoi visit-weighted baseline so uneven sampling does not distort the mean level.',
      'Fit uneven-cadence sinusoidal models across trial frequencies (Lomb–Scargle style harmonic least squares) and compare Δχ² against flat, box-dip, and flare templates.',
      'Use continuous two-sided wave duty cycles to separate smooth variables from localized dips (eclipses/transits) and sharp one-sided spikes (flares).',
      'Cross-match astrometrically (0.035″ median accuracy) against AAVSO VSX and ESA Gaia DR3, preserving known_system_redetected designations.',
    ],
    vetoes: [
      { code: 'COMPARISON_CORRELATED', desc: 'Removes slow instrumental drift shared with DQ-clean steady neighbors.' },
      { code: 'APERTURE_BLEND', desc: 'Checks that fractional variability stays consistent across r15, r25, and 2D PSF photometry.' },
      { code: 'EPOCH_SYSTEMATIC', desc: 'Vetoed chip-wide jumps cannot masquerade as cyclic variability.' },
    ],
    confidence:
      'HIGH requires ≥ 16 clean epochs, strong multi-channel wave SNR, and clean vetting. MEDIUM marks smooth variability whose period exceeds the ~5-day preview baseline (incomplete phase cycle).',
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
    sourceModules: ['src/timeseries.rs', 'src/share.rs'],
    summary:
      'Some real stars vary clearly and pass every instrumental quality check, yet do not cleanly match a transit, lens, flare, binary, or pulsation template. We keep them honestly in Unexplained Signals for review.',
    steps: [
      'Confirm statistically significant multi-epoch flux variation well above local photometric and comparison-star scatter.',
      'Run full template competition across BLS transits, Paczyński/FSPL microlensing, FRED flares, eclipsing binaries, and periodic variables.',
      'Route vetted signals with no clear physical template winner — such as irregular dippers, asymmetric brightenings, or complex outbursts — into unexplained_signal.',
    ],
    vetoes: [
      { code: 'EPOCH_SYSTEMATIC', desc: 'Must clear the exact same chip-wide systematic veto as named classes.' },
      { code: 'COMPARISON_CORRELATED', desc: 'Must stay uncorrelated with DQ-clean steady comparison stars.' },
      { code: 'APERTURE_BLEND & PSF_MISMATCH', desc: 'Must show consistent flux behavior across apertures, PSF, and DIA.' },
      { code: 'STAMP_INSPECTION', desc: 'Includes 15×15 Roman F146 stamps across all epochs for human visual QC.' },
    ],
    confidence:
      'By design, unexplained_signal entries are never promoted to HIGH. Deep (≥ 16-epoch) anomalies sit in MEDIUM until longer Roman baselines or follow-up spectra establish a physical classification.',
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
        citation: 'Spergel, D., et al. (2015), Wide-Field InfraRed Survey Telescope (WFIRST-AFTA) 2015 Report.',
        url: 'https://arxiv.org/abs/1503.03757',
        label: 'arXiv:1503.03757',
      },
    ],
  },
};

export const ALGORITHM_OVERVIEW_DOC_URL = `${REPO_DOC_BASE}/README.md`;
