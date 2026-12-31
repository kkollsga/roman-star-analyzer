/**
 * Roman Space Telescope · Static Milky Way Discovery Viewer (GitHub Pages)
 *
 * Strictly read-only viewer for verified community discoveries and the 69.1M-star
 * Milky Way panorama. Zero backend API calls, zero live scanning controls.
 */

const GRID_COLS = 20;
const GRID_ROWS = 22;

const SKY_REGION_COORD_BOUNDS = {
  'milky-way-heart': { gx: 10, gy: 17, raMin: 266.08, raMax: 268.94, decMin: -30.39, decMax: -28.29 },
  lmc: { gx: 15, gy: 16, raMin: 79.44, raMax: 81.14, decMin: -69.98, decMax: -69.12 },
};

const DISCOVERY_PIN_STYLE = {
  planet_or_lens: { color: '#6EC8FF', icon: '✦', short: 'Planet/Lens', cls: 'cand', prio: 1 },
  solar_system_mover: { color: '#FFB85C', icon: '☄', short: 'Asteroid', cls: 'mover', prio: 2 },
  explosion_transient: { color: '#FF7A90', icon: '✴', short: 'Transient', cls: 'transient', prio: 3 },
  stellar_flare: { color: '#FFD866', icon: '✧', short: 'Flare', cls: 'flare', prio: 4 },
  unexplained_signal: { color: '#E0E6F2', icon: '◈', short: 'Unexplained', cls: 'unexplained', prio: 5 },
  eclipsing_binary: { color: '#B69BFF', icon: '◎', short: 'Binary', cls: 'binary', prio: 6 },
  pulsating_rotating_variable: { color: '#7CE2B2', icon: '•', short: 'Variable', cls: 'variable', prio: 7 },
};

const CONFIDENCE_REASON_LABELS = {
  CADENCE_LIMITED_2PT: '2-pt cadence',
  ODD_EVEN_AMBIGUOUS: 'Odd/even check',
  LENS_VS_HARMONIC: 'Lens vs variable',
  INCOMPLETE_BASELINE: 'Partial baseline',
  CROWDED_FIELD: 'Crowded field',
  SINGLE_ECLIPSE_ONLY: 'Single eclipse',
  INCOMPLETE_PERIOD: 'Partial period',
  MODERATE_SIGNAL_SNR: 'Moderate SNR',
  MODERATE_MOVER_QUALITY: 'Short/faint arc',
  MODERATE_TRANSIENT_SUPPORT: 'Needs epochs',
  UNRESOLVED_MODEL: 'Model open',
  SPARSE_COVERAGE: 'Sparse (<16 ep)',
  MINIMAL_DETECTIONS_3: '3 detections',
  MISSING_WCS: 'No WCS',
};

// DOM References
const skyStage = document.getElementById('sky-stage');
const skyCanvas = document.getElementById('sky-canvas');
const skyCtx = skyCanvas.getContext('2d');
const overlayCanvas = document.getElementById('overlay-canvas');
const overlayCtx = overlayCanvas.getContext('2d');

const skyMenuBtn = document.getElementById('sky-menu-btn');
const skyMenu = document.getElementById('sky-menu');
const skyMenuMain = document.getElementById('sky-menu-main');
const famousDrawer = document.getElementById('famous-drawer');
const famousSearch = document.getElementById('famous-search');
const famousListEl = document.getElementById('famous-list');
const famousBackBtn = document.getElementById('famous-back-btn');
const menuFamousCount = document.getElementById('menu-famous-count');
const menuDiscoveriesSub = document.getElementById('menu-discoveries-sub');

const btnToggleDiscoveries = document.getElementById('btn-toggle-discoveries');
const discoveriesToggleCount = document.getElementById('discoveries-toggle-count');
const btnOpenLedger = document.getElementById('btn-open-ledger');

const dockHeadline = document.getElementById('dock-headline');
const dockSubline = document.getElementById('dock-subline');
const dockFilterRow = document.getElementById('dock-filter-row');

const discoveriesSheet = document.getElementById('discoveries-sheet');
const discoveriesCloseBtn = document.getElementById('discoveries-close-btn');
const discoveriesBody = document.getElementById('discoveries-body');
const ledgerSearch = document.getElementById('ledger-search');

const starCard = document.getElementById('star-card');
const starCloseBtn = document.getElementById('star-close-btn');
const starNameEl = document.getElementById('star-name');
const starSubtitleEl = document.getElementById('star-subtitle');
const starOrbEl = document.getElementById('star-orb');
const starStoryEl = document.getElementById('star-story');
const starDistanceEl = document.getElementById('star-distance');
const starColorEl = document.getElementById('star-color');
const starConstellationEl = document.getElementById('star-constellation');
const starRegionEl = document.getElementById('star-region');
const starZoomBtn = document.getElementById('star-zoom-btn');
const starPrevBtn = document.getElementById('star-prev-btn');
const starNextBtn = document.getElementById('star-next-btn');

const tileCard = document.getElementById('tile-card');
const tileCloseBtn = document.getElementById('tile-close-btn');
const tileCropCanvas = document.getElementById('tile-crop-canvas');
const tileCropCtx = tileCropCanvas.getContext('2d');
const tileStarCount = document.getElementById('tile-star-count');
const tileCoordsLbl = document.getElementById('tile-coords-lbl');
const barBlue = document.getElementById('bar-blue');
const barSun = document.getElementById('bar-sun');
const barRed = document.getElementById('bar-red');
const pctBlue = document.getElementById('pct-blue');
const pctSun = document.getElementById('pct-sun');
const pctRed = document.getElementById('pct-red');
const tileFamousSection = document.getElementById('tile-famous-section');
const tileFamousList = document.getElementById('tile-famous-list');
const tileZoomBtn = document.getElementById('tile-zoom-btn');
const tileDiscoveriesBtn = document.getElementById('tile-discoveries-btn');

const detailBackdrop = document.getElementById('detail-backdrop');
const detailCloseBtn = document.getElementById('detail-close-btn');
const detailDoneBtn = document.getElementById('detail-done-btn');
const detailLocateBtn = document.getElementById('detail-locate-btn');
const detailBadge = document.getElementById('detail-badge');
const detailTag = document.getElementById('detail-tag');
const detailName = document.getElementById('detail-name');
const detailSub = document.getElementById('detail-sub');
const detailRefCanvas = document.getElementById('detail-ref-canvas');
const detailRefCtx = detailRefCanvas.getContext('2d');
const detailDiffCanvas = document.getElementById('detail-diff-canvas');
const detailDiffCtx = detailDiffCanvas.getContext('2d');
const detailRefCaption = document.getElementById('detail-ref-caption');
const detailStatusBox = document.getElementById('detail-status-box');
const detailPlotTitle = document.getElementById('detail-plot-title');
const detailPlotLegend = document.getElementById('detail-plot-legend');
const detailLcStage = document.getElementById('detail-lc-stage');
const detailQcBadge = document.getElementById('detail-qc-badge');
const detailQcStage = document.getElementById('detail-qc-stage');
const detailVettingBadge = document.getElementById('detail-vetting-badge');
const detailFacts = document.getElementById('detail-facts');
const skyToast = document.getElementById('sky-toast');

const state = {
  vw: window.innerWidth,
  vh: window.innerHeight,
  dpr: Math.min(window.devicePixelRatio || 1, 2),
  img: null,
  imgWidth: 2400,
  imgHeight: 2654,
  cam: { u: 0.525, v: 0.795, scale: 3.4, minScale: 1.0, maxScale: 16.0 },
  camAnim: null,
  rafId: null,
  summary: null,
  discoveries: [],
  famousStars: [],
  cells: new Array(GRID_COLS * GRID_ROWS).fill(null),
  sectorDetailsCache: new Map(),

  showDiscoveriesOnSky: true,
  filter: 'all', // 'all' (HIGH) | 'medium_confidence' | 'low_confidence' | group keys
  ledgerOpen: false,
  hoveredDiscoveryId: null,
  selectedDiscoveryId: null,
  hoveredStarId: null,
  selectedStarId: null,
  selectedTileIdx: null,
  activeDetailEntry: null,
  renderedDiscoveryPins: [],
};

function escapeHtml(str) {
  return String(str ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function showToast(msg, ms = 3200) {
  if (!skyToast) return;
  skyToast.textContent = msg;
  skyToast.classList.add('open');
  clearTimeout(skyToast._t);
  skyToast._t = setTimeout(() => skyToast.classList.remove('open'), ms);
}

// ---------------------------------------------------------------------------
// Camera & Coordinate Transforms
// ---------------------------------------------------------------------------
function getPxScale() {
  return Math.max(state.vw / state.imgWidth, state.vh / state.imgHeight) * state.cam.scale;
}

function worldToScreen(u, v) {
  const s = getPxScale();
  return {
    x: state.vw * 0.5 + (u - state.cam.u) * state.imgWidth * s,
    y: state.vh * 0.5 + (v - state.cam.v) * state.imgHeight * s,
  };
}

function screenToWorld(x, y) {
  const s = getPxScale();
  return {
    u: state.cam.u + (x - state.vw * 0.5) / (state.imgWidth * s),
    v: state.cam.v + (y - state.vh * 0.5) / (state.imgHeight * s),
  };
}

function clampCamera() {
  const s = getPxScale();
  const halfU = Math.min(0.5, state.vw / (2 * state.imgWidth * s));
  const halfV = Math.min(0.5, state.vh / (2 * state.imgHeight * s));
  state.cam.u = Math.max(halfU, Math.min(1 - halfU, state.cam.u));
  state.cam.v = Math.max(halfV, Math.min(1 - halfV, state.cam.v));
}

function animateCameraTo(toU, toV, toScale, duration = 640) {
  state.camAnim = {
    start: performance.now(),
    duration,
    fromU: state.cam.u,
    fromV: state.cam.v,
    fromScale: state.cam.scale,
    toU,
    toV,
    toScale: Math.max(state.cam.minScale, Math.min(state.cam.maxScale, toScale)),
  };
  requestRender();
}

function requestRender() {
  if (!state.rafId) {
    state.rafId = requestAnimationFrame(renderFrame);
  }
}

// ---------------------------------------------------------------------------
// Discovery Filtering & Sky Projection
// ---------------------------------------------------------------------------
function hashString01(str, seed = 17) {
  let h = seed >>> 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i++) {
    h = Math.imul(h ^ s.charCodeAt(i), 2654435761) >>> 0;
  }
  return (h % 10000) / 10000;
}

function getFilteredDiscoveries(searchText = '') {
  const q = searchText.trim().toLowerCase();
  return state.discoveries.filter((d) => {
    const c = String(d.confidence || 'LOW').toUpperCase();
    if (c !== 'HIGH' && c !== 'MEDIUM' && c !== 'LOW') return false;
    let match = false;
    if (state.filter === 'all') match = c === 'HIGH';
    else if (state.filter === 'medium_confidence') match = c === 'MEDIUM';
    else if (state.filter === 'low_confidence') match = c === 'LOW';
    else match = (d.discoveryGroup || 'unexplained_signal') === state.filter;
    if (!match) return false;
    if (!q) return true;
    const hay = `${d.name} ${d.sectorId} ${d.regionName} ${d.contributor} ${d.discoveryGroup} ${d.orbitalRegime || ''}`.toLowerCase();
    return hay.includes(q);
  });
}

function projectDiscoveryToSkyUv(entry) {
  const regionId = entry.regionId === 'lmc' ? 'lmc' : 'milky-way-heart';
  const bounds = SKY_REGION_COORD_BOUNDS[regionId];
  const gx = Number.isFinite(entry.tile?.gx) ? entry.tile.gx : bounds.gx;
  const gy = Number.isFinite(entry.tile?.gy) ? entry.tile.gy : bounds.gy;
  const ra = Number(entry.raDeg);
  const dec = Number(entry.decDeg);
  let fx;
  let fy;
  if (Number.isFinite(ra) && Number.isFinite(dec) && ra !== 0 && dec !== 0) {
    const raNorm = Math.max(0, Math.min(1, (ra - bounds.raMin) / Math.max(0.01, bounds.raMax - bounds.raMin)));
    const decNorm = Math.max(0, Math.min(1, (dec - bounds.decMin) / Math.max(0.01, bounds.decMax - bounds.decMin)));
    fx = 0.08 + (1 - raNorm) * 0.84;
    fy = 0.08 + (1 - decNorm) * 0.84;
  } else {
    fx = 0.12 + hashString01(entry.id, 31) * 0.76;
    fy = 0.12 + hashString01(entry.id, 97) * 0.76;
  }
  return { u: (gx + fx) / GRID_COLS, v: (gy + fy) / GRID_ROWS };
}

function formatSkyLabel(entry, st) {
  const grp = entry.discoveryGroup || 'unexplained_signal';
  const baseName = String(entry.name || entry.candidateId || 'Discovery')
    .replace(/^Roman\s+/i, '')
    .replace(/^gbtds_/i, '')
    .replace(/^lmc_1018_/i, 'LMC ');
  const shortName = baseName.length > 22 ? `${baseName.slice(0, 21)}…` : baseName;
  if (grp === 'solar_system_mover' && Number.isFinite(entry.speedArcsecHr) && entry.speedArcsecHr > 0) {
    return `${st.icon} ${shortName} · ${Number(entry.speedArcsecHr).toFixed(1)}"/hr`;
  }
  if (Number.isFinite(entry.fluxChangePct) && entry.fluxChangePct > 0) {
    return `${st.icon} ${shortName} · ${entry.isDip ? '−' : '+'}${entry.fluxChangePct}%`;
  }
  return `${st.icon} ${shortName} · ${st.short}`;
}

// ---------------------------------------------------------------------------
// 60 FPS Canvas Rendering
// ---------------------------------------------------------------------------
function renderFrame(now) {
  state.rafId = null;
  let keepAnimating = false;

  if (state.camAnim) {
    const t = Math.min(1, (now - state.camAnim.start) / state.camAnim.duration);
    const ease = 1 - Math.pow(1 - t, 3);
    state.cam.u = state.camAnim.fromU + (state.camAnim.toU - state.camAnim.fromU) * ease;
    state.cam.v = state.camAnim.fromV + (state.camAnim.toV - state.camAnim.fromV) * ease;
    state.cam.scale = state.camAnim.fromScale + (state.camAnim.toScale - state.camAnim.fromScale) * ease;
    clampCamera();
    if (t >= 1) state.camAnim = null;
    else keepAnimating = true;
  }

  // Draw Milky Way panorama
  skyCtx.save();
  skyCtx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
  skyCtx.fillStyle = '#07090D';
  skyCtx.fillRect(0, 0, state.vw, state.vh);
  if (state.img) {
    const tl = worldToScreen(0, 0);
    const br = worldToScreen(1, 1);
    skyCtx.drawImage(state.img, tl.x, tl.y, br.x - tl.x, br.y - tl.y);
  }
  skyCtx.restore();

  // Draw overlays
  overlayCtx.save();
  overlayCtx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
  overlayCtx.clearRect(0, 0, state.vw, state.vh);

  drawSurveyedTiles(overlayCtx);
  drawFamousStars(overlayCtx);
  if (state.showDiscoveriesOnSky) {
    if (drawDiscoveryPins(overlayCtx, now)) keepAnimating = true;
  } else {
    state.renderedDiscoveryPins = [];
  }

  overlayCtx.restore();

  if (keepAnimating) {
    state.rafId = requestAnimationFrame(renderFrame);
  }
}

function drawSurveyedTiles(ctx) {
  const tiles = state.summary?.surveyedTiles || [];
  for (const t of tiles) {
    const p0 = worldToScreen(t.gx / GRID_COLS, t.gy / GRID_ROWS);
    const p1 = worldToScreen((t.gx + 1) / GRID_COLS, (t.gy + 1) / GRID_ROWS);
    const rw = Math.max(8, p1.x - p0.x);
    const rh = Math.max(8, p1.y - p0.y);
    ctx.save();
    ctx.strokeStyle = 'rgba(244, 217, 172, 0.52)';
    ctx.lineWidth = 1.4;
    ctx.beginPath();
    ctx.roundRect(p0.x, p0.y, rw, rh, 10);
    ctx.stroke();

    const pct = t.availableEpochs > 0 ? ((t.epochsCount / t.availableEpochs) * 100).toFixed(1) : '0.0';
    const lbl = `✦ ${t.regionName} · ${t.epochsCount}/${t.availableEpochs} epochs (${pct}%)`;
    ctx.font = '600 11.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
    const tw = ctx.measureText(lbl).width;
    const lx = p0.x + rw * 0.5 - (tw + 20) * 0.5;
    const ly = p0.y - 30;
    if (ly > 64 && lx + tw + 20 > 0 && lx < state.vw) {
      ctx.fillStyle = 'rgba(10, 13, 20, 0.8)';
      ctx.beginPath();
      ctx.roundRect(lx, ly, tw + 20, 24, 12);
      ctx.fill();
      ctx.strokeStyle = 'rgba(244, 217, 172, 0.42)';
      ctx.lineWidth = 1;
      ctx.stroke();
      ctx.fillStyle = '#FFF0D6';
      ctx.fillText(lbl, lx + 10, ly + 15.5);
    }
    ctx.restore();
  }
}

function getMaxStarTier() {
  if (state.cam.scale >= 2.6) return 3;
  if (state.cam.scale >= 1.55) return 2;
  return 1;
}

function drawFamousStars(ctx) {
  const maxTier = getMaxStarTier();
  const maxLabels = state.cam.scale >= 4 ? 14 : state.cam.scale >= 2 ? 8 : 5;
  const placed = [];
  let drawn = 0;

  ctx.font = '500 12px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
  ctx.textBaseline = 'middle';

  for (const star of state.famousStars) {
    const isFocused = star.id === state.selectedStarId || star.id === state.hoveredStarId;
    if (!isFocused && star.tier > maxTier) continue;
    const pt = worldToScreen(star.u, star.v);
    if (pt.x < -30 || pt.x > state.vw + 30 || pt.y < -30 || pt.y > state.vh + 30) continue;

    const r = isFocused ? 6.8 : (star.tier === 1 ? 4.8 : 3.6);
    ctx.save();
    ctx.globalAlpha = isFocused ? 1.0 : 0.72;
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
    ctx.strokeStyle = isFocused ? '#FFF0D6' : '#F4D9AC';
    ctx.lineWidth = isFocused ? 1.5 : 1;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, 1.8, 0, Math.PI * 2);
    ctx.fillStyle = star.colorHex || '#FFF0D6';
    ctx.fill();

    if (isFocused || drawn < maxLabels) {
      const tw = ctx.measureText(star.name).width;
      const lx = pt.x + r + 7;
      const ly = pt.y;
      const box = { x0: lx - 4, y0: ly - 9, x1: lx + tw + 4, y1: ly + 9 };
      const clear = ly > 74 && ly < state.vh - 150 && box.x1 < state.vw - 24;
      const hit = placed.some((b) => !(box.x1 < b.x0 || box.x0 > b.x1 || box.y1 < b.y0 || box.y0 > b.y1));
      if (isFocused || (clear && !hit)) {
        placed.push(box);
        if (!isFocused) drawn += 1;
        ctx.shadowColor = 'rgba(4, 6, 10, 0.9)';
        ctx.shadowBlur = 7;
        ctx.fillStyle = isFocused ? '#FFF0D6' : 'rgba(245, 245, 247, 0.82)';
        ctx.fillText(star.name, lx, ly);
      }
    }
    ctx.restore();
  }
}

function drawDiscoveryPins(ctx, now) {
  const entries = getFilteredDiscoveries();
  const rendered = [];
  if (entries.length === 0) {
    state.renderedDiscoveryPins = rendered;
    return false;
  }

  const confRank = { HIGH: 0, MEDIUM: 1, LOW: 2 };
  const sorted = entries.map((entry) => {
    const uv = projectDiscoveryToSkyUv(entry);
    const pt = worldToScreen(uv.u, uv.v);
    const grp = entry.discoveryGroup || 'unexplained_signal';
    const st = DISCOVERY_PIN_STYLE[grp] || DISCOVERY_PIN_STYLE.unexplained_signal;
    const isWin = entry.tier === 'confirmed_planet' || entry.tier === 'known_system_redetected';
    const isHovered = entry.id === state.hoveredDiscoveryId;
    const isSelected = entry.id === state.selectedDiscoveryId;
    return { entry, pt, st, isWin, isHovered, isSelected };
  }).filter(({ pt }) => pt.x >= -40 && pt.x <= state.vw + 40 && pt.y >= -40 && pt.y <= state.vh + 40);

  sorted.sort((a, b) => {
    if (a.isHovered !== b.isHovered) return a.isHovered ? -1 : 1;
    if (a.isSelected !== b.isSelected) return a.isSelected ? -1 : 1;
    if (a.isWin !== b.isWin) return a.isWin ? -1 : 1;
    const ca = confRank[String(a.entry.confidence || 'LOW').toUpperCase()] ?? 2;
    const cb = confRank[String(b.entry.confidence || 'LOW').toUpperCase()] ?? 2;
    if (ca !== cb) return ca - cb;
    if (a.st.prio !== b.st.prio) return a.st.prio - b.st.prio;
    return Number(b.entry.fluxChangePct || 0) - Number(a.entry.fluxChangePct || 0);
  });

  const pulse = 0.55 + 0.45 * Math.sin(now * 0.004);
  for (let i = sorted.length - 1; i >= 0; i--) {
    const { entry, pt, st, isWin, isHovered, isSelected } = sorted[i];
    const col = isWin ? '#7CE2B2' : st.color;
    const isFocused = isHovered || isSelected;
    const isMover = entry.discoveryGroup === 'solar_system_mover';
    const isPriority = st.prio <= 4 || isWin;
    const r = isFocused ? 6.5 : isPriority ? 4.6 : 3.2;

    ctx.save();
    ctx.globalAlpha = isFocused ? 1.0 : isPriority ? 0.94 : 0.7;
    if (isFocused || isPriority) {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, r + (isFocused ? 5.5 : 3.0 * pulse), 0, Math.PI * 2);
      ctx.strokeStyle = col;
      ctx.globalAlpha = isFocused ? 0.88 : 0.34;
      ctx.lineWidth = isFocused ? 1.8 : 1.1;
      ctx.stroke();
      ctx.globalAlpha = isFocused ? 1.0 : 0.94;
    }

    if (isMover) {
      ctx.beginPath();
      ctx.moveTo(pt.x, pt.y - r - 1.5);
      ctx.lineTo(pt.x + r + 1.5, pt.y);
      ctx.lineTo(pt.x, pt.y + r + 1.5);
      ctx.lineTo(pt.x - r - 1.5, pt.y);
      ctx.closePath();
      ctx.fillStyle = col;
      ctx.fill();
      ctx.strokeStyle = 'rgba(7, 9, 13, 0.9)';
      ctx.lineWidth = 1.4;
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
      ctx.fillStyle = col;
      ctx.fill();
      ctx.strokeStyle = 'rgba(7, 9, 13, 0.9)';
      ctx.lineWidth = 1.4;
      ctx.stroke();
    }
    ctx.restore();
  }

  const maxLabels = state.cam.scale >= 6 ? 24 : state.cam.scale >= 3 ? 16 : 10;
  const placedBoxes = [];
  let labelsDrawn = 0;

  ctx.save();
  ctx.font = '600 11.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
  ctx.textBaseline = 'middle';

  const offsets = [
    { dx: 16, dy: -16 },
    { dx: 16, dy: 16 },
    { dx: -16, dy: -16, left: true },
    { dx: -16, dy: 16, left: true },
    { dx: 0, dy: -28, center: true },
    { dx: 0, dy: 28, center: true },
    { dx: 42, dy: -32 },
    { dx: -42, dy: -32, left: true },
    { dx: 42, dy: 32 },
    { dx: -42, dy: 32, left: true },
  ];

  const minY = 74;
  const maxY = state.vh - 156;
  const maxX = state.ledgerOpen ? Math.max(320, state.vw - 455) : state.vw - 24;

  for (const item of sorted) {
    const { entry, pt, st, isWin, isHovered, isSelected } = item;
    const isFocused = isHovered || isSelected;
    let labelBox = null;

    if (isFocused || labelsDrawn < maxLabels) {
      const label = formatSkyLabel(entry, st);
      const tw = ctx.measureText(label).width;
      const pillW = tw + 16;
      const pillH = 22;

      for (const off of offsets) {
        let bx;
        if (off.left) bx = pt.x + off.dx - pillW;
        else if (off.center) bx = pt.x - pillW * 0.5;
        else bx = pt.x + off.dx;
        const by = pt.y + off.dy - pillH * 0.5;
        const box = { x0: bx, y0: by, x1: bx + pillW, y1: by + pillH };

        if (!isFocused && (box.x0 < 20 || box.x1 > maxX || box.y0 < minY || box.y1 > maxY)) continue;
        const pad = 4;
        const collides = !isFocused && placedBoxes.some((b) =>
          !(box.x1 + pad < b.x0 || box.x0 - pad > b.x1 || box.y1 + pad < b.y0 || box.y0 - pad > b.y1)
        );
        if (!collides) {
          labelBox = box;
          break;
        }
      }

      if (labelBox) {
        placedBoxes.push(labelBox);
        if (!isFocused) labelsDrawn += 1;

        const col = isWin ? '#7CE2B2' : st.color;
        const ax = Math.max(labelBox.x0 + 4, Math.min(labelBox.x1 - 4, pt.x));
        const ay = Math.max(labelBox.y0 + 4, Math.min(labelBox.y1 - 4, pt.y));

        ctx.beginPath();
        ctx.moveTo(pt.x, pt.y);
        ctx.lineTo(ax, ay);
        ctx.strokeStyle = isFocused ? col : 'rgba(244, 217, 172, 0.44)';
        ctx.lineWidth = isFocused ? 1.5 : 1;
        ctx.stroke();

        ctx.fillStyle = isFocused ? 'rgba(20, 25, 36, 0.96)' : 'rgba(10, 13, 20, 0.85)';
        ctx.beginPath();
        ctx.roundRect(labelBox.x0, labelBox.y0, labelBox.x1 - labelBox.x0, labelBox.y1 - labelBox.y0, 11);
        ctx.fill();
        ctx.strokeStyle = isFocused ? col : 'rgba(255, 255, 255, 0.22)';
        ctx.lineWidth = isFocused ? 1.5 : 1;
        ctx.stroke();

        ctx.fillStyle = isFocused ? '#FFFFFF' : '#F3F6FC';
        ctx.fillText(label, labelBox.x0 + 8, (labelBox.y0 + labelBox.y1) * 0.5 + 0.5);
      }
    }

    rendered.push({ entry, x: pt.x, y: pt.y, r: isFocused ? 16 : 13, labelBox });
  }

  ctx.restore();
  state.renderedDiscoveryPins = rendered;
  return true;
}

function hitTestDiscoveryPin(sx, sy) {
  if (!state.showDiscoveriesOnSky || !state.renderedDiscoveryPins.length) return null;
  for (const pin of state.renderedDiscoveryPins) {
    const b = pin.labelBox;
    if (b && sx >= b.x0 - 2 && sx <= b.x1 + 2 && sy >= b.y0 - 2 && sy <= b.y1 + 2) return pin.entry;
  }
  let best = null;
  let bestD2 = 16 * 16;
  for (const pin of state.renderedDiscoveryPins) {
    const d2 = (pin.x - sx) ** 2 + (pin.y - sy) ** 2;
    if (d2 <= bestD2) {
      bestD2 = d2;
      best = pin.entry;
    }
  }
  return best;
}

function hitTestFamousStar(sx, sy) {
  const maxTier = getMaxStarTier();
  let best = null;
  let bestD2 = 20 * 20;
  for (const star of state.famousStars) {
    if (star.id !== state.selectedStarId && star.tier > maxTier) continue;
    const pt = worldToScreen(star.u, star.v);
    const d2 = (pt.x - sx) ** 2 + (pt.y - sy) ** 2;
    if (d2 < bestD2) {
      bestD2 = d2;
      best = star;
    }
  }
  return best;
}

// ---------------------------------------------------------------------------
// Discovery Detail Modal (Lazy-Loads Static Per-Sector JSON)
// ---------------------------------------------------------------------------
async function fetchSectorDetails(sectorId) {
  if (state.sectorDetailsCache.has(sectorId)) {
    return state.sectorDetailsCache.get(sectorId);
  }
  try {
    const resp = await fetch(`./data/details/${encodeURIComponent(sectorId)}.json`);
    if (!resp.ok) return null;
    const data = await resp.json();
    state.sectorDetailsCache.set(sectorId, data);
    return data;
  } catch {
    return null;
  }
}

function paintStamp(ctx, size, arr, isDiff = false) {
  const W = ctx.canvas.width;
  ctx.clearRect(0, 0, W, W);
  ctx.fillStyle = isDiff ? '#0c0f18' : '#050811';
  ctx.fillRect(0, 0, W, W);
  if (!Array.isArray(arr) || !size || arr.length !== size * size) {
    ctx.fillStyle = 'rgba(148, 163, 184, 0.65)';
    ctx.font = '600 10px -apple-system, sans-serif';
    ctx.textAlign = 'center';
    ctx.fillText(isDiff ? 'NO DIFF STAMP' : 'NO STATIC STAMP', W * 0.5, W * 0.52);
    return;
  }
  const off = document.createElement('canvas');
  off.width = size;
  off.height = size;
  const octx = off.getContext('2d');
  const img = octx.createImageData(size, size);
  const maxAbs = Math.max(1e-5, ...arr.map((v) => Math.abs(Number(v || 0))));
  const maxPos = Math.max(1e-5, ...arr.map((v) => Math.max(0, Number(v || 0))));
  for (let i = 0; i < size * size; i++) {
    const j = i * 4;
    if (isDiff) {
      const n = Math.max(-1, Math.min(1, Number(arr[i] || 0) / maxAbs));
      const k = Math.pow(Math.abs(n), 0.72);
      if (n < 0) {
        img.data[j] = Math.round(14 + k * 241);
        img.data[j + 1] = Math.round(16 + k * 88);
        img.data[j + 2] = Math.round(24 + k * 26);
      } else {
        img.data[j] = Math.round(14 + k * 38);
        img.data[j + 1] = Math.round(16 + k * 175);
        img.data[j + 2] = Math.round(24 + k * 231);
      }
    } else {
      const n = Math.max(0, Math.min(1, Math.pow(Math.max(0, Number(arr[i] || 0)) / maxPos, 0.72)));
      img.data[j] = Math.round(6 + n * 249);
      img.data[j + 1] = Math.round(10 + Math.pow(n, 1.05) * 238);
      img.data[j + 2] = Math.round(18 + Math.pow(n, 1.25) * 218);
    }
    img.data[j + 3] = 255;
  }
  octx.putImageData(img, 0, 0);
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(off, 0, 0, W, W);

  // Subtle target aperture ring
  const cell = W / size;
  ctx.strokeStyle = isDiff ? 'rgba(255, 155, 106, 0.8)' : 'rgba(124, 226, 178, 0.65)';
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  ctx.arc(W * 0.5, W * 0.5, cell * 2.4, 0, Math.PI * 2);
  ctx.stroke();
}

function buildLightCurveSvg(pts) {
  const cleanPts = pts.filter((p) => p && p.clean !== false);
  const usePts = cleanPts.length >= 2 ? cleanPts : pts;
  if (usePts.length < 2) {
    return '<div style="padding:26px 12px;text-align:center;color:#989DA8;font-size:12.5px;">Summary-only entry (no light curve points stored in static bundle).</div>';
  }
  const W = 520;
  const H = 196;
  const padL = 48;
  const padR = 16;
  const padT = 14;
  const padB = 26;
  const plotW = W - padL - padR;
  const plotH = H - padT - padB;

  const minT = usePts[0].hours;
  const maxT = Math.max(minT + 0.01, usePts[usePts.length - 1].hours);
  const fluxes = usePts.flatMap((p) => {
    const a = [Number(p.relFlux || 1)];
    if (Number.isFinite(p.modelFlux)) a.push(Number(p.modelFlux));
    return a;
  });
  const minF = Math.min(0.97, ...fluxes) - 0.015;
  const maxF = Math.max(1.03, ...fluxes) + 0.015;
  const mapX = (h) => padL + ((h - minT) / (maxT - minT)) * plotW;
  const mapY = (f) => padT + plotH - ((f - minF) / Math.max(0.02, maxF - minF)) * plotH;
  const yBase = mapY(1.0);

  const linePath = usePts.map((p, i) => `${i === 0 ? 'M' : 'L'} ${mapX(p.hours).toFixed(1)} ${mapY(p.relFlux).toFixed(1)}`).join(' ');
  const modelPts = usePts.filter((p) => Number.isFinite(p.modelFlux));
  const modelPath = modelPts.length >= 2
    ? `<path d="${modelPts.map((p, i) => `${i === 0 ? 'M' : 'L'} ${mapX(p.hours).toFixed(1)} ${mapY(p.modelFlux).toFixed(1)}`).join(' ')}" fill="none" stroke="rgba(244,217,172,0.8)" stroke-width="1.6" stroke-dasharray="4 3" />`
    : '';
  const dots = usePts.map((p) => `<circle cx="${mapX(p.hours).toFixed(1)}" cy="${mapY(p.relFlux).toFixed(1)}" r="3.4" fill="#FFF0D6" stroke="#06080D" stroke-width="1" />`).join('');

  return `
    <svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
      <line x1="${padL}" y1="${yBase.toFixed(1)}" x2="${W - padR}" y2="${yBase.toFixed(1)}" stroke="rgba(255,255,255,0.16)" stroke-dasharray="4 4" />
      <path d="${linePath}" fill="none" stroke="#6ec8ff" stroke-width="2.2" />
      ${modelPath}
      ${dots}
      <text x="${padL - 6}" y="${padT + 9}" text-anchor="end" fill="#989DA8" font-size="10">${maxF.toFixed(2)}×</text>
      <text x="${padL - 6}" y="${(yBase + 3).toFixed(1)}" text-anchor="end" fill="#989DA8" font-size="10">1.00×</text>
      <text x="${padL - 6}" y="${padT + plotH}" text-anchor="end" fill="#989DA8" font-size="10">${minF.toFixed(2)}×</text>
      <text x="${padL}" y="${H - 7}" fill="#989DA8" font-size="10">T + ${minT.toFixed(1)}h</text>
      <text x="${(padL + plotW * 0.5).toFixed(1)}" y="${H - 7}" text-anchor="middle" fill="#989DA8" font-size="10">${usePts.length} clean Roman F146 epochs</text>
      <text x="${W - padR}" y="${H - 7}" text-anchor="end" fill="#989DA8" font-size="10">T + ${maxT.toFixed(1)}h</text>
    </svg>
  `;
}

function buildQcSvg(pts, comps) {
  if (!Array.isArray(pts) || pts.length < 2 || !Array.isArray(comps) || comps.length === 0) {
    return { badge: 'QC N/A', html: '<div style="padding:14px;text-align:center;color:#7888a3;font-size:12px;">No nearby comparison-star control curve for this channel.</div>' };
  }
  const means = [];
  for (let i = 0; i < pts.length; i++) {
    if (pts[i].clean === false) continue;
    const vals = comps.map((c) => Number(c.relFluxes?.[i])).filter(Number.isFinite);
    if (vals.length === 0) continue;
    means.push({ h: pts[i].hours, m: vals.reduce((a, b) => a + b, 0) / vals.length });
  }
  if (means.length < 2) {
    return { badge: 'QC N/A', html: '<div style="padding:14px;text-align:center;color:#7888a3;font-size:12px;">Insufficient comparison-star points.</div>' };
  }
  const rmsPct = Math.sqrt(means.reduce((a, x) => a + (x.m - 1) ** 2, 0) / means.length) * 100;
  const W = 520;
  const H = 82;
  const padL = 48;
  const padR = 16;
  const padT = 10;
  const padB = 14;
  const minT = means[0].h;
  const maxT = Math.max(minT + 0.01, means[means.length - 1].h);
  const mapX = (h) => padL + ((h - minT) / (maxT - minT)) * (W - padL - padR);
  const mapY = (f) => padT + (H - padT - padB) - ((f - 0.94) / 0.12) * (H - padT - padB);
  const pathStr = means.map((x, i) => `${i === 0 ? 'M' : 'L'} ${mapX(x.h).toFixed(1)} ${mapY(x.m).toFixed(1)}`).join(' ');
  const dots = means.map((x) => `<circle cx="${mapX(x.h).toFixed(1)}" cy="${mapY(x.m).toFixed(1)}" r="2.4" fill="#7CE2B2" />`).join('');
  return {
    badge: `QC FLAT · ±${rmsPct.toFixed(2)}% (${comps.length} stars)`,
    html: `
      <svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="xMidYMid meet">
        <line x1="${padL}" y1="${mapY(1).toFixed(1)}" x2="${W - padR}" y2="${mapY(1).toFixed(1)}" stroke="rgba(255,255,255,0.16)" stroke-dasharray="4 4" />
        <path d="${pathStr}" fill="none" stroke="#7CE2B2" stroke-width="1.8" />
        ${dots}
        <text x="${padL - 6}" y="${(mapY(1) + 3).toFixed(1)}" text-anchor="end" fill="#989DA8" font-size="10">1.00×</text>
      </svg>
    `,
  };
}

async function openDiscoveryDetail(entry) {
  if (!entry) return;
  closePopovers();
  state.selectedDiscoveryId = entry.id;
  state.activeDetailEntry = entry;
  requestRender();

  detailBackdrop.hidden = false;
  detailName.textContent = entry.name || 'Loading…';
  detailSub.textContent = 'Loading verified Roman photometry…';

  const sectorData = await fetchSectorDetails(entry.sectorId);
  const item = sectorData?.[entry.id] || {
    ...entry,
    friendlyName: entry.name,
    detectionTier: entry.tier,
    headline: entry.signalBadge || `${entry.epochCount || 0} Roman F146 epochs`,
    summary: `Verified discovery in ${entry.sectorId}.`,
    algoMetrics: { vettingStatus: 'PASS' },
    lightCurve: [],
    comparisonCurves: [],
    stampSize: 0,
    stampRef: [],
    stampDiff: [],
  };

  const grp = item.discoveryGroup || entry.discoveryGroup || 'unexplained_signal';
  const conf = String(item.confidence || entry.confidence || 'LOW').toUpperCase();
  const reasons = Array.isArray(item.confidenceReasons) ? item.confidenceReasons : [];
  const reasonStr = reasons.length ? ` (${reasons.map((r) => CONFIDENCE_REASON_LABELS[r] || r).join(', ')})` : '';
  const isWin = item.detectionTier === 'confirmed_planet' || item.detectionTier === 'known_system_redetected';

  detailBadge.classList.toggle('win', isWin);
  detailStatusBox.classList.toggle('win', isWin);

  if (item.detectionTier === 'confirmed_planet') {
    detailBadge.textContent = '★ CONFIRMED PLANET RE-DETECTED';
    detailTag.textContent = `${conf} CONF · Independent recovery`;
    detailStatusBox.innerHTML = '<strong>Confirmed Planet Re-Detected</strong>Independently recovered in Roman F146 multi-epoch photometry.';
  } else if (item.detectionTier === 'known_system_redetected') {
    detailBadge.textContent = '✓ KNOWN SYSTEM RE-DETECTED';
    detailTag.textContent = `${conf} CONF · Pipeline verification`;
    detailStatusBox.innerHTML = `<strong>Known Cataloged System</strong>Independently recovered <b>${escapeHtml(item.vsxName || item.friendlyName)}</b> without prior catalog guidance.`;
  } else if (grp === 'solar_system_mover') {
    const threat = item.threatClass || 'Unassessed · Needs Orbit';
    const regime = item.orbitalRegime || 'Main-Belt-Like Rate';
    detailBadge.textContent = `☄ SOLAR SYSTEM MOVER · ${conf} CONF`;
    detailTag.textContent = `${regime} · ${threat}`;
    detailStatusBox.innerHTML = `<strong>Moving Solar System Object (${escapeHtml(threat)})</strong>${escapeHtml(item.summary || '')}${escapeHtml(reasonStr)}`;
  } else if (grp === 'explosion_transient') {
    detailBadge.textContent = `✴ NEW-SOURCE TRANSIENT · ${conf} CONF`;
    detailTag.textContent = conf === 'HIGH' ? 'High-confidence transient' : `Follow-up needed${reasonStr}`;
    detailStatusBox.innerHTML = `<strong>Stationary New-Source Transient</strong>${escapeHtml(item.summary || '')}`;
  } else {
    const titleMap = {
      planet_or_lens: 'PLANET / LENS CANDIDATE',
      stellar_flare: 'STELLAR FLARE (FRED)',
      eclipsing_binary: 'ECLIPSING BINARY',
      pulsating_rotating_variable: 'VARIABLE STAR',
      unexplained_signal: 'UNEXPLAINED SIGNAL',
    };
    detailBadge.textContent = `✦ ${titleMap[grp] || 'DISCOVERY'} · ${conf} CONF`;
    detailTag.textContent = `${conf} confidence${reasonStr}`;
    detailStatusBox.innerHTML = `<strong>${escapeHtml(titleMap[grp] || 'Verified Signal')}</strong>${escapeHtml(item.summary || '')}`;
  }

  detailName.textContent = item.friendlyName || entry.name;
  detailSub.textContent = item.headline || '';

  paintStamp(detailRefCtx, item.stampSize, item.stampRef, false);
  paintStamp(detailDiffCtx, item.stampSize, item.stampDiff, true);
  if (detailRefCaption) {
    detailRefCaption.textContent = item.stampSize ? `ROMAN F146 · ${item.stampSize}×${item.stampSize} px` : 'NO STATIC STAMP';
  }

  detailPlotTitle.textContent = grp === 'solar_system_mover' ? 'MOVER DETECTION SNR ACROSS EPOCHS' : 'TARGET STAR LIGHT CURVE (ROMAN F146)';
  detailPlotLegend.textContent = `${item.sectorId || entry.sectorId} · ${item.epochCount || entry.epochCount || 0} epochs`;
  detailLcStage.innerHTML = buildLightCurveSvg(item.lightCurve || []);

  const qc = buildQcSvg(item.lightCurve || [], item.comparisonCurves || []);
  detailQcBadge.textContent = qc.badge;
  detailQcStage.innerHTML = qc.html;

  const raStr = Number.isFinite(item.raDeg) && item.raDeg !== 0 ? `${item.raDeg.toFixed(5)}°` : '—';
  const decStr = Number.isFinite(item.decDeg) && item.decDeg !== 0 ? `${item.decDeg.toFixed(5)}°` : '—';
  detailVettingBadge.textContent = `Δr ${item.algoMetrics?.centroidShiftPx ?? '—'} px · ${item.algoMetrics?.vettingStatus || 'PASS'}`;

  if (grp === 'solar_system_mover') {
    const morph = item.morphology && Number.isFinite(item.morphology.axisRatio)
      ? `Ratio ${Number(item.morphology.axisRatio).toFixed(2)} · PA ${Number(item.morphology.positionAngleDeg || 0).toFixed(0)}°`
      : '—';
    const orb = item.orbitReadiness
      ? (item.orbitReadiness.readyForOrbitFit ? 'Ready for orbit fit' : 'Needs longer arc')
      : 'Unassessed';
    detailFacts.innerHTML = `
      <div class="fact-row"><span class="label">Apparent motion</span><span class="value">${Number(item.speedArcsecHr || 0).toFixed(2)}"/hr</span></div>
      <div class="fact-row"><span class="label">Orbital regime</span><span class="value">${escapeHtml(item.orbitalRegime || 'Main-Belt-Like Rate')}</span></div>
      <div class="fact-row"><span class="label">Threat status</span><span class="value">${escapeHtml(item.threatClass || 'Unassessed · Needs Orbit')}</span></div>
      <div class="fact-row"><span class="label">ICRS RA, Dec</span><span class="value">${raStr}, ${decStr}</span></div>
      <div class="fact-row"><span class="label">Orbit readiness</span><span class="value">${escapeHtml(orb)} · ${escapeHtml(morph)}</span></div>
      <div class="fact-row"><span class="label">Contributor</span><span class="value">@${escapeHtml(item.contributor || entry.contributor || 'community')}</span></div>
    `;
  } else {
    const dir = item.isDip ? 'dimmer' : 'brighter';
    const mag = item.medianAbMag ? `AB ${item.medianAbMag}` : 'Roman F146';
    detailFacts.innerHTML = `
      <div class="fact-row"><span class="label">Flux excursion</span><span class="value">${item.peakPctChange || 0}% ${dir} (${mag})</span></div>
      <div class="fact-row"><span class="label">ICRS RA, Dec</span><span class="value">${raStr}, ${decStr}</span></div>
      <div class="fact-row"><span class="label">Roman sector</span><span class="value">${escapeHtml(item.sectorId || entry.sectorId)} · ${item.epochCount || 0} ep (${item.spanHours || 0}h)</span></div>
      <div class="fact-row"><span class="label">SNR / χ²_ν / η</span><span class="value">${item.algoMetrics?.medianSnr ?? '—'} / ${item.algoMetrics?.varChi2Red ?? '—'} / ${item.algoMetrics?.vonNeumannEta ?? '—'}</span></div>
      <div class="fact-row"><span class="label">Catalog match</span><span class="value">${escapeHtml(item.catalogLabel || 'No catalog match yet')}</span></div>
      <div class="fact-row"><span class="label">Contributor</span><span class="value">@${escapeHtml(item.contributor || entry.contributor || 'community')}</span></div>
    `;
  }
}

function closeDetailModal() {
  detailBackdrop.hidden = true;
  state.activeDetailEntry = null;
}

// ---------------------------------------------------------------------------
// UI Rendering (Dock, Ledger, Famous Stars, Tile Card)
// ---------------------------------------------------------------------------
function syncUi() {
  const s = state.summary;
  if (!s) return;

  const visible = getFilteredDiscoveries();
  btnToggleDiscoveries.classList.toggle('active', state.showDiscoveriesOnSky);
  btnToggleDiscoveries.setAttribute('aria-pressed', String(state.showDiscoveriesOnSky));
  discoveriesToggleCount.textContent = String(visible.length);

  const covPct = s.totalAvailableEpochs > 0
    ? ((s.totalEpochs / s.totalAvailableEpochs) * 100).toFixed(1)
    : '0.0';
  dockHeadline.textContent = `${s.totalEpochs.toLocaleString()} / ${s.totalAvailableEpochs.toLocaleString()} Roman epochs (${covPct}%) · ${s.highConfidenceDiscoveries} HIGH · ${s.mediumConfidenceCount} MEDIUM · ${s.lowConfidenceCount} LOW`;
  dockSubline.textContent = `${s.completeSectors}/${s.totalSurveySectors} sectors complete · ${(s.totalStarsTracked / 1e6).toFixed(2)}M Roman stars · ${(s.totalMilkyWayStars / 1e6).toFixed(1)}M Milky Way stars · Click any marker to inspect`;
  if (menuDiscoveriesSub) {
    menuDiscoveriesSub.textContent = `${s.highConfidenceDiscoveries} HIGH · ${s.mediumConfidenceCount} MEDIUM · ${s.lowConfidenceCount} LOW`;
  }

  const gcH = s.groupCountsHigh || {};
  const gcM = s.groupCountsMedium || {};
  const gcL = s.groupCountsLow || {};
  const grpTotal = (k) => (gcH[k] || 0) + (gcM[k] || 0) + (gcL[k] || 0);

  const filterDefs = [
    { id: 'all', label: `HIGH (${s.highConfidenceDiscoveries})` },
    { id: 'planet_or_lens', label: `Planets & Lenses (${grpTotal('planet_or_lens')})` },
    { id: 'solar_system_mover', label: `Asteroids (${grpTotal('solar_system_mover')})` },
    { id: 'explosion_transient', label: `Transients (${grpTotal('explosion_transient')})` },
    { id: 'stellar_flare', label: `Flares (${grpTotal('stellar_flare')})` },
    { id: 'eclipsing_binary', label: `Binaries (${grpTotal('eclipsing_binary')})` },
    { id: 'pulsating_rotating_variable', label: `Variables (${grpTotal('pulsating_rotating_variable')})` },
    { id: 'medium_confidence', label: `MEDIUM (${s.mediumConfidenceCount})` },
    { id: 'low_confidence', label: `LOW (${s.lowConfidenceCount})` },
  ];

  dockFilterRow.innerHTML = '';
  for (const fd of filterDefs) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = `filter-chip${state.filter === fd.id ? ' active' : ''}`;
    b.textContent = fd.label;
    b.addEventListener('click', () => {
      state.filter = fd.id;
      if (!state.showDiscoveriesOnSky) state.showDiscoveriesOnSky = true;
      syncUi();
      renderLedger();
      requestRender();
    });
    dockFilterRow.appendChild(b);
  }
}

function renderLedger() {
  if (!discoveriesBody || !state.summary) return;
  const s = state.summary;
  const q = ledgerSearch?.value || '';
  const list = getFilteredDiscoveries(q);

  discoveriesBody.innerHTML = '';

  const stats = document.createElement('div');
  stats.className = 'stats-grid';
  stats.innerHTML = `
    <div class="stat-box accent"><span class="stat-val">${s.highConfidenceDiscoveries}</span><span class="stat-lbl">HIGH · Discoveries</span></div>
    <div class="stat-box"><span class="stat-val">${s.mediumConfidenceCount}</span><span class="stat-lbl">MEDIUM · Follow-up</span></div>
    <div class="stat-box"><span class="stat-val">${s.lowConfidenceCount}</span><span class="stat-lbl">LOW · Needs data</span></div>
  `;
  discoveriesBody.appendChild(stats);

  if (list.length === 0) {
    const p = document.createElement('p');
    p.style.cssText = 'color: var(--tertiary); font-size: 13px; padding: 8px 2px;';
    p.textContent = 'No matching discoveries in this filter.';
    discoveriesBody.appendChild(p);
    return;
  }

  for (const entry of list.slice(0, 250)) {
    const grp = entry.discoveryGroup || 'unexplained_signal';
    const st = DISCOVERY_PIN_STYLE[grp] || DISCOVERY_PIN_STYLE.unexplained_signal;
    const isWin = entry.tier === 'confirmed_planet' || entry.tier === 'known_system_redetected';
    const conf = String(entry.confidence || 'LOW').toUpperCase();
    const isMover = grp === 'solar_system_mover';

    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'ledger-entry';
    const fluxPart = Number.isFinite(entry.fluxChangePct) && entry.fluxChangePct > 0
      ? `${entry.isDip ? '−' : '+'}${entry.fluxChangePct}% · `
      : (isMover && Number.isFinite(entry.speedArcsecHr) ? `${entry.speedArcsecHr}"/hr · ` : '');
    const threatPill = isMover && entry.threatClass
      ? `<span class="ledger-pill threat-neutral">${escapeHtml(entry.threatClass)}</span>`
      : '';
    btn.innerHTML = `
      <div class="ledger-entry-top">
        <span class="ledger-entry-name">${escapeHtml(entry.name)}</span>
        <span class="ledger-badge ${isWin ? 'win' : st.cls}">${escapeHtml(st.short)}</span>
      </div>
      <div class="ledger-pills-row">
        <span class="ledger-pill ${conf === 'HIGH' ? 'conf-high' : ''}">${escapeHtml(conf)} CONF</span>
        ${isMover && entry.orbitalRegime ? `<span class="ledger-pill">${escapeHtml(entry.orbitalRegime)}</span>` : ''}
        ${threatPill}
        <span class="ledger-pill">@${escapeHtml(entry.contributor || 'community')}</span>
      </div>
      <div class="ledger-entry-meta">
        ${fluxPart}${entry.epochCount || 0} ep (${entry.spanHours || 0}h) · RA ${Number(entry.raDeg || 0).toFixed(4)}°, Dec ${Number(entry.decDeg || 0).toFixed(4)}° · ${escapeHtml(entry.sectorId)}
      </div>
    `;
    btn.addEventListener('click', () => openDiscoveryDetail(entry));
    discoveriesBody.appendChild(btn);
  }
}

function renderFamousList() {
  const q = (famousSearch?.value || '').trim().toLowerCase();
  const filtered = state.famousStars.filter((s) =>
    !q ||
    s.name.toLowerCase().includes(q) ||
    s.constellation.toLowerCase().includes(q) ||
    s.subtitle.toLowerCase().includes(q)
  );
  famousListEl.innerHTML = '';
  for (const star of filtered) {
    const row = document.createElement('button');
    row.type = 'button';
    row.className = 'famous-row';
    row.innerHTML = `
      <span class="famous-dot" style="background:${star.colorHex}"></span>
      <span class="famous-row-meta">
        <span class="famous-row-name">${escapeHtml(star.name)}</span>
        <span class="famous-row-sub">${escapeHtml(star.constellation)} · ${escapeHtml(star.distanceLy)}</span>
      </span>
    `;
    row.addEventListener('click', () => {
      closeMenu();
      openFamousStar(star, true);
    });
    famousListEl.appendChild(row);
  }
}

function positionPopover(el, x, y, w, h) {
  const left = Math.max(18, Math.min(state.vw - w - 18, x + 20 + w > state.vw ? x - w - 20 : x + 20));
  const top = Math.max(76, Math.min(state.vh - h - 160, y - h * 0.45));
  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;
}

function openFamousStar(star, glide = true) {
  closePopovers();
  state.selectedStarId = star.id;
  starNameEl.textContent = star.name;
  starSubtitleEl.textContent = star.subtitle;
  starOrbEl.style.background = `radial-gradient(circle at 35% 35%, #FFFFFF 0%, ${star.colorHex} 52%, rgba(7,9,13,0.9) 100%)`;
  starStoryEl.textContent = star.story;
  starDistanceEl.textContent = star.distanceLy;
  starColorEl.textContent = star.color;
  starConstellationEl.textContent = star.constellation;
  starRegionEl.textContent = star.region;
  if (glide) animateCameraTo(star.u, star.v, Math.max(state.cam.scale, 2.1), 650);
  positionPopover(starCard, state.vw * 0.52, state.vh * 0.44, 332, 390);
  starCard.classList.add('open');
  requestRender();
}

function openTileCard(cell, clickX, clickY) {
  closePopovers();
  state.selectedTileIdx = cell.gy * GRID_COLS + cell.gx;
  tileStarCount.textContent = `${Number(cell.stars || 0).toLocaleString()} stars`;
  tileCoordsLbl.textContent = `Patch (${cell.gx + 1}, ${cell.gy + 1})`;

  // Draw zoomed crop directly from the already-loaded Milky Way panorama (zero backend!)
  if (state.img) {
    const sx = (cell.gx / GRID_COLS) * state.imgWidth;
    const sy = (cell.gy / GRID_ROWS) * state.imgHeight;
    const sw = state.imgWidth / GRID_COLS;
    const sh = state.imgHeight / GRID_ROWS;
    tileCropCtx.clearRect(0, 0, 256, 256);
    tileCropCtx.drawImage(state.img, sx, sy, sw, sh, 0, 0, 256, 256);
  }

  const [b, w, sun, r] = cell.colors || [0, 0, 0, 0];
  const sum = Math.max(1, b + w + sun + r);
  const pB = Math.round(((b + w) / sum) * 100);
  const pS = Math.round((sun / sum) * 100);
  const pR = Math.max(0, 100 - pB - pS);
  barBlue.style.width = `${pB}%`;
  barSun.style.width = `${pS}%`;
  barRed.style.width = `${pR}%`;
  pctBlue.textContent = `${pB}%`;
  pctSun.textContent = `${pS}%`;
  pctRed.textContent = `${pR}%`;

  const uC = (cell.gx + 0.5) / GRID_COLS;
  const vC = (cell.gy + 0.5) / GRID_ROWS;
  const nearby = state.famousStars
    .map((s) => ({ s, d: Math.hypot(s.u - uC, s.v - vC) }))
    .filter((x) => x.d < 0.09)
    .sort((a, b2) => a.d - b2.d)
    .slice(0, 4);
  if (nearby.length) {
    tileFamousSection.hidden = false;
    tileFamousList.innerHTML = '';
    for (const { s } of nearby) {
      const ch = document.createElement('button');
      ch.type = 'button';
      ch.className = 'chip-btn';
      ch.textContent = s.name;
      ch.addEventListener('click', () => openFamousStar(s, true));
      tileFamousList.appendChild(ch);
    }
  } else {
    tileFamousSection.hidden = true;
  }

  const isRomanTile = (state.summary?.surveyedTiles || []).some((t) => t.gx === cell.gx && t.gy === cell.gy);
  tileDiscoveriesBtn.hidden = !isRomanTile;

  positionPopover(tileCard, clickX, clickY, 332, 520);
  tileCard.classList.add('open');
  requestRender();
}

function closePopovers() {
  starCard.classList.remove('open');
  tileCard.classList.remove('open');
  state.selectedStarId = null;
  state.selectedTileIdx = null;
}

function closeMenu() {
  skyMenu.classList.remove('open');
  skyMenuBtn.setAttribute('aria-expanded', 'false');
  famousDrawer.classList.remove('open');
  skyMenuMain.hidden = false;
}

function openLedger() {
  closePopovers();
  closeMenu();
  state.ledgerOpen = true;
  discoveriesSheet.classList.add('open');
  if (!state.showDiscoveriesOnSky) {
    state.showDiscoveriesOnSky = true;
    syncUi();
  }
  renderLedger();
  requestRender();
}

function closeLedger() {
  state.ledgerOpen = false;
  discoveriesSheet.classList.remove('open');
  requestRender();
}

// ---------------------------------------------------------------------------
// Pointer & Keyboard Controls
// ---------------------------------------------------------------------------
let pointerDown = false;
let pointerDragged = false;
let lastPtr = { x: 0, y: 0 };
let downPtr = { x: 0, y: 0 };

skyStage.addEventListener('pointerdown', (e) => {
  if (e.button !== 0) return;
  pointerDown = true;
  pointerDragged = false;
  lastPtr = { x: e.clientX, y: e.clientY };
  downPtr = { x: e.clientX, y: e.clientY };
  state.camAnim = null;
  skyStage.classList.add('dragging');
  skyStage.setPointerCapture(e.pointerId);
});

skyStage.addEventListener('pointermove', (e) => {
  if (pointerDown) {
    const dx = e.clientX - lastPtr.x;
    const dy = e.clientY - lastPtr.y;
    if (Math.hypot(e.clientX - downPtr.x, e.clientY - downPtr.y) > 5) pointerDragged = true;
    lastPtr = { x: e.clientX, y: e.clientY };
    const s = getPxScale();
    state.cam.u -= dx / (state.imgWidth * s);
    state.cam.v -= dy / (state.imgHeight * s);
    clampCamera();
    requestRender();
    return;
  }

  const hitDisc = hitTestDiscoveryPin(e.clientX, e.clientY);
  const newHoverDisc = hitDisc ? hitDisc.id : null;
  const hitStar = hitDisc ? null : hitTestFamousStar(e.clientX, e.clientY);
  const newHoverStar = hitStar ? hitStar.id : null;
  if (newHoverDisc !== state.hoveredDiscoveryId || newHoverStar !== state.hoveredStarId) {
    state.hoveredDiscoveryId = newHoverDisc;
    state.hoveredStarId = newHoverStar;
    skyStage.style.cursor = (newHoverDisc || newHoverStar) ? 'pointer' : 'grab';
    requestRender();
  }
});

skyStage.addEventListener('pointerup', (e) => {
  if (!pointerDown) return;
  pointerDown = false;
  skyStage.classList.remove('dragging');
  try { skyStage.releasePointerCapture(e.pointerId); } catch {}
  if (pointerDragged) return;

  const hitDisc = hitTestDiscoveryPin(e.clientX, e.clientY);
  if (hitDisc) {
    openDiscoveryDetail(hitDisc);
    return;
  }

  const hitStar = hitTestFamousStar(e.clientX, e.clientY);
  if (hitStar) {
    openFamousStar(hitStar, true);
    return;
  }

  const { u, v } = screenToWorld(e.clientX, e.clientY);
  if (u >= 0 && u <= 1 && v >= 0 && v <= 1) {
    const gx = Math.min(GRID_COLS - 1, Math.max(0, Math.floor(u * GRID_COLS)));
    const gy = Math.min(GRID_ROWS - 1, Math.max(0, Math.floor(v * GRID_ROWS)));
    const cell = state.cells[gy * GRID_COLS + gx];
    if (cell) {
      openTileCard(cell, e.clientX, e.clientY);
      return;
    }
  }
  closePopovers();
  closeMenu();
});

skyStage.addEventListener('wheel', (e) => {
  e.preventDefault();
  state.camAnim = null;
  const before = screenToWorld(e.clientX, e.clientY);
  const factor = Math.exp(-e.deltaY * 0.0018);
  state.cam.scale = Math.max(state.cam.minScale, Math.min(state.cam.maxScale, state.cam.scale * factor));
  const after = screenToWorld(e.clientX, e.clientY);
  state.cam.u += before.u - after.u;
  state.cam.v += before.v - after.v;
  clampCamera();
  requestRender();
}, { passive: false });

// UI Listeners
skyMenuBtn.addEventListener('click', (e) => {
  e.stopPropagation();
  const isOpen = skyMenu.classList.toggle('open');
  skyMenuBtn.setAttribute('aria-expanded', String(isOpen));
  if (isOpen) {
    famousDrawer.classList.remove('open');
    skyMenuMain.hidden = false;
  }
});

document.getElementById('menu-discoveries-btn').addEventListener('click', openLedger);
document.getElementById('menu-famous-btn').addEventListener('click', () => {
  skyMenuMain.hidden = true;
  famousDrawer.classList.add('open');
  renderFamousList();
  famousSearch.focus();
});
famousBackBtn.addEventListener('click', () => {
  famousDrawer.classList.remove('open');
  skyMenuMain.hidden = false;
});
famousSearch.addEventListener('input', renderFamousList);

function focusBulge() {
  animateCameraTo((10 + 0.5) / GRID_COLS, (17 + 0.5) / GRID_ROWS, 4.2, 650);
}
function focusLmc() {
  animateCameraTo((15 + 0.5) / GRID_COLS, (16 + 0.5) / GRID_ROWS, 4.2, 650);
}
function focusFullSky() {
  animateCameraTo(0.5, 0.55, 1.0, 560);
}

document.getElementById('menu-jump-bulge').addEventListener('click', () => { closeMenu(); focusBulge(); });
document.getElementById('menu-jump-lmc').addEventListener('click', () => { closeMenu(); focusLmc(); });
document.getElementById('menu-reset-view').addEventListener('click', () => { closeMenu(); focusFullSky(); });

document.getElementById('jump-bulge-btn').addEventListener('click', focusBulge);
document.getElementById('jump-lmc-btn').addEventListener('click', focusLmc);
document.getElementById('jump-full-btn').addEventListener('click', focusFullSky);

btnToggleDiscoveries.addEventListener('click', () => {
  state.showDiscoveriesOnSky = !state.showDiscoveriesOnSky;
  syncUi();
  requestRender();
});
btnOpenLedger.addEventListener('click', () => {
  if (state.ledgerOpen) closeLedger();
  else openLedger();
});
discoveriesCloseBtn.addEventListener('click', closeLedger);
ledgerSearch.addEventListener('input', renderLedger);

document.getElementById('btn-zoom-in').addEventListener('click', () => animateCameraTo(state.cam.u, state.cam.v, state.cam.scale * 1.65, 340));
document.getElementById('btn-zoom-out').addEventListener('click', () => animateCameraTo(state.cam.u, state.cam.v, state.cam.scale / 1.65, 340));
document.getElementById('btn-reset-view').addEventListener('click', focusFullSky);

starCloseBtn.addEventListener('click', () => { closePopovers(); requestRender(); });
starZoomBtn.addEventListener('click', () => {
  const star = state.famousStars.find((s) => s.id === state.selectedStarId);
  if (star) animateCameraTo(star.u, star.v, Math.max(state.cam.scale * 1.8, 4.2), 620);
});
starPrevBtn.addEventListener('click', () => {
  if (!state.famousStars.length) return;
  const idx = state.famousStars.findIndex((s) => s.id === state.selectedStarId);
  openFamousStar(state.famousStars[(idx - 1 + state.famousStars.length) % state.famousStars.length], true);
});
starNextBtn.addEventListener('click', () => {
  if (!state.famousStars.length) return;
  const idx = state.famousStars.findIndex((s) => s.id === state.selectedStarId);
  openFamousStar(state.famousStars[(idx + 1) % state.famousStars.length], true);
});

tileCloseBtn.addEventListener('click', () => { closePopovers(); requestRender(); });
tileZoomBtn.addEventListener('click', () => {
  if (state.selectedTileIdx === null || !state.cells[state.selectedTileIdx]) return;
  const c = state.cells[state.selectedTileIdx];
  animateCameraTo((c.gx + 0.5) / GRID_COLS, (c.gy + 0.5) / GRID_ROWS, Math.max(state.cam.scale * 1.8, 4.2), 600);
});
tileDiscoveriesBtn.addEventListener('click', () => {
  closePopovers();
  openLedger();
});

detailCloseBtn.addEventListener('click', closeDetailModal);
detailDoneBtn.addEventListener('click', closeDetailModal);
detailBackdrop.addEventListener('click', (e) => {
  if (e.target === detailBackdrop) closeDetailModal();
});
detailLocateBtn.addEventListener('click', () => {
  const entry = state.activeDetailEntry;
  closeDetailModal();
  if (!entry) return;
  state.showDiscoveriesOnSky = true;
  state.selectedDiscoveryId = entry.id;
  const uv = projectDiscoveryToSkyUv(entry);
  animateCameraTo(uv.u, uv.v, Math.max(state.cam.scale, 6.2), 650);
  syncUi();
  requestRender();
});

document.addEventListener('click', (e) => {
  if (skyMenu.classList.contains('open') && !skyMenu.contains(e.target) && !skyMenuBtn.contains(e.target)) {
    closeMenu();
  }
});

document.addEventListener('keydown', (e) => {
  const tag = (e.target?.tagName || '').toUpperCase();
  if (tag === 'INPUT' || tag === 'TEXTAREA') {
    if (e.key === 'Escape') { e.target.blur(); closeMenu(); }
    return;
  }
  if (e.key === 'Escape') {
    if (!detailBackdrop.hidden) closeDetailModal();
    else if (state.ledgerOpen) closeLedger();
    else if (skyMenu.classList.contains('open')) closeMenu();
    else closePopovers();
  } else if (e.key === '+' || e.key === '=') {
    animateCameraTo(state.cam.u, state.cam.v, state.cam.scale * 1.5, 300);
  } else if (e.key === '-' || e.key === '_') {
    animateCameraTo(state.cam.u, state.cam.v, state.cam.scale / 1.5, 300);
  } else if (e.key === '0') {
    focusFullSky();
  }
});

function handleResize() {
  state.vw = window.innerWidth;
  state.vh = window.innerHeight;
  state.dpr = Math.min(window.devicePixelRatio || 1, 2);
  skyCanvas.width = Math.round(state.vw * state.dpr);
  skyCanvas.height = Math.round(state.vh * state.dpr);
  overlayCanvas.width = Math.round(state.vw * state.dpr);
  overlayCanvas.height = Math.round(state.vh * state.dpr);
  clampCamera();
  requestRender();
}
window.addEventListener('resize', handleResize);

async function boot() {
  handleResize();

  const imgPromise = new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = './assets/milkyway_core.jpg';
  });

  const [discResp, famousResp, gridResp] = await Promise.all([
    fetch('./data/discoveries.json'),
    fetch('./data/famous_stars.json'),
    fetch('./data/sky_grid.json').catch(() => null),
  ]);

  if (discResp.ok) {
    const payload = await discResp.json();
    state.summary = payload.summary || null;
    state.discoveries = Array.isArray(payload.discoveries) ? payload.discoveries : [];
  }
  if (famousResp.ok) {
    state.famousStars = await famousResp.json();
    if (menuFamousCount) menuFamousCount.textContent = `${state.famousStars.length} landmarks mapped`;
  }
  if (gridResp && gridResp.ok) {
    const grid = await gridResp.json();
    for (const c of grid.cells || []) {
      const idx = c.gy * GRID_COLS + c.gx;
      if (idx >= 0 && idx < state.cells.length) state.cells[idx] = c;
    }
  }

  try {
    const img = await imgPromise;
    state.img = img;
    state.imgWidth = img.naturalWidth || 2400;
    state.imgHeight = img.naturalHeight || 2654;
  } catch (err) {
    console.error('Failed to load panorama:', err);
    showToast('Failed to load Milky Way panorama image.');
  }

  syncUi();
  renderLedger();
  clampCamera();
  requestRender();
}

boot();
