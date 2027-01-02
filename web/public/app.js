/**
 * Milky Way Explorer — 60 FPS WebGL2 Interactive Sky & Planet Hunter
 *
 * Built around an Apple-minimalist aesthetic: the photograph is the interface.
 * Native Rust runs out-of-process at full speed while WebGL2 handles smooth
 * progressive color blooms, a strict single-tile star burst, 100 famous stars,
 * tile inspection, fullscreen immersion, and integrated Roman planet searches.
 */

import { createStarlightTheater } from './theater.js';
import { createSgrAViewer } from './sgra.js';
import { ALGORITHM_DOCS, ALGORITHM_OVERVIEW_DOC_URL } from './algorithm-docs.js';

const IS_STATIC_PAGES = Boolean(window.__ROMAN_STATIC_PAGES__);
if (IS_STATIC_PAGES) {
  document.body.classList.add('static-pages');
}
const staticSectorDetailsCache = new Map();

async function fetchAppJson(apiPath) {
  if (!IS_STATIC_PAGES) {
    const r = await fetch(apiPath);
    if (!r.ok) return null;
    return r.json();
  }
  const map = {
    '/api/config': './data/config.json',
    '/api/famous-stars': './data/famous_stars.json',
    '/api/presaved': './data/sky_grid.json',
    '/api/discoveries': './data/discoveries.json',
  };
  const target = map[apiPath];
  if (!target) return null;
  const r = await fetch(target);
  if (!r.ok) return null;
  return r.json();
}

async function fetchDiscoveryDetailJson(entry) {
  if (!IS_STATIC_PAGES) {
    const resp = await fetch(`/api/discoveries/detail?id=${encodeURIComponent(entry.id)}`);
    if (!resp.ok) return null;
    return resp.json();
  }
  const sectorId = String(entry.archiveName || entry.sectorId || '').trim();
  if (!sectorId) return null;
  let secObj = staticSectorDetailsCache.get(sectorId);
  if (!secObj) {
    const resp = await fetch(`./data/details/${encodeURIComponent(sectorId)}.json`);
    if (!resp.ok) return null;
    secObj = await resp.json();
    staticSectorDetailsCache.set(sectorId, secObj);
  }
  const detail = secObj?.[entry.id];
  if (!detail) return null;
  return { ok: true, entry, detail };
}

const GRID_COLS = 20;
const GRID_ROWS = 22;
const TOTAL_CELLS = GRID_COLS * GRID_ROWS;
const FIRST_BLOOM_MS = 1600;
const TILE_BLOOM_MS = 1150;
const BURST_ARRIVE_MS = 100;
const BURST_HOLD_MS = 420;
const BURST_DEPART_MS = 280;
const BURST_TOTAL_MS = BURST_ARRIVE_MS + BURST_HOLD_MS + BURST_DEPART_MS;

const STAR_COLORS = ['#B7D8FF', '#F5F5F7', '#FFE4AC', '#F3AA8E'];
const COLOR_NAMES = ['Blue-white', 'Crisp white', 'Sun-colored', 'Warm red'];

const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

// ---------------------------------------------------------------------------
// DOM References
// ---------------------------------------------------------------------------
const skyStage = document.getElementById('sky-stage');
const skyCanvas = document.getElementById('sky-canvas');
const hiresCanvas = document.getElementById('hires-canvas');
const hiresCtx = hiresCanvas ? hiresCanvas.getContext('2d') : null;
const overlayCanvas = document.getElementById('overlay-canvas');
const overlayCtx = overlayCanvas.getContext('2d');
const skyScrim = document.getElementById('sky-scrim');
const hudEl = document.getElementById('hud');
const skyCreditBtn = document.getElementById('sky-credit');

const moverObsCard = document.getElementById('mover-obs-card');
const moverObsKicker = document.getElementById('mover-obs-kicker');
const moverObsCloseBtn = document.getElementById('mover-obs-close-btn');
const moverObsTitle = document.getElementById('mover-obs-title');
const moverObsSub = document.getElementById('mover-obs-sub');
const moverObsTime = document.getElementById('mover-obs-time');
const moverObsElapsed = document.getElementById('mover-obs-elapsed');
const moverObsCoords = document.getElementById('mover-obs-coords');
const moverObsSnr = document.getElementById('mover-obs-snr');
const moverObsDet = document.getElementById('mover-obs-det');
const moverObsReporter = document.getElementById('mover-obs-reporter');
const moverObsDetailBtn = document.getElementById('mover-obs-detail-btn');
const moverObsZoomBtn = document.getElementById('mover-obs-zoom-btn');
const moverObsPrevBtn = document.getElementById('mover-obs-prev-btn');
const moverObsNextBtn = document.getElementById('mover-obs-next-btn');

const skyMenuBtn = document.getElementById('sky-menu-btn');
const skyMenu = document.getElementById('sky-menu');
const skyMenuMain = document.getElementById('sky-menu-main');
const famousDrawer = document.getElementById('famous-drawer');
const famousSearch = document.getElementById('famous-search');
const famousListEl = document.getElementById('famous-list');
const famousBackBtn = document.getElementById('famous-back-btn');
const menuFamousCount = document.getElementById('menu-famous-count');
const menuLiveSub = document.getElementById('menu-live-sub');

const hudCountEl = document.getElementById('hud-count');
const hudUnitEl = document.getElementById('hud-unit');
const hudStatusEl = document.getElementById('hud-status');
const hudSubtitleEl = document.getElementById('hud-subtitle');
const hudProgressWrap = document.getElementById('hud-progress-wrap');
const hudProgressFill = document.getElementById('hud-progress-fill');
const hudPlanetCoverage = document.getElementById('hud-planet-coverage');
const hudPlanetAvailZone = document.getElementById('hud-planet-avail-zone');
const hudPlanetMissingLbl = document.getElementById('hud-planet-missing-lbl');
const hudPlanetEta = document.getElementById('hud-planet-eta');
const modeBtnStars = document.getElementById('mode-btn-stars');
const modeBtnPlanets = document.getElementById('mode-btn-planets');
const modeBtnSgra = document.getElementById('mode-btn-sgra');
const btnToggleDiscoveries = document.getElementById('btn-toggle-discoveries');
const discoveriesToggleCount = document.getElementById('discoveries-toggle-count');
const btnOpenLedger = document.getElementById('btn-open-ledger');
const btnOpenAbout = document.getElementById('btn-open-about');
const aboutBackdrop = document.getElementById('about-backdrop');
const aboutCloseBtn = document.getElementById('about-close-btn');
const aboutDoneBtn = document.getElementById('about-done-btn');
const aboutCoverageGrid = document.getElementById('about-coverage-grid');
const aboutRemainingText = document.getElementById('about-remaining-text');
const aboutContributorsList = document.getElementById('about-contributors-list');
const algoBackdrop = document.getElementById('algo-backdrop');
const algoCloseBtn = document.getElementById('algo-close-btn');
const algoDoneBtn = document.getElementById('algo-done-btn');
const algoKicker = document.getElementById('algo-kicker');
const algoTypeTabs = document.getElementById('algo-type-tabs');
const algoTitle = document.getElementById('algo-title');
const algoSummary = document.getElementById('algo-summary');
const algoSteps = document.getElementById('algo-doc-steps');
const algoVetoes = document.getElementById('algo-vetoes');
const algoConfidence = document.getElementById('algo-confidence');
const algoModules = document.getElementById('algo-modules');
const algoRefs = document.getElementById('algo-refs');
const algoDocLink = document.getElementById('algo-doc-link');
const algoHubLink = document.getElementById('algo-hub-link');
const staticDockHeadline = document.getElementById('static-dock-headline');
const staticDockSubline = document.getElementById('static-dock-subline');
const staticFilterRow = document.getElementById('static-filter-row');
const skyTypeBar = document.getElementById('sky-type-bar');
const discoveriesSheet = document.getElementById('discoveries-sheet');
const discoveriesCloseBtn = document.getElementById('discoveries-close-btn');
const discoveriesBody = document.getElementById('discoveries-body');
const btnPrimary = document.getElementById('btn-primary');
const btnPrimaryLabel = document.getElementById('btn-primary-label');
const btnPrimaryIcon = document.getElementById('btn-primary-icon');
const btnSecondary = document.getElementById('btn-secondary');
const btnSecondaryLabel = document.getElementById('btn-secondary-label');
const btnTertiary = document.getElementById('btn-tertiary');
const btnTertiaryLabel = document.getElementById('btn-tertiary-label');
const btnFullscreen = document.getElementById('btn-fullscreen');

const skyCaption = document.getElementById('sky-caption');
const fsMiniPill = document.getElementById('fs-mini-pill');
const unprocessedTip = document.getElementById('unprocessed-tip');
const tipStartBtn = document.getElementById('tip-start-btn');

const tileCard = document.getElementById('tile-card');
const tileCloseBtn = document.getElementById('tile-close-btn');
const tilePhoto = document.getElementById('tile-photo');
const tilePhotoHighlight = document.getElementById('tile-photo-highlight');
const tileStarCount = document.getElementById('tile-star-count');
const barBlue = document.getElementById('bar-blue');
const barSun = document.getElementById('bar-sun');
const barRed = document.getElementById('bar-red');
const pctBlue = document.getElementById('pct-blue');
const pctSun = document.getElementById('pct-sun');
const pctRed = document.getElementById('pct-red');
const tileBrightestList = document.getElementById('tile-brightest-list');
const tileFamousSection = document.getElementById('tile-famous-section');
const tileFamousList = document.getElementById('tile-famous-list');
const tilePlanetBtn = document.getElementById('tile-planet-btn');
const tileZoomBtn = document.getElementById('tile-zoom-btn');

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
const starPlanetBtn = document.getElementById('star-planet-btn');
const starZoomBtn = document.getElementById('star-zoom-btn');
const starPrevBtn = document.getElementById('star-prev-btn');
const starNextBtn = document.getElementById('star-next-btn');

const planetSheet = document.getElementById('planet-sheet');
const planetCloseBtn = document.getElementById('planet-close-btn');
const planetBody = document.getElementById('planet-body');

// ---------------------------------------------------------------------------
// Application State
// ---------------------------------------------------------------------------
const state = {
  config: {
    startPresaved: true,
    hasPresaved: true,
    hasLiveScan: false,
    regions: [],
    planetSurveyedBox: { gxMin: 10, gxMax: 10, gyMin: 17, gyMax: 17 },
    planetSurveyedTiles: [],
    timings: { romanTileAvgSec: 0.72, singleEpochCheckAvgSec: 0.14, stsciExposureIngestAvgSec: 12.4 },
    localSystem: null,
    discoverySummary: null,
    scannedTiles: {},
  },
  appMode: 'stars', // 'stars' | 'planets' (Planet Discovery Mode: low-sat unscanned tiles, vivid Roman-scanned tiles!)
  // Planet batch random-tile scanner state
  planetBatchSize: 1,
  planetBatchRunning: false,
  planetBatchDone: 0,
  planetBatchTotal: 0,
  planetBatchStopRequested: false,
  activeBatchTile: null, // { gx, gy, startedAt }
  scannedTilesMap: {}, // "gx,gy" -> tile scan result from discoveries_db.json
  // Full Discovery Database sheet & Sky Overlay state
  discoveriesOpen: false,
  discoveriesData: null,
  discoveriesFilter: 'planet_or_lens', // Default to Planets & Lenses (single type on sky, never dumping all 700+ at once!)
  skyDiscoveryType: 'planet_or_lens', // Active discovery type displayed on the large sky image
  skyConfidenceFilter: 'all', // 'all' | 'HIGH' | 'MEDIUM' | 'LOW'
  showDiscoveriesOnSky: false,
  hoveredDiscoveryId: null,
  selectedDiscoveryId: null,
  renderedDiscoveryPins: [],
  renderedMoverObsMarkers: [],
  renderedClusterBadges: [],
  lastDiscoveryLabelBoxes: [],
  hoveredMoverObs: null, // { entryId, obsIndex }
  selectedMoverObs: null, // { entry, obsIndex }
  mode: 'idle', // 'idle' | 'scanning' | 'paused' | 'complete'
  scanKind: 'replay', // 'live' | 'replay'
  starDbLoaded: false,

  // Image & Grid
  imgWidth: 3047,
  imgHeight: 3370,
  imageLoaded: false,
  presavedData: null,

  // Tile data & reveal timestamps (ms in performance.now(), -1 = unrevealed, 0 = instant revealed)
  cells: new Array(TOTAL_CELLS).fill(null),
  cellRevealStart: new Float64Array(TOTAL_CELLS).fill(-1),
  cellRevealDuration: new Float32Array(TOTAL_CELLS).fill(TILE_BLOOM_MS),
  cellDownloading: new Uint8Array(TOTAL_CELLS), // subtle pre-glow while active
  completedCount: 0,
  firstTileSeen: false,

  // Authoritative & smoothly interpolated star counter
  targetStars: 0,
  displayedStars: 0,
  counterAnimFrom: 0,
  counterAnimStart: 0,
  lastCounterDomUpdate: 0,

  // STRICT Single-Tile Brightest-Star Burst (NEVER > 1 tile!)
  activeBurst: null, // { cellIndex, gx, gy, startedAt, stars }
  pendingBurst: null, // latest completed cell waiting for activeBurst to clear

  // Famous Stars (100 total)
  famousStars: [],
  famousUnlockedAt: new Map(), // star.id -> performance.now() (0 = instant)
  hoveredStarId: null,
  selectedStarId: null,
  lastLandmarkCaptionAt: -99999,

  // Tile Inspector selection
  selectedTileIdx: null,
  highlightedDot: null, // { u, v }

  // Camera (normalized image center & zoom factor relative to cover fit)
  cam: {
    u: 0.5,
    v: 0.55, // Frame slightly toward the glowing Milky Way core & dust lanes
    scale: 1.0,
    minScale: 0.72,
    maxScale: 240.0,
  },
  camAnim: null, // { fromU, fromV, fromScale, toU, toV, toScale, start, duration }

  // Viewport geometry
  vw: window.innerWidth,
  vh: window.innerHeight,
  dpr: Math.min(window.devicePixelRatio || 1, 2),

  // Live SSE & Replay timers
  sse: null,
  replayTimer: null,
  replayCursor: 0,

  // Planet Hunter state
  planetOpen: false,
  selectedRegionId: 'milky-way-heart',
  planetScanning: false,
  planetProgress: null,
  planetResultsByRegion: new Map(),
  planetSse: null,

  // Fullscreen & chrome idle timer
  isFullscreen: false,
  idleTimer: null,

  // Frame loop control
  rafId: null,
  needsRender: true,
};

// ---------------------------------------------------------------------------
// WebGL2 Renderer (with graceful Canvas2D fallback)
// ---------------------------------------------------------------------------
const renderer = {
  mode: 'none',
  gl: null,
  program: null,
  skyTex: null,
  revealTex: null,
  revealBytes: new Uint8Array(GRID_COLS * GRID_ROWS * 4),
  revealDirty: true,
  uniforms: {},
  fallbackCtx: null,
  fallbackImg: null,
};

const VERT_SRC = `#version 300 es
precision highp float;
const vec2 POS[4] = vec2[4](
  vec2(-1.0, -1.0),
  vec2( 1.0, -1.0),
  vec2(-1.0,  1.0),
  vec2( 1.0,  1.0)
);
out vec2 v_ndc;
void main() {
  v_ndc = POS[gl_VertexID];
  gl_Position = vec4(POS[gl_VertexID], 0.0, 1.0);
}`;

const FRAG_SRC = `#version 300 es
precision highp float;
in vec2 v_ndc;
out vec4 outColor;

uniform sampler2D u_sky;
uniform sampler2D u_reveal;
uniform vec2 u_viewport;
uniform vec2 u_imgSize;
uniform vec2 u_camCenter;
uniform float u_camScale;
uniform vec2 u_gridSize;

void main() {
  // Compute cover-fit scale so the Milky Way fills 100% of the screen cleanly
  float baseScale = max(u_viewport.x / u_imgSize.x, u_viewport.y / u_imgSize.y);
  float pxScale = baseScale * u_camScale;

  // Screen pixel offset from center (Y down in image UV)
  vec2 screenOffset = vec2(v_ndc.x, -v_ndc.y) * (u_viewport * 0.5);
  vec2 uv = u_camCenter + screenOffset / (u_imgSize * pxScale);

  // Obsidian sky beyond image borders
  if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
    outColor = vec4(0.0275, 0.0353, 0.0510, 1.0);
    return;
  }

  vec3 rgb = texture(u_sky, uv).rgb;

  // Sample per-tile reveal progress with subtle 1-2px feathering between tiles
  vec2 cellPos = uv * u_gridSize;
  vec2 cellIdx = floor(cellPos);
  vec2 cellFrac = fract(cellPos);
  vec2 centerUv = (cellIdx + 0.5) / u_gridSize;

  vec4 meta = texture(u_reveal, centerUv);
  float rev = meta.r;
  float downloading = meta.g;

  // Gentle edge feather with neighboring cells so revealed regions merge organically
  vec2 texel = 1.0 / u_gridSize;
  float feather = 0.06;
  if (cellFrac.x < feather && cellIdx.x > 0.0) {
    float nb = texture(u_reveal, centerUv - vec2(texel.x, 0.0)).r;
    rev = mix(nb, rev, smoothstep(0.0, feather, cellFrac.x) * 0.5 + 0.5);
  } else if (cellFrac.x > 1.0 - feather && cellIdx.x < u_gridSize.x - 1.0) {
    float nb = texture(u_reveal, centerUv + vec2(texel.x, 0.0)).r;
    rev = mix(rev, nb, smoothstep(1.0 - feather, 1.0, cellFrac.x) * 0.5);
  }
  if (cellFrac.y < feather && cellIdx.y > 0.0) {
    float nb = texture(u_reveal, centerUv - vec2(0.0, texel.y)).r;
    rev = mix(nb, rev, smoothstep(0.0, feather, cellFrac.y) * 0.5 + 0.5);
  } else if (cellFrac.y > 1.0 - feather && cellIdx.y < u_gridSize.y - 1.0) {
    float nb = texture(u_reveal, centerUv + vec2(0.0, texel.y)).r;
    rev = mix(rev, nb, smoothstep(1.0 - feather, 1.0, cellFrac.y) * 0.5);
  }

  // Astra's exact resting low-saturation vs vivid high-saturation shader grading
  float lum = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
  vec3 resting = mix(vec3(lum), rgb, 0.22) * 0.83;
  vec3 revealed = mix(vec3(lum), rgb, 1.22);

  // Subtle warm lift while a tile is actively downloading/scanning
  float effectiveRev = clamp(rev + downloading * 0.18, 0.0, 1.0);
  vec3 color = mix(resting, revealed, effectiveRev);

  // Photographic highlight roll-off
  color = color / (1.0 + 0.08 * max(color - 0.85, 0.0));

  outColor = vec4(color, 1.0);
}`;

function initRenderer() {
  const gl = skyCanvas.getContext('webgl2', {
    alpha: false,
    antialias: false,
    depth: false,
    stencil: false,
    powerPreference: 'high-performance',
  });

  if (gl) {
    const vs = compileShader(gl, gl.VERTEX_SHADER, VERT_SRC);
    const fs = compileShader(gl, gl.FRAGMENT_SHADER, FRAG_SRC);
    if (vs && fs) {
      const prog = gl.createProgram();
      gl.attachShader(prog, vs);
      gl.attachShader(prog, fs);
      gl.linkProgram(prog);
      if (gl.getProgramParameter(prog, gl.LINK_STATUS)) {
        renderer.mode = 'webgl2';
        renderer.gl = gl;
        renderer.program = prog;
        renderer.uniforms = {
          u_sky: gl.getUniformLocation(prog, 'u_sky'),
          u_reveal: gl.getUniformLocation(prog, 'u_reveal'),
          u_viewport: gl.getUniformLocation(prog, 'u_viewport'),
          u_imgSize: gl.getUniformLocation(prog, 'u_imgSize'),
          u_camCenter: gl.getUniformLocation(prog, 'u_camCenter'),
          u_camScale: gl.getUniformLocation(prog, 'u_camScale'),
          u_gridSize: gl.getUniformLocation(prog, 'u_gridSize'),
        };

        // Create reveal texture (20 x 22 RGBA8, NEAREST so cell metadata stays crisp)
        renderer.revealTex = gl.createTexture();
        gl.activeTexture(gl.TEXTURE1);
        gl.bindTexture(gl.TEXTURE_2D, renderer.revealTex);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
        gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
        gl.texImage2D(
          gl.TEXTURE_2D, 0, gl.RGBA, GRID_COLS, GRID_ROWS, 0,
          gl.RGBA, gl.UNSIGNED_BYTE, renderer.revealBytes
        );
        return;
      }
    }
  }

  // Fallback to Canvas2D if WebGL2 unavailable
  renderer.mode = '2d';
  renderer.fallbackCtx = skyCanvas.getContext('2d');
}

function compileShader(gl, type, src) {
  const s = gl.createShader(type);
  gl.shaderSource(s, src);
  gl.compileShader(s);
  if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
    console.error('Shader error:', gl.getShaderInfoLog(s));
    gl.deleteShader(s);
    return null;
  }
  return s;
}

function uploadSkyImage(img) {
  state.skyImg = img;
  state.imgWidth = img.width;
  state.imgHeight = img.height;
  state.imageLoaded = true;

  if (renderer.mode === 'webgl2') {
    const gl = renderer.gl;
    renderer.skyTex = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, renderer.skyTex);
    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, false);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
    gl.generateMipmap(gl.TEXTURE_2D);
  } else {
    renderer.fallbackImg = img;
  }
  requestRender();
}

// ---------------------------------------------------------------------------
// Single World-to-Screen Camera Transform
// ---------------------------------------------------------------------------
function getPxScale() {
  const baseScale = Math.max(state.vw / state.imgWidth, state.vh / state.imgHeight);
  return baseScale * state.cam.scale;
}

function worldToScreen(u, v) {
  const pxScale = getPxScale();
  const sx = state.vw * 0.5 + (u - state.cam.u) * state.imgWidth * pxScale;
  const sy = state.vh * 0.5 + (v - state.cam.v) * state.imgHeight * pxScale;
  return { x: sx, y: sy };
}

function screenToWorld(sx, sy) {
  const pxScale = getPxScale();
  const u = state.cam.u + (sx - state.vw * 0.5) / (state.imgWidth * pxScale);
  const v = state.cam.v + (sy - state.vh * 0.5) / (state.imgHeight * pxScale);
  return { u, v };
}

function clampCamera() {
  state.cam.scale = Math.max(state.cam.minScale, Math.min(state.cam.maxScale, state.cam.scale));
  const pxScale = getPxScale();
  const imgWpx = Math.max(1, state.imgWidth * pxScale);
  const imgHpx = Math.max(1, state.imgHeight * pxScale);
  const halfU = (state.vw * 0.5) / imgWpx;
  const halfV = (state.vh * 0.5) / imgHpx;

  // Pixel-accurate overscroll margins so users can pan the full Milky Way clear of the bottom HUD/dock
  const hudRect = hudEl ? hudEl.getBoundingClientRect() : null;
  const hudH = (hudRect && hudRect.height > 20) ? hudRect.height : (state.vw <= 640 ? 175 : 138);
  const topMarginPx = state.vw <= 640 ? 34 : 24;
  const bottomMarginPx = Math.min(state.vh * 0.45, hudH + 38);
  const sideMarginPx = Math.min(state.vw * 0.16, 68);

  const padSideU = sideMarginPx / imgWpx;
  const padTopV = topMarginPx / imgHpx;
  const padBottomV = bottomMarginPx / imgHpx;

  const minU = halfU - padSideU;
  const maxU = 1.0 - halfU + padSideU;
  if (minU >= maxU) {
    state.cam.u = 0.5;
  } else {
    state.cam.u = Math.max(minU, Math.min(maxU, state.cam.u));
  }

  const minV = halfV - padTopV;
  const maxV = 1.0 - halfV + padBottomV;
  if (minV >= maxV) {
    // Even when zoomed all the way out, let the user shift vertically so the lower edge clears the bottom dock
    const shiftDown = Math.max(0, (bottomMarginPx - topMarginPx) * 0.5) / imgHpx;
    state.cam.v = Math.max(0.5 - padTopV * 0.5, Math.min(0.5 + shiftDown + padBottomV * 0.65, state.cam.v));
  } else {
    state.cam.v = Math.max(minV, Math.min(maxV, state.cam.v));
  }
}

function animateCameraTo(targetU, targetV, targetScale, duration = 700) {
  if (prefersReducedMotion) {
    state.cam.u = targetU;
    state.cam.v = targetV;
    state.cam.scale = targetScale;
    clampCamera();
    requestRender();
    return;
  }
  state.camAnim = {
    fromU: state.cam.u,
    fromV: state.cam.v,
    fromScale: state.cam.scale,
    toU: targetU,
    toV: targetV,
    toScale: Math.max(state.cam.minScale, Math.min(state.cam.maxScale, targetScale)),
    start: performance.now(),
    duration,
  };
  requestRender();
}

// ---------------------------------------------------------------------------
// Caption & Toast Helpers
// ---------------------------------------------------------------------------
let captionTimer = null;
function showCaption(text, durationMs = 3400) {
  skyCaption.textContent = text;
  skyCaption.classList.add('visible');
  clearTimeout(captionTimer);
  captionTimer = setTimeout(() => {
    skyCaption.classList.remove('visible');
  }, durationMs);
}

// ---------------------------------------------------------------------------
// Reveal Texture & Scan State Management
// ---------------------------------------------------------------------------
function smoothstep(edge0, edge1, x) {
  const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)));
  return t * t * (3 - 2 * t);
}

function formatDurationShort(sec) {
  if (!Number.isFinite(sec) || sec < 0.05) return '<0.1s';
  if (sec < 60) return `${sec < 10 ? sec.toFixed(1) : Math.round(sec)}s`;
  const m = Math.floor(sec / 60);
  const s = Math.round(sec % 60);
  return s > 0 ? `${m}m ${s}s` : `${m}m`;
}

function getUnscannedPlanetTiles() {
  const unscannedRoman = [];
  const unscannedOther = [];
  for (let gy = 0; gy < GRID_ROWS; gy++) {
    for (let gx = 0; gx < GRID_COLS; gx++) {
      const key = `${gx},${gy}`;
      if (state.scannedTilesMap[key]) continue;
      if (isPlanetSurveyedCell(gx, gy)) unscannedRoman.push({ gx, gy, isRoman: true });
      else unscannedOther.push({ gx, gy, isRoman: false });
    }
  }
  return { unscannedRoman, unscannedOther };
}

function computeBatchEta(count) {
  const t = state.config.timings || { romanTileAvgSec: 0.72, singleEpochCheckAvgSec: 0.14 };
  const { unscannedRoman, unscannedOther } = getUnscannedPlanetTiles();
  const avail = unscannedRoman.length + unscannedOther.length;
  const n = Math.min(count, Math.max(1, avail));
  const nRoman = Math.min(n, unscannedRoman.length);
  const nOther = Math.max(0, n - nRoman);
  const estSec = nRoman * Number(t.romanTileAvgSec || 0.72) + nOther * Number(t.singleEpochCheckAvgSec || 0.14);
  return { n, nRoman, nOther, estSec, avail };
}

async function runRandomPlanetTileBatch(count) {
  if (state.planetBatchRunning) {
    state.planetBatchStopRequested = true;
    return;
  }
  if (state.planetBatchSyncing) return;
  state.planetBatchSyncing = true;
  // Always sync the latest community inventory first to avoid double-scanning recently merged sectors!
  try {
    showCaption('Syncing latest community inventory from GitHub…', 1800);
    const syncResp = await fetch('/api/inventory/sync', { method: 'POST' });
    if (syncResp.ok) {
      const syncData = await syncResp.json();
      if ((syncData?.newSectorsFound?.length || 0) > 0 || syncData?.status === 'updated') {
        const cfgResp = await fetch('/api/config');
        if (cfgResp.ok) {
          const freshCfg = await cfgResp.json();
          state.config = freshCfg;
          if (freshCfg.scannedTiles) state.scannedTilesMap = { ...freshCfg.scannedTiles };
        }
      }
    }
  } catch {
    // Graceful offline fallback to local inventory
  } finally {
    state.planetBatchSyncing = false;
  }

  const { unscannedRoman, unscannedOther } = getUnscannedPlanetTiles();
  const totalAvail = unscannedRoman.length + unscannedOther.length;
  if (totalAvail === 0) {
    showCaption('Network is up to date (à jour) with all released Roman tiles! Click any Roman tile to re-scan or inspect.', 4800);
    return;
  }
  if (totalAvail < count) {
    showCaption(`Only ${totalAvail} unscanned tile${totalAvail === 1 ? '' : 's'} left — running shorter ${totalAvail}-tile scan.`, 3200);
  }

  // Shuffle helper (Fisher-Yates)
  const shuffle = (arr) => {
    for (let i = arr.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [arr[i], arr[j]] = [arr[j], arr[i]];
    }
    return arr;
  };
  shuffle(unscannedRoman);
  shuffle(unscannedOther);

  // Pick random unscanned tiles (include random unscanned Roman tiles first if any, plus random unscanned sky tiles)
  const pool = [...unscannedRoman, ...unscannedOther];
  const targets = pool.slice(0, Math.min(count, pool.length));

  state.planetBatchRunning = true;
  state.planetBatchStopRequested = false;
  state.planetBatchDone = 0;
  state.planetBatchTotal = targets.length;
  updateHud();

  let romanHits = 0;
  let totalElapsed = 0;
  let succeededCount = 0;
  let failedCount = 0;

  for (const tgt of targets) {
    if (state.planetBatchStopRequested || state.appMode !== 'planets') break;
    state.activeBatchTile = { gx: tgt.gx, gy: tgt.gy, startedAt: performance.now() };
    const uC = (tgt.gx + 0.5) / GRID_COLS;
    const vC = (tgt.gy + 0.5) / GRID_ROWS;
    animateCameraTo(uC, vC, Math.max(state.cam.scale, 1.35), targets.length === 1 ? 520 : 280);
    requestRender();

    const cell = state.cells[tgt.gy * GRID_COLS + tgt.gx];
    let tileOk = false;
    try {
      const resp = await fetch('/api/planets/scan-tile', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ gx: tgt.gx, gy: tgt.gy, stars: Number(cell?.stars || 0) }),
      });
      if (resp.ok) {
        const data = await resp.json();
        state.scannedTilesMap[`${tgt.gx},${tgt.gy}`] = data.tile;
        if (data.timings) state.config.timings = data.timings;
        if (data.summary) state.config.discoverySummary = data.summary;
        totalElapsed += Number(data.tile?.elapsedSec || 0);
        if (data.tile?.status === 'roman_multi_epoch') romanHits += 1;
        succeededCount += 1;
        tileOk = true;
      } else {
        failedCount += 1;
      }
    } catch {
      failedCount += 1;
    }

    if (tileOk) state.planetBatchDone += 1;
    renderer.revealDirty = true;
    updateHud();
    requestRender();

    // Brief human-readable beat between tiles during multi-tile batches
    if (targets.length > 1 && (succeededCount + failedCount) < targets.length && !state.planetBatchStopRequested) {
      await new Promise((r) => setTimeout(r, 180));
    }
  }

  const doneCount = succeededCount;
  const lastTarget = targets[Math.max(0, doneCount - 1)];
  state.planetBatchRunning = false;
  state.planetBatchStopRequested = false;
  state.activeBatchTile = null;
  updateHud();
  requestRender();
  if (state.discoveriesOpen) refreshDiscoveriesLedger();

  // If user ran 1 single random tile and it was a Roman multi-epoch tile, offer immediate view or show crisp summary
  if (doneCount === 0 && failedCount > 0) {
    showCaption(`Tile scan unavailable (${failedCount} failed — check local Roman archives or Rust binary).`, 5200);
  } else if (doneCount === 1 && lastTarget) {
    const rec = state.scannedTilesMap[`${lastTarget.gx},${lastTarget.gy}`];
    if (rec?.status === 'roman_multi_epoch') {
      showCaption(`✓ Roman tile (${lastTarget.gx + 1}, ${lastTarget.gy + 1}) analyzed in ${rec.elapsedSec.toFixed(2)}s · ${rec.candidatesFound} candidates · ${rec.confirmedWins || 0} confirmed. Click tile to inspect.`, 5200);
    } else if (rec) {
      showCaption(`Tile (${lastTarget.gx + 1}, ${lastTarget.gy + 1}) checked in ${rec.elapsedSec.toFixed(2)}s · 1 epoch on disk (0 detections) · Logged to DB.`, 4600);
    }
  } else if (doneCount > 1) {
    const failNote = failedCount > 0 ? ` · ${failedCount} failed` : '';
    showCaption(`✓ Batch finished: ${doneCount} random tiles checked in ${formatDurationShort(totalElapsed)} (${romanHits} Roman multi-epoch · ${doneCount - romanHits} single-epoch logged${failNote}).`, 5200);
  }
}

async function openDiscoveriesLedger() {
  closeInspectors();
  closeSkyMenu();
  if (state.planetOpen) closePlanetSheet();
  state.discoveriesOpen = true;
  discoveriesSheet?.classList.add('open');
  if (!state.showDiscoveriesOnSky) {
    state.showDiscoveriesOnSky = true;
    syncDiscoveriesToggleUi();
  }
  await refreshDiscoveriesLedger();
  requestRender();
}

function closeDiscoveriesLedger() {
  state.discoveriesOpen = false;
  discoveriesSheet?.classList.remove('open');
}

function syncDiscoveriesToggleUi() {
  if (btnToggleDiscoveries) {
    btnToggleDiscoveries.classList.toggle('active', state.showDiscoveriesOnSky);
    btnToggleDiscoveries.setAttribute('aria-pressed', String(state.showDiscoveriesOnSky));
  }
  if (discoveriesToggleCount) {
    const visible = getSkyOverlayDiscoveries();
    const sum = state.discoveriesData?.summary || state.config.discoverySummary || {};
    const gcH = sum.groupCountsHigh || sum.groupCounts || {};
    const gcM = sum.groupCountsMedium || {};
    const gcL = sum.groupCountsLow || {};
    const activeType = state.skyDiscoveryType || 'planet_or_lens';
    const fallbackCount = (gcH[activeType] || 0) + (gcM[activeType] || 0) + (gcL[activeType] || 0);
    const n = state.discoveriesData ? visible.length : fallbackCount;
    discoveriesToggleCount.textContent = String(n);
    discoveriesToggleCount.hidden = !state.discoveriesData && n <= 0;
  }
  renderSkyTypeControls();
}

const SKY_DISCOVERY_TYPES = [
  { id: 'planet_or_lens', label: 'Planets & Lenses', icon: '✦' },
  { id: 'solar_system_mover', label: 'Asteroids', icon: '☄' },
  { id: 'explosion_transient', label: 'Transients', icon: '✴' },
  { id: 'stellar_flare', label: 'Flares', icon: '✧' },
  { id: 'eclipsing_binary', label: 'Eclipsing Binaries', icon: '◎' },
  { id: 'pulsating_rotating_variable', label: 'Variable Stars', icon: '•' },
  { id: 'unexplained_signal', label: 'Unexplained', icon: '◈' },
];

function selectSkyDiscoveryType(typeId) {
  state.skyDiscoveryType = typeId;
  state.discoveriesFilter = typeId;
  if (!state.showDiscoveriesOnSky) state.showDiscoveriesOnSky = true;
  renderDiscoveriesLedger();
  syncDiscoveriesToggleUi();
  renderStaticDock();
  requestRender();
}

function selectSkyConfidenceFilter(conf) {
  state.skyConfidenceFilter = conf;
  if (!state.showDiscoveriesOnSky) state.showDiscoveriesOnSky = true;
  renderDiscoveriesLedger();
  syncDiscoveriesToggleUi();
  renderStaticDock();
  requestRender();
}

function populateTypeSwitcherContainer(container) {
  if (!container) return;
  const s = state.discoveriesData?.summary || state.config.discoverySummary || {};
  const gcH = s.groupCountsHigh || s.groupCounts || {};
  const gcM = s.groupCountsMedium || {};
  const gcL = s.groupCountsLow || {};
  const grpCount = (k) => {
    if (state.skyConfidenceFilter === 'HIGH') return gcH[k] || 0;
    if (state.skyConfidenceFilter === 'MEDIUM') return gcM[k] || 0;
    if (state.skyConfidenceFilter === 'LOW') return gcL[k] || 0;
    return (gcH[k] || 0) + (gcM[k] || 0) + (gcL[k] || 0);
  };

  container.innerHTML = '';
  for (const td of SKY_DISCOVERY_TYPES) {
    const isActive = state.skyDiscoveryType === td.id;
    const b = document.createElement('button');
    b.type = 'button';
    b.className = `static-filter-chip${isActive ? ' active' : ''}`;
    b.textContent = `${td.icon} ${td.label} (${grpCount(td.id)})`;
    b.addEventListener('click', () => selectSkyDiscoveryType(td.id));
    container.appendChild(b);

    // Subtle methodology & publication info button right beside the active discovery type when pins are visible
    if (isActive && state.showDiscoveriesOnSky && ALGORITHM_DOCS[td.id]) {
      const infoBtn = document.createElement('button');
      infoBtn.type = 'button';
      infoBtn.className = 'algo-info-btn';
      infoBtn.title = `How we detect ${td.label} — algorithm & peer-reviewed references`;
      infoBtn.setAttribute('aria-label', `Algorithm and references for ${td.label}`);
      infoBtn.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9.5"/><path d="M12 10.5v5.5M12 7.5h.01"/></svg>';
      infoBtn.addEventListener('click', (e) => {
        e.stopPropagation();
        openAlgorithmModal(td.id);
      });
      container.appendChild(infoBtn);
    }
  }

  const confWrap = document.createElement('div');
  confWrap.className = 'static-conf-row';
  for (const cf of [
    { id: 'all', label: 'All' },
    { id: 'HIGH', label: 'HIGH' },
    { id: 'MEDIUM', label: 'MED' },
    { id: 'LOW', label: 'LOW' },
  ]) {
    const cb = document.createElement('button');
    cb.type = 'button';
    cb.className = `conf-mini-pill${state.skyConfidenceFilter === cf.id ? ' active' : ''}`;
    cb.textContent = cf.label;
    cb.addEventListener('click', () => selectSkyConfidenceFilter(cf.id));
    confWrap.appendChild(cb);
  }
  container.appendChild(confWrap);
}

function renderSkyTypeControls() {
  if (skyTypeBar) {
    const showLocalBar = !IS_STATIC_PAGES && state.showDiscoveriesOnSky;
    skyTypeBar.hidden = !showLocalBar;
    if (showLocalBar) {
      populateTypeSwitcherContainer(skyTypeBar);
    }
  }
}

async function setShowDiscoveriesOnSky(enabled, autoFrame = true) {
  state.showDiscoveriesOnSky = Boolean(enabled);
  syncDiscoveriesToggleUi();
  if (state.showDiscoveriesOnSky && !state.discoveriesData) {
    await refreshDiscoveriesLedger();
  }
  if (state.showDiscoveriesOnSky && autoFrame && state.cam.scale < 1.08) {
    // Frame both the Roman GBTDS Galactic Bulge fields (f1–f6) and Sagittarius A* cleanly!
    const vTarget = state.vw > 820 ? 0.50 : 0.46;
    const sTarget = state.vw > 820 ? 1.0 : 1.08;
    animateCameraTo(0.50, vTarget, sTarget, 680);
  }
  syncDiscoveriesToggleUi();
  renderStaticDock();
  requestRender();
}

async function openDiscoveryDetailFromSky(entry) {
  if (!entry) return;
  closeInspectors();
  closeSkyMenu();
  state.selectedDiscoveryId = entry.id;
  requestRender();

  const openRegionOrFocus = () => {
    if (IS_STATIC_PAGES) {
      state.showDiscoveriesOnSky = true;
      const uv = projectDiscoveryToSkyUv(entry);
      const targetZoom = entry.regionId === 'lmc' ? 6.2 : 18.0;
      animateCameraTo(uv.u, uv.v, Math.max(state.cam.scale, targetZoom), 650);
      syncDiscoveriesToggleUi();
      requestRender();
      return;
    }
    const tGx = entry.tile?.gx ?? (entry.regionId === 'lmc' ? 15 : 10);
    const tGy = entry.tile?.gy ?? (entry.regionId === 'lmc' ? 16 : 17);
    const cell = state.cells[tGy * GRID_COLS + tGx] || { gx: tGx, gy: tGy, stars: 0, sampleCol: 190, sampleRow: 320 };
    if (entry.regionId === 'lmc' && theater.openForRegion) {
      theater.openForRegion('lmc', cell);
    } else {
      theater.openForTile(cell, entry.regionName || 'The heart of the Milky Way');
    }
  };

  try {
    const payload = await fetchDiscoveryDetailJson(entry);
    if (payload?.ok && payload.detail && theater.openStandaloneDetail) {
      const enriched = {
        ...payload.detail,
        friendlyName: payload.detail.friendlyName || entry.name,
        globalId: payload.detail.globalId || entry.globalId || null,
        officialId: payload.detail.officialId || entry.officialId || null,
        officialSource: payload.detail.officialSource || entry.officialSource || null,
        catalogLabel: payload.detail.catalogLabel && !/no catalog match/i.test(payload.detail.catalogLabel)
          ? payload.detail.catalogLabel
          : (entry.catalogLabel || payload.detail.catalogLabel || 'No catalog match yet'),
        reportedBy: payload.detail.reportedBy || payload.detail.contributor || entry.reportedBy || entry.discoveredBy?.host || '',
        sectorPioneer: payload.detail.sectorPioneer || entry.sectorPioneer || null,
        deepenedBy: payload.detail.deepenedBy || entry.deepenedBy || null,
        trustTier: payload.detail.trustTier || entry.trustTier || 'ci_replay_verified',
      };
      const primaryLabel = IS_STATIC_PAGES ? 'Center on Sky Map' : 'Open Full Region Scan →';
      theater.openStandaloneDetail(enriched, openRegionOrFocus, primaryLabel);
      return;
    }
  } catch {
    // fall through
  }
  openRegionOrFocus();
}

async function refreshDiscoveriesLedger() {
  if (!discoveriesBody) return;
  try {
    const data = await fetchAppJson('/api/discoveries');
    if (data) {
      state.discoveriesData = data;
      if (state.discoveriesData.timings) state.config.timings = state.discoveriesData.timings;
      if (state.discoveriesData.summary) state.config.discoverySummary = state.discoveriesData.summary;
      if (state.discoveriesData.scannedTiles) state.scannedTilesMap = { ...state.discoveriesData.scannedTiles };
    }
  } catch {
    // keep cached
  }
  renderDiscoveriesLedger();
  syncDiscoveriesToggleUi();
  renderStaticDock();
  if (state.showDiscoveriesOnSky) requestRender();
}

function renderStaticDock() {
  if (!IS_STATIC_PAGES || !staticDockHeadline || !staticFilterRow) return;
  const inv = state.config.communityInventory || {};
  const s = state.discoveriesData?.summary || state.config.discoverySummary || {};
  const totalEp = Number(inv.totalEpochs ?? 0);
  const availEp = Number(inv.totalAvailableEpochs ?? 14202);
  const covPct = availEp > 0 ? ((totalEp / availEp) * 100).toFixed(1) : '0.0';
  const highN = Number(s.highConfidenceDiscoveries ?? 0);
  const medN = Number(s.mediumConfidenceCount ?? 0);
  const lowN = Number(s.lowConfidenceCount ?? 0);
  const completeSec = Number(inv.completeSectors ?? 0);
  const totalSec = Number(inv.totalSurveySectors ?? 126);
  const starsTracked = Number(inv.totalStarsTracked ?? 1260000);

  staticDockHeadline.textContent = `${totalEp.toLocaleString()} / ${availEp.toLocaleString()} Roman epochs (${covPct}%) · ${highN} HIGH · ${medN} MEDIUM · ${lowN} LOW`;
  if (staticDockSubline) {
    const activeMeta = SKY_DISCOVERY_TYPES.find((x) => x.id === state.skyDiscoveryType) || SKY_DISCOVERY_TYPES[0];
    staticDockSubline.textContent = `Showing ${activeMeta.label} on sky · Switch type below or click any glowing marker to inspect light curves`;
  }

  populateTypeSwitcherContainer(staticFilterRow);
}

async function openAboutModal() {
  closeInspectors();
  closeSkyMenu();
  if (!state.discoveriesData) {
    await refreshDiscoveriesLedger();
  }
  const inv = state.config.communityInventory || {};
  const totalEp = Number(inv.totalEpochs ?? 0);
  const availEp = Number(inv.totalAvailableEpochs ?? 14202);
  const remEp = Math.max(0, availEp - totalEp);
  const benchPct = availEp > 0 ? Math.round((totalEp / availEp) * 1000) / 10 : 0;
  const bulgeTotal = 108 * 35; // 3,780 public Bulge Group-02 F146 exposures
  const lmcFullTotal = 18 * 864; // 15,552 full-depth LMC F146 exposures
  const stsciTotal = bulgeTotal + lmcFullTotal; // 19,332 total public F146 time-series exposures
  const stsciPct = Math.round((totalEp / stsciTotal) * 1000) / 10;
  const bulgeEp = Number.isFinite(inv.bulgeEpochs)
    ? Number(inv.bulgeEpochs)
    : (Array.isArray(inv.sectors)
        ? inv.sectors.filter((x) => String(x.sectorId || '').startsWith('gbtds_')).reduce((a, x) => a + Number(x.epochsCount || 0), 0)
        : 0);
  const lmcEp = Number.isFinite(inv.lmcEpochs)
    ? Number(inv.lmcEpochs)
    : (Array.isArray(inv.sectors)
        ? inv.sectors.filter((x) => String(x.sectorId || '').startsWith('lmc_')).reduce((a, x) => a + Number(x.epochsCount || 0), 0)
        : Math.max(0, totalEp - bulgeEp));
  const bulgeRem = Math.max(0, bulgeTotal - bulgeEp);
  const lmcRem = Math.max(0, lmcFullTotal - lmcEp);
  const flightFrames = 740000;
  const flightPct = Math.round((totalEp / flightFrames) * 10000) / 100;
  const completeSec = Number(inv.completeSectors ?? 0);
  const totalSec = Number(inv.totalSurveySectors ?? 126);

  if (aboutCoverageGrid) {
    aboutCoverageGrid.innerHTML = `
      <div class="cov-card highlight">
        <span class="cov-eyebrow">Community 126-Sector Benchmark</span>
        <span class="cov-pct">${benchPct}%</span>
        <div class="cov-bar"><div class="cov-bar-fill" style="width:${Math.min(100, benchPct)}%"></div></div>
        <span class="cov-detail"><strong>${totalEp.toLocaleString()} / ${availEp.toLocaleString()}</strong> F146 exposures scanned (${completeSec}/${totalSec} sectors at full 35-epoch depth; ${remEp.toLocaleString()} left).</span>
      </div>
      <div class="cov-card">
        <span class="cov-eyebrow">Public STScI S3 F146 Archive</span>
        <span class="cov-pct">${stsciPct}%</span>
        <div class="cov-bar"><div class="cov-bar-fill" style="width:${Math.min(100, stsciPct)}%"></div></div>
        <span class="cov-detail"><strong>${totalEp.toLocaleString()} / ${stsciTotal.toLocaleString()}</strong> total public F146 time-series exposures (Bulge ${bulgeEp.toLocaleString()}/${bulgeTotal.toLocaleString()} + full-depth LMC ${lmcEp.toLocaleString()}/${lmcFullTotal.toLocaleString()}).</span>
      </div>
      <div class="cov-card">
        <span class="cov-eyebrow">5-Year Flight Mission Scale</span>
        <span class="cov-pct">~${flightPct}%</span>
        <div class="cov-bar"><div class="cov-bar-fill" style="width:${Math.max(2, Math.min(100, flightPct))}%"></div></div>
        <span class="cov-detail">Equivalent to ~${flightPct}% of Roman's planned ~${flightFrames.toLocaleString()} flight GBTDS detector frames (~20 PB total mission data).</span>
      </div>
    `;
  }

  if (aboutRemainingText) {
    const remList = Array.isArray(inv.incompleteSectors) ? inv.incompleteSectors : [];
    const incompleteCount = remList.length > 0 ? remList.length : Math.max(0, totalSec - completeSec);
    const listPreview = remList.length > 0
      ? `: ${remList.slice(0, 8).map((r) => `${escapeHtml(r.sectorId)} (${r.epochsCount}/${r.targetEpochs || 35})`).join(', ')}${remList.length > 8 ? '…' : ''}`
      : '';
    const beyondPart = bulgeRem > 0
      ? `Across the public STScI F146 commissioning archive, <strong>${bulgeRem.toLocaleString()} Bulge Group-02 exposures</strong> and <strong>${lmcRem.toLocaleString()} deeper LMC exposures</strong> — plus additional infrared filters (F087–F213) — remain available ahead of Roman's full-season GBTDS science operations.`
      : `Beyond our 126-sector commissioning benchmark, <strong>${lmcRem.toLocaleString()} deeper LMC commissioning exposures</strong> and additional infrared filters (F087–F213) remain available on NASA STScI S3 ahead of Roman's full-season GBTDS science operations.`;
    aboutRemainingText.innerHTML = (incompleteCount > 0 || remEp > 0)
      ? `We have <strong>${incompleteCount} ${incompleteCount === 1 ? 'sector' : 'sectors'}</strong> left to reach 100% of our 126-sector community benchmark (${remEp.toLocaleString()} exposures remaining${listPreview}). ${beyondPart}`
      : `All <strong>${totalSec} / ${totalSec}</strong> sectors of our community benchmark are complete! ${beyondPart}`;
  }

  if (aboutContributorsList) {
    let stats = Array.isArray(inv.contributorStats) ? inv.contributorStats : [];
    if (!stats.length) {
      const m = new Map();
      const ensure = (h) => {
        const clean = String(h || '').trim();
        if (!clean || clean.includes('.local')) return null;
        if (!m.has(clean)) m.set(clean, { handle: clean, sectorsCount: 0, highCount: 0, mediumCount: 0, lowCount: 0, _secs: new Set() });
        return m.get(clean);
      };
      for (const h of Array.isArray(inv.contributors) ? inv.contributors : []) ensure(h);
      for (const sec of Array.isArray(inv.sectors) ? inv.sectors : []) {
        for (const h of Array.isArray(sec.contributors) ? sec.contributors : []) {
          const rec = ensure(h);
          if (rec && sec.sectorId) rec._secs.add(sec.sectorId);
        }
      }
      for (const d of Array.isArray(state.discoveriesData?.discoveries) ? state.discoveriesData.discoveries : []) {
        const rec = ensure(d.reportedBy || d.discoveredBy?.host);
        if (!rec) continue;
        if (d.archiveName) rec._secs.add(d.archiveName);
        const c = String(d.confidence || '').toUpperCase();
        if (c === 'HIGH') rec.highCount++;
        else if (c === 'MEDIUM') rec.mediumCount++;
        else if (c === 'LOW') rec.lowCount++;
      }
      stats = [...m.values()]
        .map((r) => ({ ...r, sectorsCount: r._secs.size }))
        .sort((a, b) => b.highCount - a.highCount || b.sectorsCount - a.sectorsCount || a.handle.localeCompare(b.handle));
    }
    aboutContributorsList.innerHTML = stats.length
      ? stats.map((c) => {
          const safe = /^[A-Za-z0-9_-]{1,39}$/.test(c.handle);
          const href = safe ? `https://github.com/${encodeURIComponent(c.handle)}` : 'https://github.com/kkollsga/roman-star-analyzer';
          const verSec = Number(c.verifiedSectors ?? c.sectorsCount ?? 0);
          const pioSec = Number(c.pioneerSectors ?? 0);
          const verEp = Number(c.verifiedEpochs ?? 0);
          const secLabel = `${verSec} verified ${verSec === 1 ? 'sector' : 'sectors'}`;
          const pioneerPart = Number.isFinite(c.pioneerSectors) ? ` (${pioSec} first-to-scan)` : '';
          const epochsPart = verEp > 0 ? ` · ${verEp.toLocaleString()} epochs` : '';
          return `
            <a class="contrib-card" href="${href}" target="_blank" rel="noopener noreferrer">
              <span class="contrib-handle">@${escapeHtml(c.handle)} ↗</span>
              <span class="contrib-meta">${secLabel}${pioneerPart}${epochsPart} · ${c.highCount} HIGH · ${c.mediumCount} MED · ${c.lowCount} LOW</span>
            </a>
          `;
        }).join('')
      : '<p class="about-note">Verified contributor counts will appear once community inventory loads.</p>';
  }

  if (aboutBackdrop) aboutBackdrop.hidden = false;
}

function closeAboutModal() {
  if (aboutBackdrop) aboutBackdrop.hidden = true;
}

function renderAlgorithmModal(typeId) {
  const key = ALGORITHM_DOCS[typeId] ? typeId : 'planet_or_lens';
  const doc = ALGORITHM_DOCS[key];
  if (!doc) return;

  if (algoTypeTabs) {
    algoTypeTabs.innerHTML = '';
    for (const td of SKY_DISCOVERY_TYPES) {
      const tb = document.createElement('button');
      tb.type = 'button';
      tb.role = 'tab';
      const active = td.id === key;
      tb.className = `static-filter-chip${active ? ' active' : ''}`;
      tb.setAttribute('aria-selected', String(active));
      tb.textContent = `${td.icon} ${td.label}`;
      tb.addEventListener('click', () => renderAlgorithmModal(td.id));
      algoTypeTabs.appendChild(tb);
    }
  }

  if (algoKicker) algoKicker.textContent = `${doc.icon} ${doc.kicker}`;
  if (algoTitle) algoTitle.textContent = doc.title;
  if (algoSummary) algoSummary.textContent = doc.summary;
  if (algoSteps) {
    algoSteps.innerHTML = doc.steps.map((s) => `<li>${escapeHtml(s)}</li>`).join('');
  }
  if (algoVetoes) {
    algoVetoes.innerHTML = doc.vetoes
      .map((v) => `<li><span class="algo-veto-code">${escapeHtml(v.code)}</span> ${escapeHtml(v.desc)}</li>`)
      .join('');
  }
  if (algoConfidence) algoConfidence.textContent = doc.confidence;
  if (algoModules) {
    const mods = Array.isArray(doc.sourceModules) ? doc.sourceModules : [];
    algoModules.innerHTML = mods.length
      ? `<span class="algo-mod-lbl">Code modules:</span> ${mods
          .map(
            (m) =>
              `<a class="algo-mod-chip" href="https://github.com/kkollsga/roman-star-analyzer/blob/main/${encodeURI(m)}" target="_blank" rel="noopener noreferrer">${escapeHtml(m)} ↗</a>`
          )
          .join('')}`
      : '';
  }
  if (algoRefs) {
    algoRefs.innerHTML = doc.references
      .map(
        (r) =>
          `<li>${escapeHtml(r.citation)} <a class="algo-ref-link" href="${escapeHtml(r.url)}" target="_blank" rel="noopener noreferrer">${escapeHtml(r.label)} ↗</a></li>`
      )
      .join('');
  }
  if (algoDocLink) algoDocLink.href = doc.docUrl || ALGORITHM_OVERVIEW_DOC_URL;
  if (algoHubLink) algoHubLink.href = ALGORITHM_OVERVIEW_DOC_URL;
}

function openAlgorithmModal(typeId = null) {
  if (!algoBackdrop) return;
  closeInspectors();
  closeSkyMenu();
  if (aboutBackdrop && !aboutBackdrop.hidden) closeAboutModal();
  const targetType = typeId && ALGORITHM_DOCS[typeId]
    ? typeId
    : (ALGORITHM_DOCS[state.skyDiscoveryType] ? state.skyDiscoveryType : 'planet_or_lens');
  renderAlgorithmModal(targetType);
  algoBackdrop.hidden = false;
}

function closeAlgorithmModal() {
  if (algoBackdrop) algoBackdrop.hidden = true;
}

function formatIsoShort(iso) {
  if (!iso) return '—';
  try {
    const d = new Date(iso);
    return d.toLocaleString(undefined, { month: 'short', day: 'numeric', year: 'numeric', hour: '2-digit', minute: '2-digit' });
  } catch {
    return String(iso).slice(0, 16);
  }
}

const DISCOVERY_GROUP_META = {
  planet_or_lens: { label: 'Planets & Lenses', short: 'Planet / Lens', cls: 'cand' },
  solar_system_mover: { label: 'Asteroids', short: 'Mover', cls: 'mover' },
  explosion_transient: { label: 'Supernovae & Transients', short: 'Explosion', cls: 'transient' },
  stellar_flare: { label: 'Flares', short: 'Flare', cls: 'flare' },
  eclipsing_binary: { label: 'Eclipsing Binaries', short: 'Binary', cls: 'binary' },
  pulsating_rotating_variable: { label: 'Variables', short: 'Variable', cls: 'variable' },
  unexplained_signal: { label: 'Unexplained', short: 'Unexplained', cls: 'unexplained' },
};

const EVIDENCE_BADGE_LABELS = {
  TRANSIT_DIP: 'Transit Dip',
  BINARY_CAUSTIC: 'Binary Caustic',
  COMPACT_SINGLE_LENS: 'Compact Lens',
  MOVING_TRACK_ADES: 'Moving Track · ADES',
  NEW_SOURCE_TRANSIENT: 'New Source',
  ERUPTIVE_OUTBURST: 'Eruptive Outburst',
  FRED_STELLAR_FLARE: 'FRED Flare',
  DEEP_ECLIPSE: 'Deep Eclipse',
  PSF_BLENDED_ECLIPSE: 'PSF Blended Eclipse',
  PERIODIC_WAVE: 'Periodic Wave',
  SMOOTH_DRIFT_VARIABLE: 'Smooth Drift',
  UNCLASSIFIED_DIMMING: 'Unexplained Dimming',
  UNCLASSIFIED_BRIGHTENING: 'Unexplained Brightening',
};

const NOVELTY_LABELS = {
  CONFIRMED_EXOPLANET_REDETECTED: '★ Confirmed Exoplanet',
  KNOWN_PLANET_HOST_NEARBY: 'Nearby Planet Host',
  KNOWN_MPC_MOVER: '✓ Known Asteroid',
  KNOWN_TNS_TRANSIENT: '✓ Known TNS Transient',
  KNOWN_VARIABLE: '✓ Known Variable',
  NOVEL_CANDIDATE: '✦ Novel Candidate',
  NEEDS_FOLLOWUP: 'Needs Follow-Up',
  UNVERIFIED_CATALOG_ERROR: 'Catalog Unchecked',
  UNVERIFIED_CATALOG_SKIPPED: 'Catalog Skipped',
};

const CONFIDENCE_REASON_LABELS = {
  CADENCE_LIMITED_2PT: '2-pt cadence',
  ODD_EVEN_AMBIGUOUS: 'Odd/even check',
  LENS_VS_HARMONIC: 'Lens vs variable',
  INCOMPLETE_BASELINE: 'Partial baseline',
  CROWDED_FIELD: 'Crowded field',
  SINGLE_ECLIPSE_ONLY: 'Single eclipse',
  PARTIAL_ECLIPSE_EDGE: 'Partial eclipse',
  INCOMPLETE_PERIOD: 'Partial period',
  MODERATE_SIGNAL_SNR: 'Moderate SNR',
  MODERATE_MOVER_QUALITY: 'Short/faint arc',
  MODERATE_TRANSIENT_SUPPORT: 'Needs epochs',
  UNRESOLVED_MODEL: 'Model open',
  SPARSE_COVERAGE: 'Sparse (<16 ep)',
  MINIMAL_DETECTIONS_3: '3 detections',
  MISSING_WCS: 'No WCS',
};

function renderDiscoveriesLedger() {
  if (!discoveriesBody) return;
  const data = state.discoveriesData;
  if (!data) {
    discoveriesBody.innerHTML = '<p class="sheet-intro">Loading discovery database…</p>';
    return;
  }

  const s = data.summary || {};
  const gc = s.groupCountsHigh || s.groupCounts || {};
  const gcMed = s.groupCountsMedium || {};
  const gcLow = s.groupCountsLow || {};
  const sys = data.localSystem || {};
  const t = data.timings || {};
  const rawList = Array.isArray(data.discoveries) ? data.discoveries : [];
  const normConf = (d) => {
    const c = String(d.confidence || '').trim().toUpperCase();
    if (c === 'HIGH' || c === 'MEDIUM' || c === 'LOW' || c === 'VETOED' || c === 'INSUFFICIENT') {
      return c;
    }
    return 'LOW';
  };
  const list = rawList.filter((d) => {
    const c = normConf(d);
    return c === 'HIGH' || c === 'MEDIUM' || c === 'LOW';
  });
  const highList = list.filter((d) => normConf(d) === 'HIGH');
  const medList = list.filter((d) => normConf(d) === 'MEDIUM');
  const lowList = list.filter((d) => normConf(d) === 'LOW');

  const filtered = list.filter((d) => {
    const c = normConf(d);
    if (state.discoveriesFilter === 'medium_confidence') return c === 'MEDIUM';
    if (state.discoveriesFilter === 'low_confidence') return c === 'LOW';
    if (state.discoveriesFilter === 'all') return c === 'HIGH';
    if (state.discoveriesFilter === 'local') return Boolean(d.discoveredBy?.isLocalSystem);
    if (state.discoveriesFilter === 'planet_candidate') return c === 'HIGH' && d.tier === 'planet_candidate';
    if (state.discoveriesFilter === 'confirmed_planet') return c === 'HIGH' && d.tier === 'confirmed_planet';
    return (d.discoveryGroup || 'unexplained_signal') === state.discoveriesFilter;
  });

  discoveriesBody.innerHTML = '';

  // Local system identity & measured speed pill (local Explorer only — omitted in static GitHub Pages viewer!)
  if (!IS_STATIC_PAGES) {
    const sysPill = document.createElement('div');
    sysPill.className = 'ledger-system-pill';
    sysPill.innerHTML = `
      <div><strong>This system:</strong> ${escapeHtml(sys.host || 'local')} (${escapeHtml(sys.platform || '')}/${escapeHtml(sys.arch || '')})</div>
      <span>${Number(t.romanTileAvgSec || 0.72).toFixed(2)}s / tile</span>
    `;
    discoveriesBody.appendChild(sysPill);
  }

  // Summary counters (strictly separating HIGH Discoveries, MEDIUM Follow-up, and LOW Watchlist!)
  const statsGrid = document.createElement('div');
  statsGrid.className = 'research-stats-grid';
  statsGrid.innerHTML = `
    <div class="research-stat-box accent">
      <span class="research-stat-val">${s.highConfidenceDiscoveries ?? highList.length}</span>
      <span class="research-stat-lbl">HIGH · Discoveries</span>
    </div>
    <div class="research-stat-box">
      <span class="research-stat-val">${s.mediumConfidenceCount ?? medList.length}</span>
      <span class="research-stat-lbl">MEDIUM · Follow-up</span>
    </div>
    <div class="research-stat-box">
      <span class="research-stat-val">${s.lowConfidenceCount ?? lowList.length}</span>
      <span class="research-stat-lbl">LOW · Needs data</span>
    </div>
  `;
  discoveriesBody.appendChild(statsGrid);

  // Tiles scanned ledger summary (local Explorer only)
  if (!IS_STATIC_PAGES) {
    const tilesNote = document.createElement('div');
    tilesNote.className = 'ledger-system-pill';
    tilesNote.innerHTML = `
      <div><strong>Tiles logged by this system:</strong> ${s.tilesScannedTotal || 0} / 440</div>
      <span>${s.romanTilesScanned || 0} Roman · ${s.singleEpochChecked || 0} single-epoch</span>
    `;
    discoveriesBody.appendChild(tilesNote);
  }

  const fmtGrpCount = (key) => {
    const h = gc[key] || 0;
    const m = gcMed[key] || 0;
    const l = gcLow[key] || 0;
    const parts = [`${h}H`];
    if (m > 0) parts.push(`${m}M`);
    if (l > 0) parts.push(`${l}L`);
    return parts.join('·');
  };

  // 3-Tier Confidence + 7-Group Discovery Filter Chips
  const tabs = document.createElement('div');
  tabs.className = 'ledger-tabs';
  const tabDefs = [
    { id: 'all', label: `HIGH (${highList.length})` },
    { id: 'medium_confidence', label: `MEDIUM Follow-up (${medList.length})` },
    { id: 'low_confidence', label: `LOW Watchlist (${lowList.length})` },
    { id: 'planet_or_lens', label: `Planets & Lenses (${fmtGrpCount('planet_or_lens')})` },
    { id: 'solar_system_mover', label: `Asteroids (${fmtGrpCount('solar_system_mover')})` },
    { id: 'explosion_transient', label: `Supernovae & Transients (${fmtGrpCount('explosion_transient')})` },
    { id: 'stellar_flare', label: `Flares (${fmtGrpCount('stellar_flare')})` },
    { id: 'eclipsing_binary', label: `Eclipsing Binaries (${fmtGrpCount('eclipsing_binary')})` },
    { id: 'pulsating_rotating_variable', label: `Variables (${fmtGrpCount('pulsating_rotating_variable')})` },
    { id: 'unexplained_signal', label: `Unexplained (${fmtGrpCount('unexplained_signal')})` },
    ...(!IS_STATIC_PAGES ? [{ id: 'local', label: `My system (${s.localDiscoveries || 0})` }] : []),
  ];
  for (const td of tabDefs) {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = `ledger-tab${state.discoveriesFilter === td.id ? ' active' : ''}`;
    b.textContent = td.label;
    b.addEventListener('click', () => {
      state.discoveriesFilter = td.id;
      if (SKY_DISCOVERY_TYPES.some((x) => x.id === td.id)) {
        state.skyDiscoveryType = td.id;
      } else if (td.id === 'all') {
        state.skyConfidenceFilter = 'HIGH';
      } else if (td.id === 'medium_confidence') {
        state.skyConfidenceFilter = 'MEDIUM';
      } else if (td.id === 'low_confidence') {
        state.skyConfidenceFilter = 'LOW';
      }
      renderDiscoveriesLedger();
      syncDiscoveriesToggleUi();
      renderStaticDock();
      if (state.showDiscoveriesOnSky) requestRender();
    });
    tabs.appendChild(b);
  }
  discoveriesBody.appendChild(tabs);

  if (filtered.length === 0) {
    const empty = document.createElement('p');
    empty.className = 'sheet-intro';
    empty.textContent = state.discoveriesFilter === 'solar_system_mover'
      ? 'No moving Solar System objects logged yet. Run the new one-pass scan to link asteroids automatically from Roman difference frames.'
      : state.discoveriesFilter === 'explosion_transient'
        ? 'No supernovae, novae, or new-source transients logged yet. Run the new one-pass scan or cross-visit linker to populate this group.'
        : 'No matching entries in this discovery group yet.';
    discoveriesBody.appendChild(empty);
    return;
  }

  for (const entry of filtered) {
    const btn = document.createElement('button');
    btn.type = 'button';
    const grpKey = entry.discoveryGroup || 'unexplained_signal';
    const grpMeta = DISCOVERY_GROUP_META[grpKey] || DISCOVERY_GROUP_META.unexplained_signal;
    const isWin = entry.tier === 'confirmed_planet' || entry.tier === 'known_system_redetected';
    const conf = normConf(entry);
    btn.className = `ledger-entry ${isWin ? 'win' : grpMeta.cls}`;
    const evidenceText = EVIDENCE_BADGE_LABELS[entry.evidenceBadge] || grpMeta.short;
    const noveltyText = entry.officialId
      ? `✓ ${entry.officialSource || 'Catalog'}`
      : (NOVELTY_LABELS[entry.noveltyStatus] || (isWin ? '✓ Known' : '✦ Candidate'));
    const reasons = Array.isArray(entry.confidenceReasons) ? entry.confidenceReasons : [];
    const reasonText = reasons.length > 0
      ? reasons.slice(0, 2).map((r) => CONFIDENCE_REASON_LABELS[r] || r).join(' · ')
      : '';
    const confPill = conf === 'HIGH'
      ? `<span class="ledger-pill">HIGH CONF</span>`
      : conf === 'MEDIUM'
        ? `<span class="ledger-pill">${escapeHtml(`MEDIUM · ${reasonText || 'Follow-up'}`)}</span>`
        : `<span class="ledger-pill">${escapeHtml(`LOW · ${reasonText || `${entry.epochCount || 0}/16 ep · Needs data`}`)}</span>`;
    const isMover = grpKey === 'solar_system_mover' || entry.tier === 'solar_system_mover';
    const regimePill = isMover && entry.orbitalRegime
      ? `<span class="ledger-pill regime">${escapeHtml(entry.orbitalRegime)}</span>`
      : '';
    const threatText = isMover && entry.threatClass ? String(entry.threatClass) : '';
    const threatCls = /pha|hazard/i.test(threatText)
      ? 'threat-hazard'
      : /unassessed/i.test(threatText)
        ? 'threat-neutral'
        : /watch|follow/i.test(threatText)
          ? 'threat-watch'
          : /\b(non-neo|safe)\b/i.test(threatText)
            ? 'threat-safe'
            : 'threat-neutral';
    const threatPill = threatText
      ? `<span class="ledger-pill ${threatCls}">${escapeHtml(threatText)}</span>`
      : '';
    const dir = entry.isDip ? '−' : '+';
    const raStr = Number.isFinite(entry.raDeg) ? entry.raDeg.toFixed(4) : '—';
    const decStr = Number.isFinite(entry.decDeg) ? entry.decDeg.toFixed(4) : '—';
    const isMine = Boolean(entry.discoveredBy?.isLocalSystem);
    const fluxStr = Number.isFinite(entry.fluxChangePct) ? `${dir}${entry.fluxChangePct}% · ` : '';
    const spanStr = Number.isFinite(entry.spanHours) ? ` (${entry.spanHours}h)` : '';
    const reporter = String(entry.reportedBy || entry.discoveredBy?.host || 'contributor').trim();
    const sectorPioneer = String(entry.sectorPioneer || '').trim();
    const deepenedBy = String(entry.deepenedBy || '').trim();
    const formatHandleLink = (handle) => (/^[A-Za-z0-9_-]{1,39}$/.test(handle)
      ? `<a class="ledger-reported-link" href="https://github.com/${encodeURIComponent(handle)}" target="_blank" rel="noopener noreferrer">@${escapeHtml(handle)}</a>`
      : `<strong>${escapeHtml(handle)}</strong>`);
    let reporterHtml;
    if (isMine && !IS_STATIC_PAGES) {
      reporterHtml = '<span class="ledger-local-tag">● Reported by this system</span>';
    } else if (deepenedBy && deepenedBy !== reporter) {
      reporterHtml = `First detected by ${formatHandleLink(reporter)} · Deepened by ${formatHandleLink(deepenedBy)}`;
    } else if (sectorPioneer && sectorPioneer !== reporter) {
      reporterHtml = `Reported by ${formatHandleLink(reporter)} · Sector pioneered by ${formatHandleLink(sectorPioneer)}`;
    } else {
      reporterHtml = `Reported by ${formatHandleLink(reporter)}`;
    }
    btn.innerHTML = `
      <div class="ledger-entry-top">
        <span class="ledger-entry-name">${escapeHtml(entry.name)}</span>
        <span class="ledger-badge ${isWin ? 'win' : grpMeta.cls}">${escapeHtml(grpMeta.short)}</span>
      </div>
      <div class="ledger-pills-row">
        <span class="ledger-pill evidence">${escapeHtml(evidenceText)}</span>
        <span class="ledger-pill novelty ${isWin ? 'win' : ''}">${escapeHtml(noveltyText)}</span>
        ${regimePill}
        ${threatPill}
        ${confPill}
      </div>
      <div class="ledger-entry-meta">
        ${fluxStr}${entry.epochCount || 0} epochs${spanStr} · RA ${raStr}°, Dec ${decStr}° · ${escapeHtml(entry.regionName || '')}
      </div>
      <div class="ledger-entry-prov">
        <span>${reporterHtml}</span>
        <span>${entry.trustTier === 'consensus_verified' ? '✓ Consensus' : escapeHtml(formatIsoShort(entry.discoveredAt))}</span>
      </div>
    `;
    btn.querySelectorAll('a.ledger-reported-link').forEach((a) => {
      a.addEventListener('click', (ev) => ev.stopPropagation());
    });
    btn.addEventListener('click', () => {
      closeDiscoveriesLedger();
      openDiscoveryDetailFromSky(entry);
    });
    discoveriesBody.appendChild(btn);
  }
}

function isPlanetSurveyedCell(gx, gy) {
  const tiles = state.config.planetSurveyedTiles;
  if (Array.isArray(tiles) && tiles.length > 0) {
    return tiles.some((t) => t.gx === gx && t.gy === gy);
  }
  const box = state.config.planetSurveyedBox || { gxMin: 10, gxMax: 10, gyMin: 17, gyMax: 17 };
  return gx >= box.gxMin && gx <= box.gxMax && gy >= box.gyMin && gy <= box.gyMax;
}

function getPlanetSurveyedCellCount() {
  const tiles = state.config.planetSurveyedTiles;
  if (Array.isArray(tiles) && tiles.length > 0) {
    return tiles.length;
  }
  const box = state.config.planetSurveyedBox || { gxMin: 10, gxMax: 10, gyMin: 17, gyMax: 17 };
  return Math.max(0, (box.gxMax - box.gxMin + 1) * (box.gyMax - box.gyMin + 1));
}

function setAppMode(nextMode) {
  if (state.appMode === nextMode) return;
  state.appMode = nextMode;
  modeBtnStars?.classList.toggle('active', nextMode === 'stars');
  modeBtnStars?.setAttribute('aria-selected', String(nextMode === 'stars'));
  modeBtnPlanets?.classList.toggle('active', nextMode === 'planets');
  modeBtnPlanets?.setAttribute('aria-selected', String(nextMode === 'planets'));
  closeInspectors();
  closeSkyMenu();
  if (state.planetOpen && nextMode === 'planets') closePlanetSheet();

  renderer.revealDirty = true;
  updateHud();
  if (nextMode === 'planets') {
    // Frame the glowing Roman Galactic Bulge surveyed patch surrounded by the low-sat unscanned Milky Way!
    animateCameraTo(0.50, 0.72, 1.15, 650);
    showCaption('Planet Discovery Mode · Unscanned sky dimmed in low saturation. Click the vivid Galactic Bulge patch to scan.', 4600);
  } else {
    showCaption('Star Count Mode · Showing all 69.1 million counted stars.', 2800);
  }
  requestRender();
}

function updateRevealTexture(now) {
  let anyAnimating = false;
  const bytes = renderer.revealBytes;
  const inPlanetMode = state.appMode === 'planets';

  for (let i = 0; i < TOTAL_CELLS; i++) {
    let revByte = 0;
    let dlByte = 0;

    if (inPlanetMode) {
      // Planet Discovery Mode: ONLY tiles with real multi-epoch Roman planet-scan coverage glow in full saturation!
      const gx = i % GRID_COLS;
      const gy = Math.floor(i / GRID_COLS);
      revByte = isPlanetSurveyedCell(gx, gy) ? 255 : 0;
      dlByte = 0;
    } else {
      const start = state.cellRevealStart[i];
      if (start === 0) {
        revByte = 255;
      } else if (start > 0) {
        const dur = prefersReducedMotion ? 1 : state.cellRevealDuration[i];
        const elapsed = now - start;
        if (elapsed >= dur) {
          state.cellRevealStart[i] = 0; // Settled permanently
          revByte = 255;
        } else {
          const p = smoothstep(0, dur, elapsed);
          revByte = Math.round(p * 255);
          anyAnimating = true;
        }
      }
      dlByte = state.cellDownloading[i] ? 255 : 0;
    }

    const off = i * 4;
    if (bytes[off] !== revByte || bytes[off + 1] !== dlByte) {
      bytes[off] = revByte;
      bytes[off + 1] = dlByte;
      renderer.revealDirty = true;
    }
  }

  if (renderer.revealDirty && renderer.mode === 'webgl2') {
    const gl = renderer.gl;
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, renderer.revealTex);
    gl.texSubImage2D(
      gl.TEXTURE_2D, 0, 0, 0, GRID_COLS, GRID_ROWS,
      gl.RGBA, gl.UNSIGNED_BYTE, bytes
    );
    renderer.revealDirty = false;
  }

  return anyAnimating;
}

function resetVisualScanState() {
  state.cellRevealStart.fill(-1);
  state.cellRevealDuration.fill(TILE_BLOOM_MS);
  state.cellDownloading.fill(0);
  state.completedCount = 0;
  state.firstTileSeen = false;
  state.targetStars = 0;
  state.displayedStars = 0;
  state.counterAnimFrom = 0;
  state.activeBurst = null;
  state.pendingBurst = null;
  state.famousUnlockedAt.clear();
  state.selectedTileIdx = null;
  state.highlightedDot = null;
  renderer.revealBytes.fill(0);
  renderer.revealDirty = true;
  closeInspectors();
  updateFamousListDom();
}

function setCounterTarget(newTotal) {
  if (newTotal <= state.targetStars) return;
  state.counterAnimFrom = state.displayedStars;
  state.targetStars = newTotal;
  state.counterAnimStart = performance.now();
}

function unlockFamousStarsInCell(gx, gy, now, instant = false) {
  const u0 = gx / GRID_COLS;
  const u1 = (gx + 1) / GRID_COLS;
  const v0 = gy / GRID_ROWS;
  const v1 = (gy + 1) / GRID_ROWS;

  let newlyDiscovered = null;
  for (const star of state.famousStars) {
    if (state.famousUnlockedAt.has(star.id)) continue;
    if (star.u >= u0 && star.u <= u1 && star.v >= v0 && star.v <= v1) {
      state.famousUnlockedAt.set(star.id, instant ? 0 : now);
      if (!instant && (!newlyDiscovered || star.tier < newlyDiscovered.tier)) {
        newlyDiscovered = star;
      }
    }
  }

  if (newlyDiscovered && now - state.lastLandmarkCaptionAt >= 12000) {
    state.lastLandmarkCaptionAt = now;
    showCaption(`You’ve uncovered ${newlyDiscovered.name}.`, 3200);
  }
}

function ingestCompletedCell(cell, now, instant = false) {
  const idx = cell.gy * GRID_COLS + cell.gx;
  if (idx < 0 || idx >= TOTAL_CELLS) return;

  const wasComplete = state.cellRevealStart[idx] >= 0;
  state.cells[idx] = cell;
  state.cellDownloading[idx] = 0;

  // Gently prime next cell as "downloading" during active scan
  if (!instant && idx + 1 < TOTAL_CELLS && state.cellRevealStart[idx + 1] < 0) {
    state.cellDownloading[idx + 1] = 1;
  }

  if (!wasComplete) {
    state.completedCount += 1;
    if (instant) {
      state.cellRevealStart[idx] = 0;
    } else {
      const isFirst = !state.firstTileSeen && cell.stars > 0;
      if (isFirst) {
        state.firstTileSeen = true;
        state.cellRevealDuration[idx] = FIRST_BLOOM_MS;
        showCaption('Your first stars are coming into view.', 3600);
      } else {
        state.cellRevealDuration[idx] = TILE_BLOOM_MS;
      }
      state.cellRevealStart[idx] = now;
    }

    // Update authoritative total star count (never moves backward)
    const nextStars = state.targetStars + Number(cell.stars || 0);
    if (instant) {
      state.targetStars = nextStars;
      state.displayedStars = nextStars;
    } else {
      setCounterTarget(nextStars);
    }
  }

  // Unlock famous stars inside this tile
  unlockFamousStarsInCell(cell.gx, cell.gy, now, instant);

  // Queue STRICT single-tile brightest-star burst (coalesce to latest non-empty tile)
  if (!instant && Array.isArray(cell.topStars) && cell.topStars.length > 0) {
    if (!state.activeBurst) {
      state.activeBurst = {
        cellIndex: idx,
        gx: cell.gx,
        gy: cell.gy,
        startedAt: now,
        stars: cell.topStars,
      };
    } else {
      // Never crossfade! Keep only the latest completed tile queued for after activeBurst clears.
      state.pendingBurst = {
        cellIndex: idx,
        gx: cell.gx,
        gy: cell.gy,
        stars: cell.topStars,
      };
    }
  }

  requestRender();
}

function loadPresavedInstant() {
  stopActiveScans();
  if (!state.presavedData) return;

  resetVisualScanState();
  const now = performance.now();
  for (const cell of state.presavedData.cells) {
    ingestCompletedCell(cell, now, true);
  }
  // Ensure every single one of the 100 famous stars is unlocked
  for (const star of state.famousStars) {
    if (!state.famousUnlockedAt.has(star.id)) {
      state.famousUnlockedAt.set(star.id, 0);
    }
  }
  state.targetStars = Number(state.presavedData.totalStars || state.targetStars);
  state.displayedStars = state.targetStars;
  state.starDbLoaded = true;
  state.mode = 'complete';
  document.body.classList.remove('is-scanning');

  updateHud();
  updateFamousListDom();
  if (state.planetOpen) renderPlanetSheet();
  requestRender();
}

function startReplayScan() {
  if (IS_STATIC_PAGES) return;
  if (!state.presavedData) return;
  stopActiveScans();
  resetVisualScanState();

  state.mode = 'scanning';
  state.scanKind = 'replay';
  state.replayCursor = 0;
  document.body.classList.add('is-scanning');
  closeSkyMenu();
  updateHud();
  scheduleReplayTick();
}

function scheduleReplayTick() {
  clearTimeout(state.replayTimer);
  if (state.mode !== 'scanning' || state.scanKind !== 'replay') return;

  const cells = state.presavedData.cells;
  if (state.replayCursor >= cells.length) {
    finishScan(state.presavedData.totalStars);
    return;
  }

  const now = performance.now();
  // Reveal 1–2 macro-tiles per 42ms (~15s total cinematic sweep across the galaxy)
  const batch = state.replayCursor < 4 ? 1 : 2;
  for (let b = 0; b < batch && state.replayCursor < cells.length; b++) {
    ingestCompletedCell(cells[state.replayCursor], now, false);
    state.replayCursor += 1;
  }

  updateHud();
  state.replayTimer = setTimeout(scheduleReplayTick, 46);
}

function startLiveRustScan() {
  if (IS_STATIC_PAGES) return;
  stopActiveScans();
  if (!state.config.hasLiveScan) {
    startReplayScan();
    return;
  }

  resetVisualScanState();
  state.mode = 'scanning';
  state.scanKind = 'live';
  document.body.classList.add('is-scanning');
  closeSkyMenu();
  updateHud();

  const sse = new EventSource('/api/scan/live');
  state.sse = sse;

  sse.addEventListener('fallback', () => {
    sse.close();
    state.sse = null;
    startReplayScan();
  });

  sse.addEventListener('tile', (ev) => {
    try {
      const cell = JSON.parse(ev.data);
      ingestCompletedCell(cell, performance.now(), false);
    } catch {
      // Ignore malformed chunk
    }
  });

  sse.addEventListener('complete', (ev) => {
    sse.close();
    state.sse = null;
    let finalStars = state.targetStars;
    try {
      const data = JSON.parse(ev.data);
      if (data.totalStars) finalStars = Number(data.totalStars);
    } catch {
      // keep running total
    }
    finishScan(finalStars);
  });

  sse.addEventListener('error', () => {
    if (state.sse) {
      state.sse.close();
      state.sse = null;
    }
    if (state.completedCount === 0 && state.presavedData) {
      startReplayScan();
    } else if (state.mode === 'scanning') {
      state.mode = 'paused';
      document.body.classList.remove('is-scanning');
      updateHud();
    }
  });
}

function finishScan(finalTotalStars) {
  state.pendingBurst = null;
  state.cellDownloading.fill(0);
  if (finalTotalStars > state.targetStars) {
    setCounterTarget(finalTotalStars);
  }
  for (const star of state.famousStars) {
    if (!state.famousUnlockedAt.has(star.id)) {
      state.famousUnlockedAt.set(star.id, performance.now());
    }
  }
  state.starDbLoaded = true;
  state.mode = 'complete';
  document.body.classList.remove('is-scanning');
  updateFamousListDom();
  updateHud();
  if (state.planetOpen) renderPlanetSheet();

  setTimeout(() => {
    if (state.mode === 'complete') {
      showCaption(`${Math.round(state.targetStars).toLocaleString()} stars. Take a look around.`, 4200);
    }
  }, 600);
  requestRender();
}

function stopActiveScans() {
  clearTimeout(state.replayTimer);
  state.replayTimer = null;
  if (state.sse) {
    state.sse.close();
    state.sse = null;
  }
}

function togglePauseResume() {
  if (state.mode === 'scanning') {
    if (state.scanKind === 'live') {
      // Cancel live stream cleanly and pause where we are
      stopActiveScans();
    } else {
      clearTimeout(state.replayTimer);
    }
    state.mode = 'paused';
    document.body.classList.remove('is-scanning');
    updateHud();
  } else if (state.mode === 'paused') {
    if (state.scanKind === 'replay' && state.presavedData) {
      state.mode = 'scanning';
      document.body.classList.add('is-scanning');
      updateHud();
      scheduleReplayTick();
    } else {
      startLiveRustScan();
    }
  }
}

// ---------------------------------------------------------------------------
// HUD Updates (10 Hz throttled during rapid scans)
// ---------------------------------------------------------------------------
function formatCompactStars(n) {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}K`;
  return String(Math.round(n));
}

function setPrimaryIcon(kind) {
  if (kind === 'play') {
    btnPrimaryIcon.innerHTML = '<polygon points="6 4 20 12 6 20 6 4" fill="currentColor" stroke="none" />';
  } else if (kind === 'pause') {
    btnPrimaryIcon.innerHTML = '<rect x="6" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none" /><rect x="14" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none" />';
  } else if (kind === 'planet') {
    btnPrimaryIcon.innerHTML = '<circle cx="12" cy="12" r="5" /><ellipse cx="12" cy="12" rx="10" ry="3.8" transform="rotate(-22 12 12)" />';
  }
}

function updateHud() {
  if (state.appMode === 'planets') {
    const bulgeReg = (state.config.regions || []).find((r) => r.id === 'milky-way-heart');
    const starsScanned = Number(bulgeReg?.totalStars || 0);
    const coveredCells = getPlanetSurveyedCellCount();
    const checkedLocal = Object.keys(state.scannedTilesMap || {}).length;
    const covPct = ((coveredCells / TOTAL_CELLS) * 100).toFixed(1);
    const missPct = (100 - Number(covPct)).toFixed(1);
    const sum = state.config.discoverySummary || { planetCandidates: 0, confirmedPlanets: 0 };
    const eta = computeBatchEta(state.planetBatchSize);
    const t = state.config.timings || { romanTileAvgSec: 0.72, singleEpochCheckAvgSec: 0.14 };

    hudCountEl.textContent = starsScanned.toLocaleString();
    hudUnitEl.textContent = 'Roman stars scanned';
    hudStatusEl.textContent = `${coveredCells} Roman + ${checkedLocal} checked · ${sum.planetCandidates || 0} cand · ${sum.confirmedPlanets || 0} confirmed`;
    hudStatusEl.className = '';
    hudSubtitleEl.hidden = true;
    hudProgressWrap.hidden = true;
    if (hudPlanetCoverage) {
      hudPlanetCoverage.hidden = false;
      if (hudPlanetAvailZone) hudPlanetAvailZone.style.width = `${Math.max(12, Math.round(Number(covPct)))}%`;
      if (hudPlanetMissingLbl) {
        hudPlanetMissingLbl.textContent = `${missPct}% of Milky Way lacks multi-epoch Roman data (low-sat) · ${eta.avail} unscanned tiles left`;
      }
      if (hudPlanetEta) {
        hudPlanetEta.textContent = state.planetBatchRunning
          ? `Scanning random tile ${state.planetBatchDone + 1} / ${state.planetBatchTotal}…`
          : `Est. ~${formatDurationShort(eta.estSec)} for ${eta.n} ${eta.n === 1 ? 'tile' : 'tiles'} (${Number(t.romanTileAvgSec).toFixed(2)}s / Roman tile)`;
      }
    }

    setPrimaryIcon('planet');
    btnPrimaryLabel.textContent = state.planetBatchRunning
      ? `Stop (${state.planetBatchDone}/${state.planetBatchTotal})`
      : state.planetBatchSize === 1
        ? 'Scan random tile'
        : `Scan ${state.planetBatchSize} random tiles`;
    btnSecondaryLabel.textContent = `Discoveries DB (${sum.totalDiscoveries || 0})`;
    btnSecondary.hidden = false;
    btnTertiaryLabel.textContent = 'Galactic Bulge';
    btnTertiary.hidden = false;
    return;
  }

  if (hudPlanetCoverage) hudPlanetCoverage.hidden = true;
  const pct = Math.min(100, Math.round((state.completedCount / TOTAL_CELLS) * 100));
  hudProgressFill.style.width = `${pct}%`;

  if (state.mode === 'idle') {
    hudCountEl.textContent = 'Explore the Milky Way';
    hudUnitEl.textContent = '';
    hudStatusEl.textContent = '';
    hudStatusEl.className = '';
    hudSubtitleEl.hidden = false;
    hudProgressWrap.hidden = true;

    setPrimaryIcon('play');
    btnPrimaryLabel.textContent = 'Start scan';
    btnSecondaryLabel.textContent = 'Open saved scan';
    btnSecondary.hidden = !state.presavedData;
    btnTertiaryLabel.textContent = 'Planets';
    btnTertiary.hidden = false;
  } else if (state.mode === 'scanning' || state.mode === 'paused') {
    hudCountEl.textContent = Math.round(state.displayedStars).toLocaleString();
    hudUnitEl.textContent = 'stars';
    hudStatusEl.textContent = state.mode === 'paused' ? `${pct}% paused` : `${pct}% explored`;
    hudStatusEl.className = '';
    hudSubtitleEl.hidden = true;
    hudProgressWrap.hidden = false;

    setPrimaryIcon(state.mode === 'scanning' ? 'pause' : 'play');
    btnPrimaryLabel.textContent = state.mode === 'scanning' ? 'Pause' : 'Resume';
    btnSecondaryLabel.textContent = 'Replay';
    btnSecondary.hidden = !state.presavedData;
    btnTertiaryLabel.textContent = 'Planets';
    btnTertiary.hidden = false;

    fsMiniPill.textContent = `${formatCompactStars(state.displayedStars)} stars · ${pct}%`;
  } else {
    // Complete / saved scan loaded
    hudCountEl.textContent = Math.round(state.displayedStars).toLocaleString();
    hudUnitEl.textContent = 'stars';
    hudStatusEl.textContent = '✓ Sky explored';
    hudStatusEl.className = 'complete';
    hudSubtitleEl.hidden = true;
    hudProgressWrap.hidden = false;
    hudProgressFill.style.width = '100%';

    setPrimaryIcon('planet');
    btnPrimaryLabel.textContent = 'Find planets';
    btnSecondaryLabel.textContent = 'Replay';
    btnSecondary.hidden = !state.presavedData;
    btnTertiaryLabel.textContent = state.config.hasLiveScan ? 'Live scan' : 'Famous stars';
    btnTertiary.hidden = false;
  }

  menuFamousCount.textContent = `${state.famousUnlockedAt.size} of ${state.famousStars.length} uncovered`;
}

// ---------------------------------------------------------------------------
// 60 FPS Main Render Loop (Auto-Pauses When Settled!)
// ---------------------------------------------------------------------------
function requestRender() {
  state.needsRender = true;
  if (!state.rafId) {
    state.rafId = requestAnimationFrame(renderFrame);
  }
}

function renderFrame(now) {
  state.rafId = null;
  let keepAnimating = false;

  // 1. Camera glide animation (700ms cubic-out)
  if (state.camAnim) {
    const t = Math.min(1, (now - state.camAnim.start) / state.camAnim.duration);
    const ease = 1 - Math.pow(1 - t, 3);
    state.cam.u = state.camAnim.fromU + (state.camAnim.toU - state.camAnim.fromU) * ease;
    state.cam.v = state.camAnim.fromV + (state.camAnim.toV - state.camAnim.fromV) * ease;
    state.cam.scale = state.camAnim.fromScale + (state.camAnim.toScale - state.camAnim.fromScale) * ease;
    clampCamera();
    if (t >= 1) {
      state.camAnim = null;
    } else {
      keepAnimating = true;
    }
  }

  // 2. Smooth star counter interpolation (260ms)
  if (Math.abs(state.targetStars - state.displayedStars) > 0.5) {
    const t = Math.min(1, (now - state.counterAnimStart) / 260);
    const ease = 1 - Math.pow(1 - t, 3);
    state.displayedStars = state.counterAnimFrom + (state.targetStars - state.counterAnimFrom) * ease;
    if (t >= 1) state.displayedStars = state.targetStars;
    else keepAnimating = true;

    if (now - state.lastCounterDomUpdate >= 90 || t >= 1) {
      state.lastCounterDomUpdate = now;
      if (state.mode !== 'idle') {
        hudCountEl.textContent = Math.round(state.displayedStars).toLocaleString();
        const pct = Math.min(100, Math.round((state.completedCount / TOTAL_CELLS) * 100));
        fsMiniPill.textContent = `${formatCompactStars(state.displayedStars)} stars · ${pct}%`;
      }
    }
  }

  // 3. GPU Reveal Texture update
  if (updateRevealTexture(now)) {
    keepAnimating = true;
  }

  // 4. Draw Layer 1 (Sky + GPU Progressive Bloom)
  drawSkyPass();

  // 4b. Draw Layer 1b (On-Demand Native STScI 10.5-Gigapixel DeepZoom High-Res Tiles when zoomed in)
  drawHiResTilesPass();

  // 5. Draw Layer 2 & 3 (Strict Single-Tile Star Burst + Famous Stars + Tile Selection)
  if (drawOverlayPass(now)) {
    keepAnimating = true;
  }

  state.needsRender = false;
  if (keepAnimating) {
    state.rafId = requestAnimationFrame(renderFrame);
  }
}

function drawSkyPass() {
  if (!state.imageLoaded) return;

  if (renderer.mode === 'webgl2') {
    const gl = renderer.gl;
    gl.viewport(0, 0, skyCanvas.width, skyCanvas.height);
    gl.useProgram(renderer.program);
    gl.uniform1i(renderer.uniforms.u_sky, 0);
    gl.uniform1i(renderer.uniforms.u_reveal, 1);
    gl.uniform2f(renderer.uniforms.u_viewport, state.vw, state.vh);
    gl.uniform2f(renderer.uniforms.u_imgSize, state.imgWidth, state.imgHeight);
    gl.uniform2f(renderer.uniforms.u_camCenter, state.cam.u, state.cam.v);
    gl.uniform1f(renderer.uniforms.u_camScale, state.cam.scale);
    gl.uniform2f(renderer.uniforms.u_gridSize, GRID_COLS, GRID_ROWS);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
  } else if (renderer.fallbackCtx && renderer.fallbackImg) {
    // Graceful Canvas2D fallback
    const ctx = renderer.fallbackCtx;
    ctx.save();
    ctx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
    ctx.fillStyle = '#07090D';
    ctx.fillRect(0, 0, state.vw, state.vh);
    const topLeft = worldToScreen(0, 0);
    const botRight = worldToScreen(1, 1);
    const dw = botRight.x - topLeft.x;
    const dh = botRight.y - topLeft.y;
    ctx.filter = 'saturate(24%) brightness(82%)';
    ctx.drawImage(renderer.fallbackImg, topLeft.x, topLeft.y, dw, dh);
    ctx.filter = 'saturate(120%)';
    for (let gy = 0; gy < GRID_ROWS; gy++) {
      for (let gx = 0; gx < GRID_COLS; gx++) {
        const rev = renderer.revealBytes[(gy * GRID_COLS + gx) * 4] / 255;
        if (rev <= 0.01) continue;
        ctx.globalAlpha = rev;
        const sx = (gx / GRID_COLS) * state.imgWidth;
        const sy = (gy / GRID_ROWS) * state.imgHeight;
        const sw = state.imgWidth / GRID_COLS;
        const sh = state.imgHeight / GRID_ROWS;
        ctx.drawImage(
          renderer.fallbackImg,
          sx, sy, sw, sh,
          topLeft.x + (gx / GRID_COLS) * dw,
          topLeft.y + (gy / GRID_ROWS) * dh,
          dw / GRID_COLS + 0.5,
          dh / GRID_ROWS + 0.5
        );
      }
    }
    ctx.restore();
  }
}

// ---------------------------------------------------------------------------
// On-Demand STScI 10.5-Gigapixel DeepZoom High-Res Tile Streamer (Levels 13-17)
// Streams 256x256 native tiles directly from STScI as you zoom past base JPEG resolution.
// ---------------------------------------------------------------------------
const STSCI_DZI = {
  width: 97501,
  height: 107819,
  tileSize: 256,
  overlap: 1,
  minLevel: 13,
  maxLevel: 17,
  baseUrl: 'https://stsci-opo.org/STScI-01M8S7KHFSSGZG3Y26GBBRKDS8/manifest_files',
};

const hiResTileCache = new Map(); // key "L/c_r" -> { status: 'loading'|'ready'|'error', img, lastUsed }
let hiResInFlight = 0;
const HIRES_MAX_CACHE = 260;
const HIRES_MAX_INFLIGHT = 12;

function dziLevelSize(level) {
  const shift = STSCI_DZI.maxLevel - level;
  const div = Math.pow(2, shift);
  return {
    w: Math.ceil(STSCI_DZI.width / div),
    h: Math.ceil(STSCI_DZI.height / div),
  };
}

function pruneHiResCache() {
  if (hiResTileCache.size <= HIRES_MAX_CACHE) return;
  const entries = [...hiResTileCache.entries()]
    .filter(([, v]) => v.status !== 'loading')
    .sort((a, b) => a[1].lastUsed - b[1].lastUsed);
  const toDrop = hiResTileCache.size - HIRES_MAX_CACHE + 24;
  for (let i = 0; i < Math.min(toDrop, entries.length); i++) {
    hiResTileCache.delete(entries[i][0]);
  }
}

function requestHiResTile(level, col, row, now) {
  const key = `${level}/${col}_${row}`;
  const existing = hiResTileCache.get(key);
  if (existing) {
    existing.lastUsed = now;
    return existing;
  }
  if (hiResInFlight >= HIRES_MAX_INFLIGHT) return null;
  const rec = { status: 'loading', img: null, lastUsed: now };
  hiResTileCache.set(key, rec);
  hiResInFlight += 1;

  const img = new Image();
  img.decoding = 'async';
  img.onload = () => {
    hiResInFlight = Math.max(0, hiResInFlight - 1);
    rec.status = 'ready';
    rec.img = img;
    rec.lastUsed = performance.now();
    pruneHiResCache();
    requestRender();
  };
  img.onerror = () => {
    hiResInFlight = Math.max(0, hiResInFlight - 1);
    rec.status = 'error';
  };
  img.src = `${STSCI_DZI.baseUrl}/${level}/${col}_${row}.jpg`;
  return rec;
}

function drawDziTile(ctx, level, col, row, lw, lh, img) {
  const x0 = col * STSCI_DZI.tileSize;
  const y0 = row * STSCI_DZI.tileSize;
  const x1 = Math.min(lw, x0 + STSCI_DZI.tileSize);
  const y1 = Math.min(lh, y0 + STSCI_DZI.tileSize);
  const sx = col > 0 ? STSCI_DZI.overlap : 0;
  const sy = row > 0 ? STSCI_DZI.overlap : 0;
  const sw = x1 - x0;
  const sh = y1 - y0;
  if (sw <= 0 || sh <= 0) return;

  const p0 = worldToScreen(x0 / lw, y0 / lh);
  const p1 = worldToScreen(x1 / lw, y1 / lh);
  ctx.drawImage(img, sx, sy, sw, sh, p0.x, p0.y, (p1.x - p0.x) + 0.6, (p1.y - p0.y) + 0.6);
}

function drawHiResTilesPass() {
  if (!hiresCtx || !hiresCanvas) return;
  hiresCtx.save();
  hiresCtx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
  hiresCtx.clearRect(0, 0, state.vw, state.vh);

  // Only stream DeepZoom tiles when fully revealed and zoomed past base JPEG pixel resolution
  const canShowHiRes = state.imageLoaded && (IS_STATIC_PAGES || state.mode === 'complete');
  if (!canShowHiRes) {
    hiresCtx.restore();
    return;
  }

  const pxScale = getPxScale();
  const effectiveDpr = Math.min(state.dpr, 1.5);
  const screenImgWidthPx = state.imgWidth * pxScale * effectiveDpr;
  if (screenImgWidthPx <= state.imgWidth * 1.12) {
    hiresCtx.restore();
    return;
  }

  const rawLevel = Math.ceil(STSCI_DZI.maxLevel - Math.log2(STSCI_DZI.width / Math.max(1, screenImgWidthPx)));
  const level = Math.max(STSCI_DZI.minLevel, Math.min(STSCI_DZI.maxLevel, rawLevel));
  const { w: lw, h: lh } = dziLevelSize(level);

  const tl = screenToWorld(0, 0);
  const br = screenToWorld(state.vw, state.vh);
  const uMin = Math.max(0, Math.min(1, tl.u));
  const uMax = Math.max(0, Math.min(1, br.u));
  const vMin = Math.max(0, Math.min(1, tl.v));
  const vMax = Math.max(0, Math.min(1, br.v));
  if (uMax <= uMin || vMax <= vMin) {
    hiresCtx.restore();
    return;
  }

  // In Planet Discovery mode, clip crisp tiles strictly to vivid surveyed Roman cells so unscanned sky stays dimmed
  if (state.appMode === 'planets') {
    const tiles = (Array.isArray(state.config.planetSurveyedTiles) && state.config.planetSurveyedTiles.length > 0)
      ? state.config.planetSurveyedTiles
      : [{ gx: 10, gy: 17 }];
    hiresCtx.beginPath();
    for (const t of tiles) {
      const tp0 = worldToScreen(t.gx / GRID_COLS, t.gy / GRID_ROWS);
      const tp1 = worldToScreen((t.gx + 1) / GRID_COLS, (t.gy + 1) / GRID_ROWS);
      hiresCtx.rect(tp0.x, tp0.y, tp1.x - tp0.x, tp1.y - tp0.y);
    }
    hiresCtx.clip();
  }

  const now = performance.now();
  const colsTotal = Math.ceil(lw / STSCI_DZI.tileSize);
  const rowsTotal = Math.ceil(lh / STSCI_DZI.tileSize);
  const c0 = Math.max(0, Math.floor((uMin * lw) / STSCI_DZI.tileSize));
  const c1 = Math.min(colsTotal - 1, Math.floor((uMax * lw) / STSCI_DZI.tileSize));
  const r0 = Math.max(0, Math.floor((vMin * lh) / STSCI_DZI.tileSize));
  const r1 = Math.min(rowsTotal - 1, Math.floor((vMax * lh) / STSCI_DZI.tileSize));

  // Match the vivid WebGL2 revealed grading cleanly so tiles blend seamlessly over milkyway_core.jpg
  hiresCtx.imageSmoothingEnabled = true;
  hiresCtx.filter = 'saturate(118%)';

  // Draw already-cached parent-level tiles first so zoom transitions never flash back to blurry base
  if (level > STSCI_DZI.minLevel) {
    const pLevel = level - 1;
    const { w: pw, h: ph } = dziLevelSize(pLevel);
    const pc0 = Math.max(0, Math.floor((uMin * pw) / STSCI_DZI.tileSize));
    const pc1 = Math.min(Math.ceil(pw / STSCI_DZI.tileSize) - 1, Math.floor((uMax * pw) / STSCI_DZI.tileSize));
    const pr0 = Math.max(0, Math.floor((vMin * ph) / STSCI_DZI.tileSize));
    const pr1 = Math.min(Math.ceil(ph / STSCI_DZI.tileSize) - 1, Math.floor((vMax * ph) / STSCI_DZI.tileSize));
    for (let pr = pr0; pr <= pr1; pr++) {
      for (let pc = pc0; pc <= pc1; pc++) {
        const rec = hiResTileCache.get(`${pLevel}/${pc}_${pr}`);
        if (rec && rec.status === 'ready' && rec.img) {
          rec.lastUsed = now;
          drawDziTile(hiresCtx, pLevel, pc, pr, pw, ph, rec.img);
        }
      }
    }
  }

  // Prioritize center-of-viewport tiles first when issuing new requests
  const needed = [];
  const centerC = (c0 + c1) * 0.5;
  const centerR = (r0 + r1) * 0.5;
  for (let r = r0; r <= r1; r++) {
    for (let c = c0; c <= c1; c++) {
      const rec = hiResTileCache.get(`${level}/${c}_${r}`);
      if (rec && rec.status === 'ready' && rec.img) {
        rec.lastUsed = now;
        drawDziTile(hiresCtx, level, c, r, lw, lh, rec.img);
      } else if (!rec) {
        needed.push({ c, r, d2: (c - centerC) ** 2 + (r - centerR) ** 2 });
      }
    }
  }

  if (needed.length > 0) {
    needed.sort((a, b) => a.d2 - b.d2);
    for (const item of needed) {
      if (hiResInFlight >= HIRES_MAX_INFLIGHT) break;
      requestHiResTile(level, item.c, item.r, now);
    }
  }

  hiresCtx.restore();
}

function drawOverlayPass(now) {
  let keepAnimating = false;
  const ctx = overlayCtx;
  ctx.save();
  ctx.setTransform(state.dpr, 0, 0, state.dpr, 0, 0);
  ctx.clearRect(0, 0, state.vw, state.vh);

  // A0. Planet Discovery Mode — highlight the exact surveyed Roman tiles matching `/api/planets/coverage`!
  if (state.appMode === 'planets') {
    const tiles = (Array.isArray(state.config.planetSurveyedTiles) && state.config.planetSurveyedTiles.length > 0)
      ? state.config.planetSurveyedTiles
      : [{ gx: 10, gy: 17, regionName: 'Roman Galactic Bulge', epochsCount: 112 }];
    const pulse = 0.55 + 0.25 * Math.sin(now * 0.0028);
    const ds = state.config.discoverySummary || {};
    const nCand = Number(ds.planetCandidates || 0);
    const nConf = Number(ds.confirmedPlanets || 0);
    const candWord = nCand === 1 ? 'candidate' : 'candidates';

    for (let ti = 0; ti < tiles.length; ti++) {
      const t = tiles[ti];
      const p0 = worldToScreen(t.gx / GRID_COLS, t.gy / GRID_ROWS);
      const p1 = worldToScreen((t.gx + 1) / GRID_COLS, (t.gy + 1) / GRID_ROWS);
      const rw = Math.max(8, p1.x - p0.x);
      const rh = Math.max(8, p1.y - p0.y);

      ctx.save();
      ctx.strokeStyle = `rgba(244, 217, 172, ${pulse.toFixed(3)})`;
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.roundRect(p0.x, p0.y, rw, rh, 10);
      ctx.stroke();

      const availEp = Number(t.availableEpochs || t.epochsCount || 0);
      const epPct = availEp > 0 ? ((Number(t.epochsCount || 0) / availEp) * 100).toFixed(1) : '0.0';
      const epStr = availEp > Number(t.epochsCount || 0)
        ? `${t.epochsCount || 0}/${availEp.toLocaleString()} epochs (${epPct}%)`
        : `${t.epochsCount || 0} epochs`;
      const lbl = ti === 0
        ? `✦ ${t.regionName || 'Roman Field'} · ${epStr} · ${nCand} ${candWord} · ${nConf} confirmed`
        : `✦ ${t.regionName || 'Roman Field'} · ${epStr}`;
      ctx.font = '600 12px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
      const tw = ctx.measureText(lbl).width;
      const lx = p0.x + rw * 0.5 - (tw + 22) * 0.5;
      const ly = p0.y - 34;
      if (ly > 54 && lx + tw + 22 > 0 && lx < state.vw) {
        ctx.fillStyle = 'rgba(12, 15, 22, 0.82)';
        ctx.beginPath();
        ctx.roundRect(lx, ly, tw + 22, 26, 13);
        ctx.fill();
        ctx.strokeStyle = 'rgba(244, 217, 172, 0.48)';
        ctx.lineWidth = 1;
        ctx.stroke();
        ctx.fillStyle = '#FFF0D6';
        ctx.fillText(lbl, lx + 11, ly + 17);
      }
      ctx.restore();
    }

    // Subtle crisp check marks on single-epoch tiles already checked by this system (honestly showing 0 detections checked!)
    for (const rec of Object.values(state.scannedTilesMap || {})) {
      const tp0 = worldToScreen(rec.gx / GRID_COLS, rec.gy / GRID_ROWS);
      const tp1 = worldToScreen((rec.gx + 1) / GRID_COLS, (rec.gy + 1) / GRID_ROWS);
      const tw = tp1.x - tp0.x;
      const th = tp1.y - tp0.y;
      if (tp1.x < 0 || tp0.x > state.vw || tp1.y < 0 || tp0.y > state.vh) continue;
      ctx.save();
      ctx.strokeStyle = rec.status === 'roman_multi_epoch'
        ? 'rgba(124, 226, 178, 0.72)'
        : 'rgba(183, 216, 255, 0.34)';
      ctx.lineWidth = rec.status === 'roman_multi_epoch' ? 1.5 : 1;
      ctx.strokeRect(tp0.x + 1.5, tp0.y + 1.5, Math.max(2, tw - 3), Math.max(2, th - 3));
      ctx.restore();
    }

    // Active tile pulse during random-tile batch scan
    if (state.activeBatchTile) {
      const bt = state.activeBatchTile;
      const bp0 = worldToScreen(bt.gx / GRID_COLS, bt.gy / GRID_ROWS);
      const bp1 = worldToScreen((bt.gx + 1) / GRID_COLS, (bt.gy + 1) / GRID_ROWS);
      ctx.save();
      ctx.strokeStyle = '#FFF0D6';
      ctx.lineWidth = 2.2;
      ctx.strokeRect(bp0.x + 1, bp0.y + 1, Math.max(4, bp1.x - bp0.x - 2), Math.max(4, bp1.y - bp0.y - 2));
      ctx.restore();
    }
    keepAnimating = true;
  }

  // A. Selected processed tile gentle frame
  if (state.selectedTileIdx !== null && state.cells[state.selectedTileIdx]) {
    const cell = state.cells[state.selectedTileIdx];
    const p0 = worldToScreen(cell.gx / GRID_COLS, cell.gy / GRID_ROWS);
    const p1 = worldToScreen((cell.gx + 1) / GRID_COLS, (cell.gy + 1) / GRID_ROWS);
    ctx.save();
    ctx.strokeStyle = 'rgba(244, 217, 172, 0.55)';
    ctx.lineWidth = 1.4;
    ctx.strokeRect(p0.x + 1, p0.y + 1, Math.max(2, p1.x - p0.x - 2), Math.max(2, p1.y - p0.y - 2));
    ctx.restore();
  }

  // B. Highlighted star from Tile Inspector "Brightest stars"
  if (state.highlightedDot) {
    const pt = worldToScreen(state.highlightedDot.u, state.highlightedDot.v);
    ctx.save();
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, 11, 0, Math.PI * 2);
    ctx.strokeStyle = 'rgba(255, 240, 214, 0.92)';
    ctx.lineWidth = 1.6;
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, 2.6, 0, Math.PI * 2);
    ctx.fillStyle = '#FFF0D6';
    ctx.fill();
    ctx.restore();
  }

  // C. STRICT SINGLE-TILE BRIGHTEST-STAR BURST (MAX ONE TILE AT A TIME!)
  if (state.activeBurst) {
    const burst = state.activeBurst;
    const elapsed = now - burst.startedAt;
    if (elapsed >= BURST_TOTAL_MS) {
      // Clear completely BEFORE replacing on next frame (zero crossfade!)
      state.activeBurst = null;
      if (state.pendingBurst) {
        state.activeBurst = {
          ...state.pendingBurst,
          startedAt: now,
        };
        state.pendingBurst = null;
        keepAnimating = true;
      }
    } else {
      keepAnimating = true;
      let alpha = 1.0;
      let scale = 1.0;
      if (elapsed < BURST_ARRIVE_MS) {
        const t = elapsed / BURST_ARRIVE_MS;
        alpha = smoothstep(0, 1, t);
        scale = 0.72 + 0.28 * alpha;
      } else if (elapsed > BURST_ARRIVE_MS + BURST_HOLD_MS) {
        const t = (elapsed - BURST_ARRIVE_MS - BURST_HOLD_MS) / BURST_DEPART_MS;
        alpha = 1.0 - smoothstep(0, 1, t);
      }

      // Clip strictly inside this single tile's rectangle
      const t0 = worldToScreen(burst.gx / GRID_COLS, burst.gy / GRID_ROWS);
      const t1 = worldToScreen((burst.gx + 1) / GRID_COLS, (burst.gy + 1) / GRID_ROWS);
      const tw = t1.x - t0.x;
      const th = t1.y - t0.y;

      if (t1.x > 0 && t0.x < state.vw && t1.y > 0 && t0.y < state.vh && alpha > 0.01) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(t0.x, t0.y, tw, th);
        ctx.clip();

        // Whisper-subtle tile completion edge
        ctx.strokeStyle = `rgba(255, 240, 214, ${(alpha * 0.22).toFixed(3)})`;
        ctx.lineWidth = 1;
        ctx.strokeRect(t0.x + 0.5, t0.y + 0.5, tw - 1, th - 1);

        // Brightest detected star dots (0.9–2.1px crisp pinpoints + gentle halo)
        for (const dot of burst.stars) {
          const p = worldToScreen(dot.u, dot.v);
          const radius = (0.95 + dot.r * 1.25) * scale;
          const tint = STAR_COLORS[dot.c] || '#FFF0D6';

          // Restrained soft halo
          ctx.globalAlpha = alpha * 0.32;
          ctx.fillStyle = tint;
          ctx.beginPath();
          ctx.arc(p.x, p.y, radius * 2.8, 0, Math.PI * 2);
          ctx.fill();

          // Crisp ivory-tinted core pinpoint
          ctx.globalAlpha = alpha * 0.96;
          ctx.fillStyle = '#FFF7EA';
          ctx.beginPath();
          ctx.arc(p.x, p.y, radius, 0, Math.PI * 2);
          ctx.fill();
        }
        ctx.restore();
      }
    }
  } else if (state.pendingBurst) {
    state.activeBurst = {
      ...state.pendingBurst,
      startedAt: now,
    };
    state.pendingBurst = null;
    keepAnimating = true;
  }

  // D. 100 Famous Milky Way Stars (Progressive Disclosure + Collision-Filtered Labels)
  if (drawFamousStars(ctx, now)) {
    keepAnimating = true;
  }

  // E. Marked & Labeled Discoveries Overlay (when toggled ON)
  if (state.showDiscoveriesOnSky) {
    if (drawDiscoveryPinsOnSky(ctx, now)) {
      keepAnimating = true;
    }
  } else {
    state.renderedDiscoveryPins = [];
    state.renderedMoverObsMarkers = [];
    state.renderedClusterBadges = [];
    state.lastDiscoveryLabelBoxes = [];
  }

  ctx.restore();
  return keepAnimating;
}

// Exact sub-pixel TAN-SIP WCS for NASA Roman's 10.5-GP Galactic Center mosaic
// (STScI-01M8S7KHFSSGZG3Y26GBBRKDS8, 97,501 × 107,819 px, 0.11"/px, North 120.5° CW).
// Calibrated against 256 ESA Gaia DR3 stars across 9 Level-17 patches:
// median residual 0.71 px (0.078"), blind out-of-sample check 0.14–0.92 px across f1–f6.
const STSCI_MOSAIC_WCS = {
  ra0Rad: (267.0 * Math.PI) / 180,
  dec0Rad: (-28.95 * Math.PI) / 180,
  width: 97501,
  height: 107819,
  cx: [48699.919923, 16645.285581, 28207.729321, -9.091242, -17.477801, -4.200769],
  cy: [53849.821717, -28215.747468, 16630.607535, 15.185512, -4.957247, -2.560807],
};

function projectGalacticCenterRaDecToUv(raDeg, decDeg) {
  const ra = (raDeg * Math.PI) / 180;
  const dec = (decDeg * Math.PI) / 180;
  const r0 = STSCI_MOSAIC_WCS.ra0Rad;
  const d0 = STSCI_MOSAIC_WCS.dec0Rad;
  const sinD0 = Math.sin(d0);
  const cosD0 = Math.cos(d0);
  const sinD = Math.sin(dec);
  const cosD = Math.cos(dec);
  const dRa = ra - r0;
  const cosDRa = Math.cos(dRa);
  const cosC = sinD0 * sinD + cosD0 * cosD * cosDRa;
  if (!(cosC > 0.1)) return null;
  const radToDeg = 180 / Math.PI;
  const xi = ((cosD * Math.sin(dRa)) / cosC) * radToDeg;
  const eta = ((cosD0 * sinD - sinD0 * cosD * cosDRa) / cosC) * radToDeg;
  const { cx, cy, width, height } = STSCI_MOSAIC_WCS;
  const px = cx[0] + cx[1] * xi + cx[2] * eta + cx[3] * xi * xi + cx[4] * xi * eta + cx[5] * eta * eta;
  const py = cy[0] + cy[1] * xi + cy[2] * eta + cy[3] * xi * xi + cy[4] * xi * eta + cy[5] * eta * eta;
  return {
    u: (px + 0.5) / width,
    v: (py + 0.5) / height,
  };
}

const SKY_REGION_COORD_BOUNDS = {
  'milky-way-heart': { gx: 10, gy: 17, raMin: 266.08, raMax: 268.94, decMin: -30.39, decMax: -28.29 },
  lmc: { gx: 15, gy: 16, raMin: 79.44, raMax: 81.14, decMin: -69.98, decMax: -69.12 },
};

const DISCOVERY_PIN_STYLE = {
  planet_or_lens: { color: '#6EC8FF', icon: '✦', short: 'Planet/Lens', prio: 1 },
  solar_system_mover: { color: '#FFB85C', icon: '☄', short: 'Asteroid', prio: 2 },
  explosion_transient: { color: '#FF7A90', icon: '✴', short: 'Transient', prio: 3 },
  stellar_flare: { color: '#FFD866', icon: '✧', short: 'Flare', prio: 4 },
  unexplained_signal: { color: '#E0E6F2', icon: '◈', short: 'Unexplained', prio: 5 },
  eclipsing_binary: { color: '#B69BFF', icon: '◎', short: 'Binary', prio: 6 },
  pulsating_rotating_variable: { color: '#7CE2B2', icon: '•', short: 'Variable', prio: 7 },
};

function hashString01(str, seed = 17) {
  let h = seed >>> 0;
  const s = String(str || '');
  for (let i = 0; i < s.length; i++) {
    h = Math.imul(h ^ s.charCodeAt(i), 2654435761) >>> 0;
  }
  return (h % 10000) / 10000;
}

function getSkyOverlayDiscoveries() {
  const rawList = Array.isArray(state.discoveriesData?.discoveries) ? state.discoveriesData.discoveries : [];
  const normConf = (d) => {
    const c = String(d.confidence || '').trim().toUpperCase();
    return (c === 'HIGH' || c === 'MEDIUM' || c === 'LOW' || c === 'VETOED' || c === 'INSUFFICIENT') ? c : 'LOW';
  };
  const activeType = state.skyDiscoveryType || 'planet_or_lens';
  const activeConf = state.skyConfidenceFilter || 'all';
  return rawList.filter((d) => {
    const c = normConf(d);
    if (c !== 'HIGH' && c !== 'MEDIUM' && c !== 'LOW') return false;
    if ((d.discoveryGroup || 'unexplained_signal') !== activeType) return false;
    if (activeConf !== 'all' && c !== activeConf) return false;
    return true;
  });
}

function projectRaDecToSkyUv(regionId, tileGx, tileGy, raDeg, decDeg, fallbackId = '') {
  const rId = regionId === 'lmc' ? 'lmc' : 'milky-way-heart';
  const ra = Number(raDeg);
  const dec = Number(decDeg);

  // Pixel-perfect sub-arcsecond projection onto NASA Roman's 10.5-GP Galactic Center mosaic!
  if (rId === 'milky-way-heart' && Number.isFinite(ra) && Number.isFinite(dec) && ra !== 0 && dec !== 0) {
    const exact = projectGalacticCenterRaDecToUv(ra, dec);
    if (exact && exact.u >= -0.02 && exact.u <= 1.02 && exact.v >= -0.02 && exact.v <= 1.02) {
      return exact;
    }
  }

  // LMC (Dorado, RA ~80°, Dec ~-69.5°) lies outside the Galactic Center mosaic and renders in its dedicated corner inset.
  const bounds = SKY_REGION_COORD_BOUNDS[rId];
  const gx = Number.isFinite(tileGx) ? tileGx : bounds.gx;
  const gy = Number.isFinite(tileGy) ? tileGy : bounds.gy;
  let fx;
  let fy;
  if (Number.isFinite(ra) && Number.isFinite(dec) && ra !== 0 && dec !== 0) {
    const raNorm = Math.max(0, Math.min(1, (ra - bounds.raMin) / Math.max(0.01, bounds.raMax - bounds.raMin)));
    const decNorm = Math.max(0, Math.min(1, (dec - bounds.decMin) / Math.max(0.01, bounds.decMax - bounds.decMin)));
    fx = 0.08 + (1 - raNorm) * 0.84;
    fy = 0.08 + (1 - decNorm) * 0.84;
  } else {
    fx = 0.12 + hashString01(fallbackId, 31) * 0.76;
    fy = 0.12 + hashString01(fallbackId, 97) * 0.76;
  }
  return {
    u: (gx + fx) / GRID_COLS,
    v: (gy + fy) / GRID_ROWS,
  };
}

function projectDiscoveryToSkyUv(entry) {
  return projectRaDecToSkyUv(entry.regionId, entry.tile?.gx, entry.tile?.gy, entry.raDeg, entry.decDeg, entry.id);
}

function formatDiscoverySkyLabel(entry, st) {
  const grp = entry.discoveryGroup || 'unexplained_signal';
  const compact = state.vw <= 640;
  let baseName = compact && entry.globalId
    ? String(entry.globalId)
    : String(entry.shortSkyName || entry.name || entry.candidateId || 'Discovery')
        .replace(/^Roman\s+/i, '')
        .replace(/^gbtds_/i, '')
        .replace(/^lmc_1018_/i, 'LMC ');
  const maxLen = compact ? 16 : 26;
  const shortName = baseName.length > maxLen ? `${baseName.slice(0, maxLen - 1)}…` : baseName;
  if (grp === 'solar_system_mover' && Number.isFinite(entry.speedArcsecHr) && entry.speedArcsecHr > 0) {
    const nObs = Array.isArray(entry.trackPoints) && entry.trackPoints.length >= 2
      ? entry.trackPoints.length
      : Number(entry.epochCount || 0);
    if (compact) return `${st.icon} ${shortName} · ${Number(entry.speedArcsecHr).toFixed(1)}"/hr`;
    return nObs > 0
      ? `${st.icon} ${shortName} · ${Number(entry.speedArcsecHr).toFixed(1)}"/hr (${nObs} obs)`
      : `${st.icon} ${shortName} · ${Number(entry.speedArcsecHr).toFixed(1)}"/hr`;
  }
  if (Number.isFinite(entry.fluxChangePct) && entry.fluxChangePct > 0) {
    const sign = entry.isDip ? '−' : '+';
    return `${st.icon} ${shortName} · ${sign}${entry.fluxChangePct}%`;
  }
  return `${st.icon} ${shortName} · ${st.short}`;
}

function drawDiscoveryPinsOnSky(ctx, now) {
  const entries = getSkyOverlayDiscoveries();
  const rendered = [];
  const obsMarkers = [];
  const clusterBadges = [];
  if (entries.length === 0) {
    state.renderedDiscoveryPins = rendered;
    state.renderedMoverObsMarkers = obsMarkers;
    state.renderedClusterBadges = clusterBadges;
    state.lastDiscoveryLabelBoxes = [];
    return false;
  }

  // Collapse dense LMC MEDIUM mover pile into ONE clean zoom-to-expand cluster badge when zoomed out!
  const collapseLmcMovers =
    state.skyDiscoveryType === 'solar_system_mover' &&
    state.cam.scale < 3.2;
  const lmcCollapsedEntries = [];
  const activeEntries = [];
  for (const e of entries) {
    if (collapseLmcMovers && e.regionId === 'lmc' && String(e.confidence || '').toUpperCase() !== 'HIGH') {
      lmcCollapsedEntries.push(e);
    } else {
      activeEntries.push(e);
    }
  }

  // Sort by scientific priority so top discoveries get pins on top and first pick of label slots
  const confRank = { HIGH: 0, MEDIUM: 1, LOW: 2 };
  const sorted = activeEntries.map((entry) => {
    const grp = entry.discoveryGroup || 'unexplained_signal';
    const isMover = grp === 'solar_system_mover';
    const trackScreenPts = [];
    if (isMover && Array.isArray(entry.trackPoints) && entry.trackPoints.length >= 2) {
      for (let idx = 0; idx < entry.trackPoints.length; idx++) {
        const tp = entry.trackPoints[idx];
        const tuv = projectRaDecToSkyUv(entry.regionId, entry.tile?.gx, entry.tile?.gy, tp.raDeg, tp.decDeg, `${entry.id}:${idx}`);
        const spt = worldToScreen(tuv.u, tuv.v);
        trackScreenPts.push({ x: spt.x, y: spt.y, u: tuv.u, v: tuv.v, obs: tp, obsIndex: idx });
      }
    }
    const anchorPt = trackScreenPts.length >= 2
      ? trackScreenPts[Math.floor(trackScreenPts.length / 2)]
      : (() => {
          const uv = projectDiscoveryToSkyUv(entry);
          return worldToScreen(uv.u, uv.v);
        })();
    const spanPx = trackScreenPts.length >= 2
      ? Math.hypot(
          trackScreenPts[trackScreenPts.length - 1].x - trackScreenPts[0].x,
          trackScreenPts[trackScreenPts.length - 1].y - trackScreenPts[0].y
        )
      : 0;
    const st = DISCOVERY_PIN_STYLE[grp] || DISCOVERY_PIN_STYLE.unexplained_signal;
    const isWin = entry.tier === 'confirmed_planet' || entry.tier === 'known_system_redetected';
    const isHovered = entry.id === state.hoveredDiscoveryId || state.hoveredMoverObs?.entryId === entry.id;
    const isSelected = entry.id === state.selectedDiscoveryId || state.selectedMoverObs?.entry?.id === entry.id;
    return { entry, pt: anchorPt, trackScreenPts, spanPx, st, isWin, isMover, isHovered, isSelected };
  }).filter(({ pt, trackScreenPts }) => {
    if (trackScreenPts.length >= 2) {
      return trackScreenPts.some((p) => p.x >= -40 && p.x <= state.vw + 40 && p.y >= -40 && p.y <= state.vh + 40);
    }
    return pt.x >= -40 && pt.x <= state.vw + 40 && pt.y >= -40 && pt.y <= state.vh + 40;
  });

  sorted.sort((a, b) => {
    if (a.isHovered !== b.isHovered) return a.isHovered ? -1 : 1;
    if (a.isSelected !== b.isSelected) return a.isSelected ? -1 : 1;
    if (a.isWin !== b.isWin) return a.isWin ? -1 : 1;
    const ca = confRank[String(a.entry.confidence || 'LOW').toUpperCase()] ?? 2;
    const cb = confRank[String(b.entry.confidence || 'LOW').toUpperCase()] ?? 2;
    if (ca !== cb) return ca - cb;
    if (a.st.prio !== b.st.prio) return a.st.prio - b.st.prio;
    return Number(b.entry.fluxChangePct || b.entry.epochCount || 0) - Number(a.entry.fluxChangePct || a.entry.epochCount || 0);
  });

  // First pass: paint all visible discovery markers & asteroid trajectories (lowest priority first so highest sit on top)
  const pulse = 0.55 + 0.45 * Math.sin(now * 0.004);
  for (let i = sorted.length - 1; i >= 0; i--) {
    const { entry, pt, trackScreenPts, spanPx, st, isWin, isMover, isHovered, isSelected } = sorted[i];
    const col = isWin ? '#7CE2B2' : st.color;
    const isFocused = isHovered || isSelected;
    const isHigh = String(entry.confidence || '').toUpperCase() === 'HIGH';
    const isPriority = st.prio <= 4 || isWin;

    // Asteroids / Solar System Movers: clean single marker when zoomed out (<16px), full line + spaced observation markers as you zoom in!
    if (isMover && trackScreenPts.length >= 2) {
      ctx.save();
      const lineAlpha = isFocused ? 1.0 : isHigh ? 0.96 : 0.72;
      ctx.globalAlpha = lineAlpha;

      if (spanPx < 16) {
        // Zoomed-out overview: render ONE crisp hollow reticle ring (never hides the star/object underneath!)
        const r = isFocused ? 7.2 : isHigh ? 5.6 : 4.4;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, r + (isFocused ? 4.5 : 2.6 * pulse), 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(255, 184, 92, 0.42)';
        ctx.lineWidth = 1.2;
        ctx.stroke();

        ctx.globalAlpha = lineAlpha;
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(7, 9, 13, 0.90)';
        ctx.lineWidth = 3.0;
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(pt.x, pt.y, r, 0, Math.PI * 2);
        ctx.strokeStyle = isFocused ? '#FFF0D6' : '#FFB85C';
        ctx.lineWidth = isFocused ? 2.0 : 1.5;
        ctx.stroke();
        ctx.restore();
        continue;
      }

      // Dark contrast backing for trajectory line
      ctx.beginPath();
      ctx.moveTo(trackScreenPts[0].x, trackScreenPts[0].y);
      for (let k = 1; k < trackScreenPts.length; k++) {
        ctx.lineTo(trackScreenPts[k].x, trackScreenPts[k].y);
      }
      ctx.strokeStyle = 'rgba(7, 9, 13, 0.85)';
      ctx.lineWidth = isFocused ? 5.0 : isHigh ? 4.0 : 2.8;
      ctx.lineCap = 'round';
      ctx.lineJoin = 'round';
      ctx.stroke();

      // Glowing amber trajectory stroke
      ctx.strokeStyle = isFocused ? '#FFF0D6' : isHigh ? '#FFB85C' : 'rgba(255, 184, 92, 0.82)';
      ctx.lineWidth = isFocused ? 2.5 : isHigh ? 2.1 : 1.4;
      ctx.stroke();

      // Subtle directional arrowhead at the final observation
      const lastPt = trackScreenPts[trackScreenPts.length - 1];
      const prevPt = trackScreenPts[trackScreenPts.length - 2];
      const ang = Math.atan2(lastPt.y - prevPt.y, lastPt.x - prevPt.x);
      const headLen = isFocused ? 9 : 7;
      ctx.beginPath();
      ctx.moveTo(lastPt.x, lastPt.y);
      ctx.lineTo(lastPt.x - headLen * Math.cos(ang - 0.45), lastPt.y - headLen * Math.sin(ang - 0.45));
      ctx.lineTo(lastPt.x - headLen * Math.cos(ang + 0.45), lastPt.y - headLen * Math.sin(ang + 0.45));
      ctx.closePath();
      ctx.fillStyle = isFocused ? '#FFF0D6' : '#FFB85C';
      ctx.fill();

      // Spacing-filtered clickable observation markers (all dots separate cleanly as you zoom in!)
      let lastDrawnX = -1e9;
      let lastDrawnY = -1e9;
      for (let k = 0; k < trackScreenPts.length; k++) {
        const tp = trackScreenPts[k];
        const isFirst = k === 0;
        const isLast = k === trackScreenPts.length - 1;
        const isObsSelected = state.selectedMoverObs?.entry?.id === entry.id && state.selectedMoverObs?.obsIndex === k;
        const isObsHovered = state.hoveredMoverObs?.entryId === entry.id && state.hoveredMoverObs?.obsIndex === k;
        const distPrev = Math.hypot(tp.x - lastDrawnX, tp.y - lastDrawnY);
        if (!isFirst && !isLast && !isObsSelected && !isObsHovered && distPrev < 7.5) {
          continue;
        }
        lastDrawnX = tp.x;
        lastDrawnY = tp.y;

        const dotR = isObsSelected || isObsHovered
          ? 6.2
          : (isFirst || isLast)
            ? (isFocused || isHigh ? 4.8 : 4.0)
            : (isFocused || isHigh ? 4.0 : 3.2);

        if (isObsSelected || isObsHovered) {
          ctx.beginPath();
          ctx.arc(tp.x, tp.y, dotR + 4.0, 0, Math.PI * 2);
          ctx.strokeStyle = '#FFF0D6';
          ctx.lineWidth = 1.6;
          ctx.stroke();
        }

        // Hollow observation ring (transparent center so exact sky pixels stay visible!)
        ctx.beginPath();
        ctx.arc(tp.x, tp.y, dotR, 0, Math.PI * 2);
        ctx.strokeStyle = 'rgba(7, 9, 13, 0.92)';
        ctx.lineWidth = 2.8;
        ctx.stroke();
        ctx.beginPath();
        ctx.arc(tp.x, tp.y, dotR, 0, Math.PI * 2);
        ctx.strokeStyle = isObsSelected || isObsHovered
          ? '#FFFFFF'
          : isLast
            ? '#FFF0D6'
            : '#FFB85C';
        ctx.lineWidth = (isFirst || isLast || isObsSelected || isObsHovered) ? 1.8 : 1.35;
        ctx.stroke();

        obsMarkers.push({
          entry,
          obs: tp.obs,
          obsIndex: k,
          x: tp.x,
          y: tp.y,
          prio: isHigh ? 0 : 1,
        });
      }

      ctx.restore();
      continue;
    }

    const baseR = isFocused ? 8.2 : isPriority ? 6.0 : 4.6;
    const isCatalogMatched = Boolean(entry.officialId);

    ctx.save();
    ctx.globalAlpha = isFocused ? 1.0 : isPriority ? 0.95 : 0.78;

    // Soft outer halo for focused, priority, or GWCS catalog-matched stars
    if (isFocused || isPriority || (isCatalogMatched && state.cam.scale >= 6)) {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, baseR + (isFocused ? 5.0 : 2.8 * pulse), 0, Math.PI * 2);
      ctx.strokeStyle = isCatalogMatched && !isFocused ? '#7CE2B2' : col;
      ctx.globalAlpha = isFocused ? 0.82 : 0.36;
      ctx.lineWidth = isFocused ? 1.6 : 1.1;
      ctx.stroke();
      ctx.globalAlpha = isFocused ? 1.0 : isPriority ? 0.95 : 0.78;
    }

    // Hollow astronomical reticle (transparent center so the exact target star is never obscured!)
    if (isMover) {
      ctx.beginPath();
      ctx.moveTo(pt.x, pt.y - baseR - 1.5);
      ctx.lineTo(pt.x + baseR + 1.5, pt.y);
      ctx.lineTo(pt.x, pt.y + baseR + 1.5);
      ctx.lineTo(pt.x - baseR - 1.5, pt.y);
      ctx.closePath();
      ctx.strokeStyle = 'rgba(7, 9, 13, 0.88)';
      ctx.lineWidth = 3.0;
      ctx.stroke();
      ctx.strokeStyle = col;
      ctx.lineWidth = isFocused ? 2.0 : 1.5;
      ctx.stroke();
    } else {
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, baseR, 0, Math.PI * 2);
      ctx.strokeStyle = 'rgba(7, 9, 13, 0.88)';
      ctx.lineWidth = 3.0;
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(pt.x, pt.y, baseR, 0, Math.PI * 2);
      ctx.strokeStyle = col;
      ctx.lineWidth = isFocused ? 2.0 : 1.5;
      ctx.stroke();

      // Open exterior crosshair ticks when focused or zoomed in (never crossing center!)
      if (isFocused || (isPriority && state.cam.scale >= 8)) {
        const t0 = baseR + 2.5;
        const t1 = baseR + (isFocused ? 6.5 : 4.8);
        ctx.beginPath();
        ctx.moveTo(pt.x - t1, pt.y); ctx.lineTo(pt.x - t0, pt.y);
        ctx.moveTo(pt.x + t0, pt.y); ctx.lineTo(pt.x + t1, pt.y);
        ctx.moveTo(pt.x, pt.y - t1); ctx.lineTo(pt.x, pt.y - t0);
        ctx.moveTo(pt.x, pt.y + t0); ctx.lineTo(pt.x, pt.y + t1);
        ctx.strokeStyle = isFocused ? '#FFFFFF' : col;
        ctx.lineWidth = isFocused ? 1.5 : 1.1;
        ctx.stroke();
      }
    }

    ctx.restore();
  }

  // Second pass: ONLY ONE collision-avoided frosted-glass callout label per discovery / asteroid
  const s = state.cam.scale;
  const isCompact = state.vw <= 640;
  const maxLabels = isCompact
    ? (s >= 10 ? 10 : s >= 3.2 ? 6 : 3)
    : (s >= 6 ? 24 : s >= 3.2 ? 16 : s >= 1.8 ? 10 : 6);
  const placedBoxes = [];
  let labelsDrawn = 0;

  ctx.save();
  ctx.font = isCompact
    ? '600 11px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif'
    : '600 11.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
  ctx.textBaseline = 'middle';

  const offsets = [
    { dx: 16, dy: -16 },
    { dx: 16, dy: 16 },
    { dx: -16, dy: -16, left: true },
    { dx: -16, dy: 16, left: true },
    { dx: 0, dy: -28, center: true },
    { dx: 0, dy: 28, center: true },
    { dx: 34, dy: -34 },
    { dx: -34, dy: -34, left: true },
    { dx: 34, dy: 34 },
    { dx: -34, dy: 34, left: true },
  ];

  // Reserve screen regions for safe top edge, bottom HUD, and open right-hand ledger
  const minX = 12;
  const minY = isCompact ? 38 : 22;
  const maxY = state.vh - (isCompact ? 186 : 162);
  const maxX = state.discoveriesOpen ? Math.max(300, state.vw - 440) : state.vw - 12;

  for (const item of sorted) {
    const { entry, pt, spanPx, st, isWin, isMover, isHovered, isSelected } = item;
    const isFocused = isHovered || isSelected;
    let labelBox = null;

    if (isFocused || labelsDrawn < maxLabels) {
      const label = formatDiscoverySkyLabel(entry, st);
      const tw = ctx.measureText(label).width;
      const pillW = Math.min(maxX - minX, tw + 16);
      const pillH = 22;

      for (const off of offsets) {
        let bx;
        if (off.left) bx = pt.x + off.dx - pillW;
        else if (off.center) bx = pt.x - pillW * 0.5;
        else bx = pt.x + off.dx;
        let by = pt.y + off.dy - pillH * 0.5;
        if (isFocused) {
          bx = Math.max(minX, Math.min(maxX - pillW, bx));
          by = Math.max(minY, Math.min(maxY - pillH, by));
        }
        const box = { x0: bx, y0: by, x1: bx + pillW, y1: by + pillH };

        if (!isFocused && (box.x0 < minX || box.x1 > maxX || box.y0 < minY || box.y1 > maxY)) {
          continue;
        }
        const pad = 5;
        const collides = placedBoxes.some((b) =>
          !(box.x1 + pad < b.x0 || box.x0 - pad > b.x1 || box.y1 + pad < b.y0 || box.y0 - pad > b.y1)
        );
        if (!collides) {
          labelBox = box;
          break;
        }
      }
      // If focused and all offsets collided, still clamp cleanly on screen without running off edge
      if (!labelBox && isFocused) {
        const bx = Math.max(minX, Math.min(maxX - pillW, pt.x - pillW * 0.5));
        const by = Math.max(minY, Math.min(maxY - pillH, pt.y - 32));
        labelBox = { x0: bx, y0: by, x1: bx + pillW, y1: by + pillH };
      }

      if (labelBox) {
        placedBoxes.push(labelBox);
        if (!isFocused) labelsDrawn += 1;

        const col = isWin ? '#7CE2B2' : st.color;
        const anchorX = Math.max(labelBox.x0 + 4, Math.min(labelBox.x1 - 4, pt.x));
        const anchorY = Math.max(labelBox.y0 + 4, Math.min(labelBox.y1 - 4, pt.y));

        // Clip leader line to the outer perimeter of the hollow reticle (never cross the open center!)
        const isHighLbl = String(entry.confidence || '').toUpperCase() === 'HIGH';
        const isPriorityLbl = st.prio <= 4 || isWin;
        const ringClearR = isMover
          ? (spanPx < 16 ? (isFocused ? 8.8 : isHighLbl ? 7.2 : 6.0) : 5.5)
          : (isFocused ? 9.8 : isPriorityLbl ? 7.6 : 6.2);
        const ldx = anchorX - pt.x;
        const ldy = anchorY - pt.y;
        const ldist = Math.hypot(ldx, ldy);
        if (ldist > ringClearR + 2) {
          const sx = pt.x + (ldx / ldist) * ringClearR;
          const sy = pt.y + (ldy / ldist) * ringClearR;
          ctx.beginPath();
          ctx.moveTo(sx, sy);
          ctx.lineTo(anchorX, anchorY);
          ctx.strokeStyle = isFocused ? col : 'rgba(244, 217, 172, 0.42)';
          ctx.lineWidth = isFocused ? 1.5 : 1;
          ctx.stroke();
        }

        // Frosted dark pill
        ctx.fillStyle = isFocused ? 'rgba(20, 25, 36, 0.96)' : 'rgba(10, 13, 20, 0.86)';
        ctx.beginPath();
        ctx.roundRect(labelBox.x0, labelBox.y0, labelBox.x1 - labelBox.x0, labelBox.y1 - labelBox.y0, 11);
        ctx.fill();
        ctx.strokeStyle = isFocused ? col : 'rgba(255, 255, 255, 0.22)';
        ctx.lineWidth = isFocused ? 1.5 : 1;
        ctx.stroke();

        // Label text
        ctx.fillStyle = isFocused ? '#FFFFFF' : '#F3F6FC';
        ctx.fillText(label, labelBox.x0 + 8, (labelBox.y0 + labelBox.y1) * 0.5 + 0.5);
      }
    }

    rendered.push({
      entry,
      isMover,
      spanPx,
      x: pt.x,
      y: pt.y,
      r: isFocused ? 16 : 13,
      labelBox,
    });
  }

  // Subtle labeled frame around the LMC corner inset when LMC discoveries are active
  // (LMC is in Dorado at RA 5h21m Dec -69.6°, outside the Galactic Center mosaic)
  const hasAnyLmc = entries.some((e) => e.regionId === 'lmc');
  if (hasAnyLmc) {
    const lp0 = worldToScreen(15 / GRID_COLS, 16 / GRID_ROWS);
    const lp1 = worldToScreen(16 / GRID_COLS, 17 / GRID_ROWS);
    const lw = lp1.x - lp0.x;
    const lh = lp1.y - lp0.y;
    if (lp1.x > 0 && lp0.x < state.vw && lp1.y > 0 && lp0.y < state.vh && lw >= 18) {
      ctx.save();
      ctx.setLineDash([4, 4]);
      ctx.strokeStyle = 'rgba(200, 218, 245, 0.36)';
      ctx.lineWidth = 1;
      ctx.strokeRect(lp0.x, lp0.y, lw, lh);
      ctx.setLineDash([]);
      if (lw >= 48) {
        ctx.font = '600 9.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
        ctx.fillStyle = 'rgba(216, 228, 246, 0.68)';
        ctx.textBaseline = 'bottom';
        ctx.fillText('LMC Inset · Dorado', lp0.x + 2, lp0.y - 4);
      }
      ctx.restore();
    }
  }

  // Render ONE clean zoom-to-expand cluster badge for the collapsed LMC MEDIUM movers when zoomed out
  if (lmcCollapsedEntries.length > 0) {
    const lmcU = (15 + 0.5) / GRID_COLS;
    const lmcV = (16 + 0.5) / GRID_ROWS;
    const cpt = worldToScreen(lmcU, lmcV);
    if (cpt.x >= -20 && cpt.x <= state.vw + 20 && cpt.y >= -20 && cpt.y <= state.vh + 20) {
      // Soft glowing cluster ring
      ctx.beginPath();
      ctx.arc(cpt.x, cpt.y, 11 + 2.5 * pulse, 0, Math.PI * 2);
      ctx.strokeStyle = 'rgba(255, 184, 92, 0.52)';
      ctx.lineWidth = 1.4;
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(cpt.x, cpt.y, 8, 0, Math.PI * 2);
      ctx.fillStyle = 'rgba(255, 184, 92, 0.24)';
      ctx.fill();
      ctx.strokeStyle = '#FFB85C';
      ctx.lineWidth = 1.4;
      ctx.stroke();

      const lbl = isCompact
        ? `☄ LMC · ${lmcCollapsedEntries.length} MED (zoom)`
        : `☄ LMC · ${lmcCollapsedEntries.length} MEDIUM tracks · Click to zoom`;
      const tw = ctx.measureText(lbl).width;
      const pillW = tw + 16;
      const pillH = 22;
      const bx = Math.max(minX, Math.min(maxX - pillW, cpt.x - pillW * 0.5));
      let by = cpt.y - 30;
      if (by < minY) by = cpt.y + 18;
      by = Math.max(minY, Math.min(maxY - pillH, by));
      const box = { x0: bx, y0: by, x1: bx + pillW, y1: by + pillH };
      placedBoxes.push(box);

      ctx.fillStyle = 'rgba(14, 17, 25, 0.88)';
      ctx.beginPath();
      ctx.roundRect(box.x0, box.y0, pillW, pillH, 11);
      ctx.fill();
      ctx.strokeStyle = 'rgba(255, 184, 92, 0.58)';
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.fillStyle = '#FFE4B8';
      ctx.fillText(lbl, box.x0 + 8, (box.y0 + box.y1) * 0.5 + 0.5);

      clusterBadges.push({ u: lmcU, v: lmcV, targetScale: 8.5, x: cpt.x, y: cpt.y, box });
    }
  }

  ctx.restore();
  state.renderedDiscoveryPins = rendered;
  state.renderedMoverObsMarkers = obsMarkers;
  state.renderedClusterBadges = clusterBadges;
  state.lastDiscoveryLabelBoxes = placedBoxes;
  return true;
}

function hitTestDiscoveryPin(sx, sy) {
  if (!state.showDiscoveriesOnSky) return null;
  // 0. Check zoom-to-expand cluster badges (e.g. collapsed LMC MEDIUM movers)
  for (const cb of state.renderedClusterBadges || []) {
    const b = cb.box;
    if ((b && sx >= b.x0 - 2 && sx <= b.x1 + 2 && sy >= b.y0 - 2 && sy <= b.y1 + 2) ||
        Math.hypot(cb.x - sx, cb.y - sy) <= 18) {
      return { kind: 'cluster', u: cb.u, v: cb.v, targetScale: cb.targetScale };
    }
  }
  // 1. Check label pills first (highest priority entries are earlier in renderedDiscoveryPins)
  for (const pin of state.renderedDiscoveryPins) {
    const b = pin.labelBox;
    if (b && sx >= b.x0 - 2 && sx <= b.x1 + 2 && sy >= b.y0 - 2 && sy <= b.y1 + 2) {
      return { kind: 'entry', entry: pin.entry, isMover: pin.isMover, spanPx: pin.spanPx };
    }
  }
  // 2. Check individual asteroid observation markers (returns specific tapped observation!)
  if (state.renderedMoverObsMarkers.length > 0) {
    let bestObs = null;
    let bestObsScore = 15 * 15;
    for (const m of state.renderedMoverObsMarkers) {
      const dx = m.x - sx;
      const dy = m.y - sy;
      const d2 = dx * dx + dy * dy;
      if (d2 <= bestObsScore) {
        bestObsScore = d2;
        bestObs = m;
      }
    }
    if (bestObs) {
      return { kind: 'obs', entry: bestObs.entry, obs: bestObs.obs, obsIndex: bestObs.obsIndex };
    }
  }
  // 3. Check marker pins by distance (prioritizing closest / highest-priority within 16px)
  let best = null;
  let bestDist2 = 16 * 16;
  for (const pin of state.renderedDiscoveryPins) {
    const dx = pin.x - sx;
    const dy = pin.y - sy;
    const d2 = dx * dx + dy * dy;
    if (d2 <= bestDist2) {
      bestDist2 = d2;
      best = pin;
    }
  }
  return best ? { kind: 'entry', entry: best.entry, isMover: best.isMover, spanPx: best.spanPx } : null;
}

function getMaxVisibleTier() {
  const s = state.cam.scale;
  if (s >= 2.6) return 3; // All 100 stars in view
  if (s >= 1.55) return 2; // 40 stars
  return 1; // 12 iconic marquee stars at 1x overview
}

function getMaxPersistentLabels() {
  const s = state.cam.scale;
  if (s >= 4.0) return 22;
  if (s >= 2.6) return 14;
  if (s >= 1.55) return 8;
  return 5;
}

function drawFamousStars(ctx, now) {
  let keepAnimating = false;
  const maxTier = getMaxVisibleTier();
  const maxLabels = getMaxPersistentLabels();
  const placedBoxes = [];
  let labelsDrawn = 0;

  // Only plot astrometrically matched stars on the sky (never decorative un-matched guide stars!)
  const visible = [];
  for (const star of state.famousStars) {
    if (!star || star.verifiedCatalogMatch !== true) continue;
    const unlockedAt = state.famousUnlockedAt.get(star.id);
    if (unlockedAt === undefined) continue;
    const isFocused = star.id === state.selectedStarId || star.id === state.hoveredStarId;
    if (!isFocused && star.tier > maxTier) continue;

    const pt = worldToScreen(star.u, star.v);
    if (pt.x < -30 || pt.x > state.vw + 30 || pt.y < -30 || pt.y > state.vh + 30) continue;
    visible.push({ star, pt, unlockedAt, isFocused });
  }

  visible.sort((a, b) => {
    if (a.isFocused !== b.isFocused) return a.isFocused ? -1 : 1;
    return a.star.tier - b.star.tier;
  });

  ctx.font = '500 12.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
  ctx.textBaseline = 'middle';

  for (const { star, pt, unlockedAt, isFocused } of visible) {
    const isSelected = star.id === state.selectedStarId;
    const isHovered = star.id === state.hoveredStarId;

    // Gentle unlock pulse (900ms) when newly revealed during a scan
    let pulseScale = 1.0;
    let appearAlpha = 1.0;
    if (unlockedAt > 0 && !prefersReducedMotion) {
      const age = now - unlockedAt;
      if (age < 900) {
        keepAnimating = true;
        appearAlpha = smoothstep(0, 260, age);
        pulseScale = 1.0 + Math.sin((age / 900) * Math.PI) * 0.7;
      } else {
        state.famousUnlockedAt.set(star.id, 0);
      }
    }

    const baseRingR = star.tier === 1 ? 5.2 : star.tier === 2 ? 4.3 : 3.6;
    const ringR = (isSelected || isHovered ? 7.2 : baseRingR) * pulseScale;

    ctx.save();
    ctx.globalAlpha = appearAlpha * (isFocused ? 1.0 : star.tier === 1 ? 0.92 : 0.72);

    // Subtle dark halo behind ring for contrast over bright star clouds
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, ringR + 1.4, 0, Math.PI * 2);
    ctx.strokeStyle = 'rgba(7, 9, 13, 0.55)';
    ctx.lineWidth = 2.4;
    ctx.stroke();

    // Thin hollow open-center starlight reticle (never hides the star it marks!)
    ctx.beginPath();
    ctx.arc(pt.x, pt.y, ringR, 0, Math.PI * 2);
    ctx.strokeStyle = isSelected || isHovered ? '#FFF0D6' : (star.colorHex || '#F4D9AC');
    ctx.lineWidth = isSelected || isHovered ? 1.6 : 1.2;
    ctx.stroke();

    // Label placement with screen-space collision avoidance (tries right, left, above, below)
    const wantsLabel = isFocused || (labelsDrawn < maxLabels && star.tier <= maxTier);
    if (wantsLabel) {
      const textW = ctx.measureText(star.name).width;
      const topSafe = state.vw <= 640 ? 34 : 24;
      const botSafe = state.vh - (state.vw <= 640 ? 154 : 138);
      const candidates = [
        { lx: pt.x + ringR + 8, ly: pt.y },
        { lx: pt.x - ringR - 8 - textW, ly: pt.y },
        { lx: pt.x - textW * 0.5, ly: pt.y - ringR - 12 },
        { lx: pt.x - textW * 0.5, ly: pt.y + ringR + 12 },
      ];
      let chosen = null;
      for (const c of candidates) {
        const box = { x0: c.lx - 4, y0: c.ly - 10, x1: c.lx + textW + 6, y1: c.ly + 10 };
        const clearOfChrome =
          c.ly > topSafe &&
          c.ly < botSafe &&
          box.x0 >= 8 &&
          box.x1 <= state.vw - 12;
        if (!isFocused && !clearOfChrome) continue;
        const hitsOtherRing = !isFocused && visible.some((other) =>
          other.star.id !== star.id &&
          other.pt.x + 8 >= box.x0 && other.pt.x - 8 <= box.x1 &&
          other.pt.y + 8 >= box.y0 && other.pt.y - 8 <= box.y1
        );
        const collidesWithDiscovery = !isFocused && state.showDiscoveriesOnSky && (state.lastDiscoveryLabelBoxes || []).some((b) =>
          !(box.x1 + 6 < b.x0 || box.x0 - 6 > b.x1 || box.y1 + 6 < b.y0 || box.y0 - 6 > b.y1)
        );
        const collides = hitsOtherRing || collidesWithDiscovery || (!isFocused && placedBoxes.some((b) =>
          !(box.x1 + 4 < b.x0 || box.x0 - 4 > b.x1 || box.y1 + 4 < b.y0 || box.y0 - 4 > b.y1)
        ));
        if (isFocused || !collides) {
          chosen = { lx: c.lx, ly: c.ly, box };
          break;
        }
      }

      if (chosen) {
        placedBoxes.push(chosen.box);
        if (!isFocused) labelsDrawn += 1;

        ctx.shadowColor = 'rgba(4, 6, 10, 0.94)';
        ctx.shadowBlur = 8;
        ctx.fillStyle = isFocused ? '#FFF0D6' : 'rgba(245, 245, 247, 0.92)';
        ctx.fillText(star.name, chosen.lx, chosen.ly);
      }
    }

    ctx.restore();
  }

  return keepAnimating;
}

// ---------------------------------------------------------------------------
// Hit Testing (Famous Stars -> Processed Tiles -> Unprocessed Tiles)
// ---------------------------------------------------------------------------
function hitTestFamousStar(sx, sy) {
  const maxTier = getMaxVisibleTier();
  let best = null;
  let bestDist2 = 22 * 22; // 44px invisible Apple touch target!

  for (const star of state.famousStars) {
    if (!star || star.verifiedCatalogMatch !== true) continue;
    if (!state.famousUnlockedAt.has(star.id)) continue;
    const isFocused = star.id === state.selectedStarId;
    if (!isFocused && star.tier > maxTier) continue;

    const pt = worldToScreen(star.u, star.v);
    const dx = pt.x - sx;
    const dy = pt.y - sy;
    const d2 = dx * dx + dy * dy;
    if (d2 < bestDist2) {
      bestDist2 = d2;
      best = star;
    }
  }
  return best;
}

function positionPopoverBeside(el, anchorX, anchorY, cardW, cardH) {
  if (state.vw <= 640) return; // Mobile uses CSS bottom sheet
  const gap = 22;
  const pad = 20;
  const topMin = 76;
  const bottomReserve = 178; // Always clear of the floating bottom HUD
  const availH = Math.max(280, state.vh - topMin - bottomReserve);
  const effectiveH = Math.min(cardH, availH);

  let left = anchorX + gap;
  if (left + cardW > state.vw - pad) {
    left = anchorX - cardW - gap;
  }
  left = Math.max(pad, Math.min(state.vw - cardW - pad, left));

  let top = anchorY - effectiveH * 0.45;
  top = Math.max(topMin, Math.min(state.vh - effectiveH - bottomReserve, top));

  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;
}

// ---------------------------------------------------------------------------
// Tile Inspector Card
// ---------------------------------------------------------------------------
function openTileInspector(cell, clickX, clickY) {
  closeStarCard();
  hideUnprocessedTip();
  closeSkyMenu();

  const idx = cell.gy * GRID_COLS + cell.gx;
  state.selectedTileIdx = idx;
  state.highlightedDot = null;
  tilePhotoHighlight.classList.remove('visible');

  // Actual 256x256 Roman/Hubble high-res tile closeup (or client-side panorama crop in static GitHub Pages mode!)
  if (IS_STATIC_PAGES && state.skyImg) {
    const off = document.createElement('canvas');
    off.width = 256;
    off.height = 256;
    const octx = off.getContext('2d');
    const sx = (cell.gx / GRID_COLS) * state.imgWidth;
    const sy = (cell.gy / GRID_ROWS) * state.imgHeight;
    octx.drawImage(state.skyImg, sx, sy, state.imgWidth / GRID_COLS, state.imgHeight / GRID_ROWS, 0, 0, 256, 256);
    tilePhoto.src = off.toDataURL('image/jpeg', 0.9);
  } else {
    tilePhoto.src = `/api/tile-image/${cell.sampleCol}/${cell.sampleRow}`;
  }
  tileStarCount.textContent = `${Number(cell.stars).toLocaleString()} stars`;

  const [blue, white, warm, red] = cell.colors || [0, 0, 0, 0];
  const sum = Math.max(1, blue + white + warm + red);
  const pBlue = Math.round(((blue + white) / sum) * 100);
  const pSun = Math.round((warm / sum) * 100);
  const pRed = Math.max(0, 100 - pBlue - pSun);

  barBlue.style.width = `${pBlue}%`;
  barSun.style.width = `${pSun}%`;
  barRed.style.width = `${pRed}%`;
  pctBlue.textContent = `${pBlue}%`;
  pctSun.textContent = `${pSun}%`;
  pctRed.textContent = `${pRed}%`;

  // Brightest stars chips (click to spotlight exact star!)
  tileBrightestList.innerHTML = '';
  const topStars = (cell.topStars || []).slice(0, 4);
  if (topStars.length === 0) {
    const empty = document.createElement('span');
    empty.className = 'dust-note';
    empty.textContent = 'Mostly quiet dark dust clouds in this patch.';
    tileBrightestList.appendChild(empty);
  } else {
    topStars.forEach((dot, i) => {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'star-chip';
      const swatch = document.createElement('span');
      swatch.className = 'swatch';
      swatch.style.background = STAR_COLORS[dot.c] || '#FFF0D6';
      btn.appendChild(swatch);
      btn.appendChild(document.createTextNode(`Star #${i + 1} · ${COLOR_NAMES[dot.c] || 'Ivory'}`));
      btn.addEventListener('click', () => {
        tileBrightestList.querySelectorAll('.star-chip').forEach((c) => c.classList.remove('active'));
        btn.classList.add('active');
        state.highlightedDot = { u: dot.u, v: dot.v };
        // Also highlight relative spot inside the closeup photograph
        const relX = Math.max(8, Math.min(92, (dot.u * GRID_COLS - cell.gx) * 100));
        const relY = Math.max(8, Math.min(92, (dot.v * GRID_ROWS - cell.gy) * 100));
        tilePhotoHighlight.style.left = `${relX}%`;
        tilePhotoHighlight.style.top = `${relY}%`;
        tilePhotoHighlight.classList.add('visible');
        requestRender();
      });
      tileBrightestList.appendChild(btn);
    });
  }

  // Nearby famous stars inside or adjacent to this tile
  const uCenter = (cell.gx + 0.5) / GRID_COLS;
  const vCenter = (cell.gy + 0.5) / GRID_ROWS;
  const nearby = state.famousStars
    .filter((s) => state.famousUnlockedAt.has(s.id))
    .map((s) => ({ s, d: Math.hypot(s.u - uCenter, s.v - vCenter) }))
    .filter((x) => x.d < 0.085)
    .sort((a, b) => a.d - b.d)
    .slice(0, 4);

  if (nearby.length > 0) {
    tileFamousSection.hidden = false;
    tileFamousList.innerHTML = '';
    for (const { s } of nearby) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'star-chip';
      btn.innerHTML = `<span class="swatch" style="background:${s.colorHex}"></span>${escapeHtml(s.name)}`;
      btn.addEventListener('click', () => openFamousStar(s, true));
      tileFamousList.appendChild(btn);
    }
  } else {
    tileFamousSection.hidden = true;
  }

  positionPopoverBeside(tileCard, clickX, clickY, 360, 640);
  tileCard.classList.add('open');
  requestRender();
}

function closeTileInspector() {
  tileCard.classList.remove('open');
  state.selectedTileIdx = null;
  state.highlightedDot = null;
  tilePhotoHighlight.classList.remove('visible');
  requestRender();
}

function showUnprocessedTip(sx, sy) {
  closeInspectors();
  unprocessedTip.style.left = `${Math.max(140, Math.min(state.vw - 140, sx))}px`;
  unprocessedTip.style.top = `${Math.max(120, sy)}px`;
  tipStartBtn.hidden = state.mode === 'scanning';
  unprocessedTip.classList.add('open');
  clearTimeout(unprocessedTip._timer);
  unprocessedTip._timer = setTimeout(hideUnprocessedTip, 3500);
}

function hideUnprocessedTip() {
  unprocessedTip.classList.remove('open');
}

// ---------------------------------------------------------------------------
// Famous Star Editorial Story Card & Navigation
// ---------------------------------------------------------------------------
function openFamousStar(star, glide = true) {
  closeTileInspector();
  hideUnprocessedTip();
  closeSkyMenu();

  state.selectedStarId = star.id;
  starNameEl.textContent = star.name;
  starSubtitleEl.textContent = star.subtitle;
  starOrbEl.style.background = `radial-gradient(circle at 35% 35%, #FFFFFF 0%, ${star.colorHex} 52%, rgba(7,9,13,0.9) 100%)`;
  starStoryEl.textContent = star.story;
  starDistanceEl.textContent = star.distanceLy;
  starColorEl.textContent = star.color;
  starConstellationEl.textContent = star.constellation;
  starRegionEl.textContent = star.region;

  if (glide) {
    const targetScale = Math.max(state.cam.scale, 1.85);
    // Offset slightly right of center so the star sits gracefully beside the left/right card
    const pxScale = Math.max(state.vw / state.imgWidth, state.vh / state.imgHeight) * targetScale;
    const offsetU = state.vw > 640 ? (110 / (state.imgWidth * pxScale)) : 0;
    animateCameraTo(star.u + offsetU, star.v, targetScale, 700);
  }

  // Position cleanly on the right-of-center side while keeping star visible
  const targetX = state.vw > 640 ? state.vw * 0.52 : state.vw * 0.5;
  const targetY = state.vh * 0.45;
  positionPopoverBeside(starCard, targetX, targetY, 332, 410);
  starCard.classList.add('open');
  requestRender();
}

function closeStarCard() {
  starCard.classList.remove('open');
  state.selectedStarId = null;
  requestRender();
}

function browseFamousStar(delta) {
  const unlocked = state.famousStars.filter((s) => state.famousUnlockedAt.has(s.id));
  if (unlocked.length === 0) return;
  const curIdx = unlocked.findIndex((s) => s.id === state.selectedStarId);
  const nextIdx = curIdx === -1 ? 0 : (curIdx + delta + unlocked.length) % unlocked.length;
  openFamousStar(unlocked[nextIdx], true);
}

function openMoverObservationCard(entry, obsIndex, anchorX, anchorY) {
  if (!moverObsCard || !entry || !Array.isArray(entry.trackPoints) || entry.trackPoints.length === 0) return;
  closeTileInspector();
  closeStarCard();
  hideUnprocessedTip();
  closeSkyMenu();

  const total = entry.trackPoints.length;
  const idx = ((obsIndex % total) + total) % total;
  const obs = entry.trackPoints[idx];
  state.selectedMoverObs = { entry, obsIndex: idx };
  state.selectedDiscoveryId = entry.id;

  const spdStr = Number.isFinite(entry.speedArcsecHr) ? `${Number(entry.speedArcsecHr).toFixed(1)}"/hr` : 'Moving';
  const conf = String(entry.confidence || 'MEDIUM').toUpperCase();
  const reporter = String(entry.reportedBy || entry.discoveredBy?.host || 'community').trim();

  if (moverObsKicker) moverObsKicker.innerHTML = `<span>☄</span> Observation ${idx + 1} of ${total}`;
  if (moverObsTitle) moverObsTitle.textContent = entry.name || 'Asteroid Track';
  if (moverObsSub) moverObsSub.textContent = `${spdStr} · ${conf} CONF · ${entry.threatClass || 'Unassessed · Needs Orbit'}`;
  if (moverObsTime) moverObsTime.textContent = obs.startTime ? obs.startTime.replace('T', ' ').replace(/\.\d+Z$/, ' UTC') : `Epoch ${obs.epoch || idx + 1}`;
  if (moverObsElapsed) moverObsElapsed.textContent = `T + ${Number(obs.hours || 0).toFixed(2)} h`;
  if (moverObsCoords) moverObsCoords.textContent = `${Number(obs.raDeg || 0).toFixed(5)}°, ${Number(obs.decDeg || 0).toFixed(5)}°`;
  if (moverObsSnr) moverObsSnr.textContent = Number.isFinite(obs.peakSnr) ? `SNR ${Number(obs.peakSnr).toFixed(1)}` : '—';
  if (moverObsDet) moverObsDet.textContent = obs.detector || entry.archiveName || 'WFI';
  if (moverObsReporter) {
    if (/^[A-Za-z0-9_-]{1,39}$/.test(reporter)) {
      moverObsReporter.innerHTML = `<a class="ledger-reported-link" href="https://github.com/${encodeURIComponent(reporter)}" target="_blank" rel="noopener noreferrer">@${escapeHtml(reporter)} ↗</a>`;
    } else {
      moverObsReporter.textContent = reporter;
    }
  }

  const uv = projectRaDecToSkyUv(entry.regionId, entry.tile?.gx, entry.tile?.gy, obs.raDeg, obs.decDeg, entry.id);
  const pt = worldToScreen(uv.u, uv.v);
  positionPopoverBeside(moverObsCard, anchorX ?? pt.x, anchorY ?? pt.y, 332, 410);
  moverObsCard.classList.add('open');
  requestRender();
}

function closeMoverObsCard() {
  moverObsCard?.classList.remove('open');
  state.selectedMoverObs = null;
  requestRender();
}

function closeInspectors() {
  closeTileInspector();
  closeStarCard();
  closeMoverObsCard();
  hideUnprocessedTip();
}

// ---------------------------------------------------------------------------
// Searchable 100 Famous Stars List
// ---------------------------------------------------------------------------
function updateFamousListDom() {
  const q = (famousSearch.value || '').trim().toLowerCase();
  const filtered = state.famousStars.filter((s) =>
    !q ||
    s.name.toLowerCase().includes(q) ||
    s.constellation.toLowerCase().includes(q) ||
    s.subtitle.toLowerCase().includes(q)
  );

  famousListEl.innerHTML = '';
  for (const star of filtered) {
    const unlocked = state.famousUnlockedAt.has(star.id);
    const row = document.createElement('button');
    row.type = 'button';
    row.className = `famous-row${unlocked ? '' : ' locked'}`;
    row.innerHTML = `
      <span class="famous-dot" style="background:${star.colorHex}"></span>
      <span class="famous-row-meta">
        <span class="famous-row-name">${escapeHtml(star.name)}</span>
        <span class="famous-row-sub">${escapeHtml(star.constellation)} · ${escapeHtml(star.distanceLy)}</span>
      </span>
    `;
    row.addEventListener('click', () => {
      if (!unlocked) {
        showCaption(`${star.name} will unlock as its sky patch is scanned.`, 2800);
        return;
      }
      openFamousStar(star, true);
    });
    famousListEl.appendChild(row);
  }
}

function closeSkyMenu() {
  skyMenu?.classList.remove('open');
  skyMenuBtn?.setAttribute('aria-expanded', 'false');
  famousDrawer?.classList.remove('open');
  if (skyMenuMain) skyMenuMain.hidden = false;
}

// ---------------------------------------------------------------------------
// Planet Hunter Floating Right-Hand Sheet
// ---------------------------------------------------------------------------
function openPlanetSheet() {
  closeInspectors();
  closeSkyMenu();
  state.planetOpen = true;
  planetSheet.classList.add('open');
  skyScrim.classList.add('active');
  renderPlanetSheet();

  // Gently frame the selected sky region on the unobstructed left side
  const reg = state.config.regions.find((r) => r.id === state.selectedRegionId);
  if (reg?.skyFocus && state.starDbLoaded) {
    const pxScale = getPxScale();
    const shiftU = state.vw > 640 ? (200 / (state.imgWidth * pxScale)) : 0;
    animateCameraTo(reg.skyFocus.u + shiftU, reg.skyFocus.v, Math.max(state.cam.scale, 1.35), 700);
  }
}

function closePlanetSheet() {
  state.planetOpen = false;
  planetSheet.classList.remove('open');
  skyScrim.classList.remove('active');
}

function renderPlanetSheet() {
  planetBody.innerHTML = '';

  // State 1: Star DB not loaded yet
  if (!state.starDbLoaded) {
    planetBody.innerHTML = `
      <p class="sheet-intro" style="color: var(--primary); font-weight: 550; font-size: 17px;">First, let’s find the stars.</p>
      <p class="sheet-intro">Once your star library is ready, you can look for tiny changes in their light that might reveal a hidden planet.</p>
      <button id="planet-go-explore" class="btn btn-primary full-width" type="button">Explore the sky</button>
    `;
    document.getElementById('planet-go-explore').addEventListener('click', () => {
      closePlanetSheet();
      if (state.presavedData) loadPresavedInstant();
      else startLiveRustScan();
    });
    return;
  }

  // State 2: Live Planet Search running
  if (state.planetScanning) {
    const prog = state.planetProgress || { pct: 10, starsChecked: 0, totalStars: 20000, signalsSoFar: 0, status: 'Looking for changes in starlight...' };
    planetBody.innerHTML = `
      <div class="planet-live-box">
        <div class="planet-live-title">Looking for changes in starlight</div>
        <div class="progress-track"><div class="progress-fill" style="width:${prog.pct}%"></div></div>
        <div class="planet-live-stats">
          <span>${Number(prog.starsChecked).toLocaleString()} stars checked</span>
          <span class="sub">${Number(prog.signalsSoFar).toLocaleString()} interesting signals so far</span>
        </div>
        <p class="dust-note">${escapeHtml(prog.status || 'We’re comparing pictures taken at different times to see which stars changed.')}</p>
        <div style="display:flex; gap:10px; margin-top:4px;">
          <button id="planet-cancel-btn" class="btn btn-subtle" type="button">Stop search</button>
          <button id="planet-keep-exploring" class="btn btn-ghost" type="button">Continue exploring</button>
        </div>
      </div>
    `;
    document.getElementById('planet-cancel-btn').addEventListener('click', stopPlanetScan);
    document.getElementById('planet-keep-exploring').addEventListener('click', closePlanetSheet);
    return;
  }

  // State 3: Region Selector + Results (if already scanned)
  const intro = document.createElement('p');
  intro.className = 'sheet-intro';
  intro.textContent = 'Some planets reveal themselves through a brief change in a distant star’s light.';
  planetBody.appendChild(intro);

  const label = document.createElement('div');
  label.className = 'section-heading';
  label.textContent = 'Where would you like to look?';
  planetBody.appendChild(label);

  const regionList = document.createElement('div');
  regionList.className = 'region-list';
  for (const reg of state.config.regions) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = `region-option${reg.id === state.selectedRegionId ? ' selected' : ''}`;
    btn.disabled = !reg.available;
    btn.innerHTML = `
      <span class="radio-dot"></span>
      <span>
        <span class="region-name">${escapeHtml(reg.name)}</span>
        <span class="region-desc" style="display:block;">${escapeHtml(reg.description)}${reg.available ? ` · ${reg.totalStars.toLocaleString()} stars ready` : ' · Observations not downloaded yet'}</span>
      </span>
    `;
    btn.addEventListener('click', () => {
      state.selectedRegionId = reg.id;
      renderPlanetSheet();
      if (reg.skyFocus) {
        const pxScale = getPxScale();
        const shiftU = state.vw > 640 ? (200 / (state.imgWidth * pxScale)) : 0;
        animateCameraTo(reg.skyFocus.u + shiftU, reg.skyFocus.v, Math.max(state.cam.scale, 1.35), 700);
      }
    });
    regionList.appendChild(btn);
  }
  planetBody.appendChild(regionList);

  const activeRegion = state.config.regions.find((r) => r.id === state.selectedRegionId);
  const startBtn = document.createElement('button');
  startBtn.type = 'button';
  startBtn.className = 'btn btn-primary full-width';
  startBtn.disabled = !activeRegion || !activeRegion.available;
  const cached = state.planetResultsByRegion.get(state.selectedRegionId);
  startBtn.textContent = cached ? 'Run fresh planet search' : 'Start planet search';
  startBtn.addEventListener('click', () => startPlanetScan(state.selectedRegionId));
  planetBody.appendChild(startBtn);

  // If results exist (either just scanned or pre-existing), render hobbyist Signal Cards
  if (cached) {
    const resHead = document.createElement('div');
    resHead.className = 'section-heading';
    resHead.style.marginTop = '6px';
    resHead.textContent = `${cached.totalSignals} interesting signals across ${cached.totalStarsChecked.toLocaleString()} stars`;
    planetBody.appendChild(resHead);

    for (const cand of cached.candidates) {
      planetBody.appendChild(buildSignalCard(cand));
    }
  } else if (activeRegion?.existingSignals > 0) {
    const viewSaved = document.createElement('button');
    viewSaved.type = 'button';
    viewSaved.className = 'btn btn-subtle full-width';
    viewSaved.textContent = `View ${activeRegion.existingSignals} saved signals`;
    viewSaved.addEventListener('click', () => fetchExistingCandidates(state.selectedRegionId));
    planetBody.appendChild(viewSaved);
  }
}

async function fetchExistingCandidates(regionId) {
  try {
    const resp = await fetch(`/api/planets/candidates?sector=${encodeURIComponent(regionId)}`);
    if (!resp.ok) return;
    const data = await resp.json();
    state.planetResultsByRegion.set(regionId, data);
    renderPlanetSheet();
  } catch {
    // ignore
  }
}

function startPlanetScan(regionId) {
  stopPlanetScan();
  state.planetScanning = true;
  state.planetProgress = {
    pct: 6,
    starsChecked: 0,
    totalStars: 20000,
    signalsSoFar: 0,
    status: 'Opening Roman telescope time-series archive...',
  };
  renderPlanetSheet();

  const sse = new EventSource(`/api/planets/scan?sector=${encodeURIComponent(regionId)}`);
  state.planetSse = sse;

  sse.addEventListener('progress', (ev) => {
    try {
      state.planetProgress = JSON.parse(ev.data);
      renderPlanetSheet();
    } catch {
      // ignore
    }
  });

  sse.addEventListener('complete', (ev) => {
    sse.close();
    state.planetSse = null;
    state.planetScanning = false;
    try {
      const data = JSON.parse(ev.data);
      state.planetResultsByRegion.set(regionId, data);
    } catch {
      // ignore
    }
    renderPlanetSheet();
  });

  sse.addEventListener('error', () => {
    if (state.planetSse) {
      state.planetSse.close();
      state.planetSse = null;
    }
    state.planetScanning = false;
    renderPlanetSheet();
  });
}

function stopPlanetScan() {
  if (state.planetSse) {
    state.planetSse.close();
    state.planetSse = null;
  }
  state.planetScanning = false;
  if (state.planetOpen) renderPlanetSheet();
}

function buildSignalCard(cand) {
  const card = document.createElement('article');
  card.className = 'signal-card';

  const badgeClass = cand.kind === 'microlensing' || cand.kind === 'transit' ? 'signal-badge' : 'signal-badge muted';

  card.innerHTML = `
    <div class="signal-card-top">
      <span class="${badgeClass}">${escapeHtml(cand.signalBadge)}</span>
      <span style="font-size:12px; color:var(--tertiary);">${escapeHtml(cand.friendlyName)}</span>
    </div>
    <div class="signal-main">
      <canvas class="stamp-canvas" width="84" height="84" aria-label="Roman telescope closeup of star"></canvas>
      <div class="signal-copy">
        <h4>${escapeHtml(cand.headline)}</h4>
        <p>${escapeHtml(cand.summary)}</p>
      </div>
    </div>
    <div class="lc-wrap">
      <div class="lc-label">
        <span>Brightness over time</span>
        <span>${cand.epochCount} telescope pictures${cand.spanHours > 0 ? ` · ${cand.spanHours}h` : ''}</span>
      </div>
      <canvas class="lc-canvas" width="340" height="76"></canvas>
    </div>
    <div class="signal-foot">
      <span>${escapeHtml(cand.catalogLabel)}</span>
      <span style="color:var(--tertiary);">${cand.amplitudePct > 0 ? `~${cand.amplitudePct}% brightness change` : ''}</span>
    </div>
    <details class="signal-explainer">
      <summary>How could this reveal a planet?</summary>
      <p>${
        cand.kind === 'transit' || cand.kind === 'eclipse'
          ? 'When a planet or companion passes directly in front of its star from our view, it briefly blocks a tiny fraction of starlight—creating a gentle dip before returning to normal.'
          : 'Gravity can bend light like a magnifying glass. If a planet travels with the object passing in front, it can leave a smaller, extra ripple in the starlight we see.'
      }</p>
      <p style="color:var(--tertiary);">${escapeHtml(cand.catalogDetail)} Automated signals always need follow-up observations to confirm.</p>
    </details>
  `;

  // Render real native Roman Space Telescope sky closeup!
  const stampCanvas = card.querySelector('.stamp-canvas');
  drawRomanStamp(stampCanvas, cand.stamp, cand.stampSize);

  // Render real measured light-curve points + fitted curve (preserving real gaps!)
  const lcCanvas = card.querySelector('.lc-canvas');
  drawLightCurve(lcCanvas, cand.lightCurve);

  return card;
}

function drawRomanStamp(canvas, pixels, size) {
  const ctx = canvas.getContext('2d');
  ctx.fillStyle = '#0a0c12';
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  if (!Array.isArray(pixels) || !size || pixels.length !== size * size) {
    // Graceful soft star fallback if stamp missing
    const g = ctx.createRadialGradient(42, 42, 2, 42, 42, 34);
    g.addColorStop(0, '#FFF7EA');
    g.addColorStop(0.25, '#F4D9AC');
    g.addColorStop(1, '#0a0c12');
    ctx.fillStyle = g;
    ctx.fillRect(0, 0, 84, 84);
    return;
  }

  // Robust percentile asinh stretch (makes real Roman float32 pixels look photographic!)
  const sorted = pixels.filter(Number.isFinite).slice().sort((a, b) => a - b);
  const lo = sorted[Math.floor(sorted.length * 0.12)] ?? 0;
  const hi = sorted[Math.floor(sorted.length * 0.992)] ?? (lo + 1);
  const span = Math.max(1e-5, hi - lo);

  const off = document.createElement('canvas');
  off.width = size;
  off.height = size;
  const octx = off.getContext('2d');
  const imgData = octx.createImageData(size, size);

  for (let i = 0; i < pixels.length; i++) {
    const val = Number.isFinite(pixels[i]) ? pixels[i] : lo;
    const norm = Math.max(0, (val - lo) / span);
    const s = Math.asinh(norm * 6.0) / Math.asinh(6.0);
    const v = Math.max(0, Math.min(1, s));
    // Warm starlight photographic palette
    imgData.data[i * 4 + 0] = Math.round(10 + v * 245);
    imgData.data[i * 4 + 1] = Math.round(12 + Math.pow(v, 1.08) * 228);
    imgData.data[i * 4 + 2] = Math.round(20 + Math.pow(v, 1.28) * 195);
    imgData.data[i * 4 + 3] = 255;
  }
  octx.putImageData(imgData, 0, 0);

  ctx.imageSmoothingEnabled = true;
  ctx.drawImage(off, 0, 0, canvas.width, canvas.height);

  // Subtle target reticle
  ctx.strokeStyle = 'rgba(244, 217, 172, 0.45)';
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.arc(canvas.width / 2, canvas.height / 2, 12, 0, Math.PI * 2);
  ctx.stroke();
}

function drawLightCurve(canvas, points) {
  const ctx = canvas.getContext('2d');
  const w = canvas.width;
  const h = canvas.height;
  ctx.clearRect(0, 0, w, h);

  if (!Array.isArray(points) || points.length === 0) return;

  const padX = 14;
  const padY = 12;
  const minT = points[0].hours;
  const maxT = Math.max(minT + 0.01, points[points.length - 1].hours);

  let minF = Infinity;
  let maxF = -Infinity;
  for (const p of points) {
    minF = Math.min(minF, p.relFlux);
    maxF = Math.max(maxF, p.relFlux);
    if (p.modelFlux !== null) {
      minF = Math.min(minF, p.modelFlux);
      maxF = Math.max(maxF, p.modelFlux);
    }
  }
  const margin = Math.max(0.02, (maxF - minF) * 0.22);
  minF -= margin;
  maxF += margin;

  const mapX = (t) => padX + ((t - minT) / (maxT - minT)) * (w - padX * 2);
  const mapY = (f) => h - padY - ((f - minF) / (maxF - minF)) * (h - padY * 2);

  // Subtle baseline (relFlux = 1.0)
  const y1 = mapY(1.0);
  if (y1 >= padY && y1 <= h - padY) {
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.10)';
    ctx.setLineDash([3, 4]);
    ctx.lineWidth = 1;
    ctx.beginPath();
    ctx.moveTo(padX, y1);
    ctx.lineTo(w - padX, y1);
    ctx.stroke();
    ctx.setLineDash([]);
  }

  // Smooth fitted curve ONLY when valid model points exist (preserving observation gaps)
  const hasModel = points.some((p) => p.modelFlux !== null);
  if (hasModel) {
    ctx.strokeStyle = 'rgba(244, 217, 172, 0.85)';
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    let penDown = false;
    let prevT = null;
    const gapLimit = Math.max(1.5, (maxT - minT) * 0.28);
    for (const p of points) {
      if (p.modelFlux === null) {
        penDown = false;
        continue;
      }
      const x = mapX(p.hours);
      const y = mapY(p.modelFlux);
      if (!penDown || (prevT !== null && p.hours - prevT > gapLimit)) {
        ctx.moveTo(x, y);
        penDown = true;
      } else {
        ctx.lineTo(x, y);
      }
      prevT = p.hours;
    }
    ctx.stroke();
  }

  // Real measured starlight points
  for (const p of points) {
    const x = mapX(p.hours);
    const y = mapY(p.relFlux);
    ctx.beginPath();
    ctx.arc(x, y, p.clean ? 2.8 : 2.1, 0, Math.PI * 2);
    ctx.fillStyle = p.clean ? '#FFF0D6' : 'rgba(188, 192, 200, 0.45)';
    ctx.fill();
  }
}

// ---------------------------------------------------------------------------
// Fullscreen Mode & Auto-Hiding Chrome
// ---------------------------------------------------------------------------
function toggleFullscreen() {
  if (!document.fullscreenElement) {
    if (document.documentElement.requestFullscreen) {
      document.documentElement.requestFullscreen().catch(() => {
        state.isFullscreen = !state.isFullscreen;
        syncFullscreenState();
      });
    } else {
      state.isFullscreen = !state.isFullscreen;
      syncFullscreenState();
    }
  } else {
    document.exitFullscreen().catch(() => {});
  }
}

function syncFullscreenState() {
  state.isFullscreen = Boolean(document.fullscreenElement);
  document.body.classList.toggle('is-fullscreen', state.isFullscreen);
  if (!state.isFullscreen) {
    clearTimeout(state.idleTimer);
    document.body.classList.remove('chrome-hidden');
  } else {
    resetIdleChromeTimer();
  }
}

function resetIdleChromeTimer() {
  document.body.classList.remove('chrome-hidden');
  clearTimeout(state.idleTimer);
  if (!state.isFullscreen) return;
  // Don't hide chrome while an overlay/menu is open
  if (
    skyMenu?.classList.contains('open') ||
    tileCard?.classList.contains('open') ||
    starCard?.classList.contains('open') ||
    state.planetOpen
  ) {
    return;
  }
  state.idleTimer = setTimeout(() => {
    if (state.isFullscreen) {
      document.body.classList.add('chrome-hidden');
    }
  }, 2500);
}

// ---------------------------------------------------------------------------
// Pointer Pan, Two-Finger Pinch / Wheel Zoom, Hover & Click
// ---------------------------------------------------------------------------
let pointerDown = false;
let pointerDragged = false;
let lastPointer = { x: 0, y: 0 };
let downPointer = { x: 0, y: 0 };
const activePointers = new Map();
let lastPinchDist = 0;

skyStage.addEventListener('pointerdown', (e) => {
  if (e.pointerType === 'mouse' && e.button !== 0) return;
  activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  state.camAnim = null;
  skyStage.setPointerCapture(e.pointerId);
  resetIdleChromeTimer();
  if (activePointers.size === 2) {
    const pts = [...activePointers.values()];
    lastPinchDist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
    pointerDragged = true;
    return;
  }
  pointerDown = true;
  pointerDragged = false;
  lastPointer = { x: e.clientX, y: e.clientY };
  downPointer = { x: e.clientX, y: e.clientY };
  skyStage.classList.add('dragging');
});

skyStage.addEventListener('pointermove', (e) => {
  resetIdleChromeTimer();
  if (activePointers.has(e.pointerId)) {
    activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
  }
  if (activePointers.size === 2) {
    const pts = [...activePointers.values()];
    const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y);
    const midX = (pts[0].x + pts[1].x) * 0.5;
    const midY = (pts[0].y + pts[1].y) * 0.5;
    if (lastPinchDist > 4 && dist > 4) {
      const before = screenToWorld(midX, midY);
      const factor = dist / lastPinchDist;
      state.cam.scale = Math.max(state.cam.minScale, Math.min(state.cam.maxScale, state.cam.scale * factor));
      const after = screenToWorld(midX, midY);
      state.cam.u += before.u - after.u;
      state.cam.v += before.v - after.v;
      clampCamera();
      requestRender();
    }
    lastPinchDist = dist;
    pointerDragged = true;
    return;
  }
  if (pointerDown) {
    const dx = e.clientX - lastPointer.x;
    const dy = e.clientY - lastPointer.y;
    if (Math.hypot(e.clientX - downPointer.x, e.clientY - downPointer.y) > 5) {
      pointerDragged = true;
    }
    lastPointer = { x: e.clientX, y: e.clientY };
    const pxScale = getPxScale();
    state.cam.u -= dx / (state.imgWidth * pxScale);
    state.cam.v -= dy / (state.imgHeight * pxScale);
    clampCamera();
    requestRender();
    return;
  }

  // Hover detection: discovery markers & labels first (when toggled ON), then famous star pins
  const hitDisc = hitTestDiscoveryPin(e.clientX, e.clientY);
  const newHoverDisc = hitDisc?.kind === 'entry' || hitDisc?.kind === 'obs' ? hitDisc.entry.id : null;
  const newHoverObs = hitDisc?.kind === 'obs' ? { entryId: hitDisc.entry.id, obsIndex: hitDisc.obsIndex } : null;
  const hitCluster = hitDisc?.kind === 'cluster';
  const hitStar = hitDisc ? null : hitTestFamousStar(e.clientX, e.clientY);
  const newHoverStar = hitStar ? hitStar.id : null;
  const obsChanged =
    (newHoverObs?.entryId || null) !== (state.hoveredMoverObs?.entryId || null) ||
    (newHoverObs?.obsIndex ?? -1) !== (state.hoveredMoverObs?.obsIndex ?? -1);
  if (newHoverDisc !== state.hoveredDiscoveryId || obsChanged || newHoverStar !== state.hoveredStarId) {
    state.hoveredDiscoveryId = newHoverDisc;
    state.hoveredMoverObs = newHoverObs;
    state.hoveredStarId = newHoverStar;
    skyStage.style.cursor = (newHoverDisc || newHoverObs || hitCluster || newHoverStar) ? 'pointer' : 'grab';
    requestRender();
  } else if (hitCluster) {
    skyStage.style.cursor = 'pointer';
  }
});

function releaseSkyPointer(e) {
  activePointers.delete(e.pointerId);
  if (activePointers.size < 2) lastPinchDist = 0;
  try {
    skyStage.releasePointerCapture(e.pointerId);
  } catch {
    // ignore
  }
}

skyStage.addEventListener('pointercancel', (e) => {
  releaseSkyPointer(e);
  if (activePointers.size === 0) {
    pointerDown = false;
    skyStage.classList.remove('dragging');
  }
});

skyStage.addEventListener('pointerup', (e) => {
  releaseSkyPointer(e);
  if (activePointers.size > 0) {
    const remaining = [...activePointers.values()][0];
    if (remaining) lastPointer = { x: remaining.x, y: remaining.y };
    return;
  }
  if (!pointerDown) return;
  pointerDown = false;
  skyStage.classList.remove('dragging');

  if (pointerDragged) return;

  // 0. Check marked & labeled discovery hit first when discoveries overlay is ON
  const hitDisc = hitTestDiscoveryPin(e.clientX, e.clientY);
  if (hitDisc) {
    if (hitDisc.kind === 'cluster') {
      animateCameraTo(hitDisc.u, hitDisc.v, hitDisc.targetScale, 680);
    } else if (hitDisc.kind === 'obs') {
      openMoverObservationCard(hitDisc.entry, hitDisc.obsIndex, e.clientX, e.clientY);
    } else if (hitDisc.isMover && hitDisc.spanPx < 16 && state.cam.scale < 12) {
      // Zoom smoothly into a tiny zoomed-out asteroid track so its line & observation dots separate cleanly!
      const uv = projectDiscoveryToSkyUv(hitDisc.entry);
      state.selectedDiscoveryId = hitDisc.entry.id;
      animateCameraTo(uv.u, uv.v, 36.0, 680);
      showCaption(`${hitDisc.entry.name} · Tap any observation dot along the track for details`, 3200);
    } else {
      openDiscoveryDetailFromSky(hitDisc.entry);
    }
    return;
  }

  // 1. Check famous star hit next
  const hitStar = hitTestFamousStar(e.clientX, e.clientY);
  if (hitStar) {
    openFamousStar(hitStar, true);
    return;
  }

  // 2. Check tile grid hit
  const { u, v } = screenToWorld(e.clientX, e.clientY);
  if (u < 0 || u > 1 || v < 0 || v > 1) {
    closeInspectors();
    closeSkyMenu();
    return;
  }

  const gx = Math.min(GRID_COLS - 1, Math.max(0, Math.floor(u * GRID_COLS)));
  const gy = Math.min(GRID_ROWS - 1, Math.max(0, Math.floor(v * GRID_ROWS)));
  const idx = gy * GRID_COLS + gx;

  // In Planet Discovery Mode, clicking any tile goes straight into the Planet Scan theater
  // (vivid surveyed tiles start the calm Roman scan; low-sat unscanned tiles show honest 0-detection view!)
  if (state.appMode === 'planets') {
    const cell = state.cells[idx] || { gx, gy, stars: 0, sampleCol: Math.round((gx + 0.5) * 19), sampleRow: Math.round((gy + 0.5) * 19) };
    const ctxLabel = isPlanetSurveyedCell(gx, gy)
      ? 'The heart of the Milky Way'
      : `Sky Tile (${gx + 1}, ${gy + 1})`;
    theater.openForTile(cell, ctxLabel);
    return;
  }

  if (state.cellRevealStart[idx] >= 0 && state.cells[idx]) {
    openTileInspector(state.cells[idx], e.clientX, e.clientY);
  } else {
    showUnprocessedTip(e.clientX, e.clientY);
  }
});

skyStage.addEventListener('wheel', (e) => {
  e.preventDefault();
  resetIdleChromeTimer();
  state.camAnim = null;

  // Cursor-centered smooth zoom
  const before = screenToWorld(e.clientX, e.clientY);
  const factor = Math.exp(-e.deltaY * 0.0018);
  state.cam.scale = Math.max(state.cam.minScale, Math.min(state.cam.maxScale, state.cam.scale * factor));
  const after = screenToWorld(e.clientX, e.clientY);
  state.cam.u += before.u - after.u;
  state.cam.v += before.v - after.v;
  clampCamera();
  requestRender();
}, { passive: false });

// ---------------------------------------------------------------------------
// Button & Keyboard Bindings
// ---------------------------------------------------------------------------
skyMenuBtn?.addEventListener('click', (e) => {
  e.stopPropagation();
  if (!skyMenu) return;
  const isOpen = skyMenu.classList.toggle('open');
  skyMenuBtn.setAttribute('aria-expanded', String(isOpen));
  if (isOpen) {
    famousDrawer?.classList.remove('open');
    if (skyMenuMain) skyMenuMain.hidden = false;
  }
});

document.getElementById('menu-open-saved')?.addEventListener('click', () => {
  closeSkyMenu();
  loadPresavedInstant();
});

document.getElementById('menu-replay')?.addEventListener('click', () => {
  closeSkyMenu();
  startReplayScan();
});

document.getElementById('menu-live-scan')?.addEventListener('click', () => {
  closeSkyMenu();
  startLiveRustScan();
});

document.getElementById('menu-famous-btn')?.addEventListener('click', () => {
  if (skyMenuMain) skyMenuMain.hidden = true;
  famousDrawer?.classList.add('open');
  updateFamousListDom();
  famousSearch?.focus();
});

famousBackBtn?.addEventListener('click', () => {
  famousDrawer?.classList.remove('open');
  if (skyMenuMain) skyMenuMain.hidden = false;
});

famousSearch?.addEventListener('input', updateFamousListDom);

document.getElementById('menu-planets-btn')?.addEventListener('click', () => {
  openPlanetSheet();
});

function formatInventorySubLabel(inv, statusSuffix = '') {
  const started = Number(inv?.startedSectors ?? inv?.totalSectors ?? 0);
  const totalSurvey = Number(inv?.totalSurveySectors || 126);
  const complete = Number(inv?.completeSectors || 0);
  const ep = Number(inv?.totalEpochs || 0);
  const availEp = Number(inv?.totalAvailableEpochs || 14202);
  const pct = availEp > 0 ? ((ep / availEp) * 100).toFixed(1) : '0.0';
  const base = `${started}/${totalSurvey} sectors started (${complete} complete) · ${ep}/${availEp.toLocaleString()} epochs (${pct}%)`;
  return statusSuffix ? `${base} · ${statusSuffix}` : base;
}

document.getElementById('menu-sync-inventory-btn')?.addEventListener('click', async () => {
  const sub = document.getElementById('menu-inventory-sub');
  if (sub) sub.textContent = 'Checking GitHub community inventory...';
  try {
    const resp = await fetch('/api/inventory/sync', { method: 'POST' });
    const data = await resp.json();
    const inv = data.inventory || {};
    const nSec = Number(inv.totalSectors || 0);
    const nNew = Array.isArray(data.newSectorsFound) ? data.newSectorsFound.length : 0;
    if (sub) {
      sub.textContent = nNew > 0
        ? formatInventorySubLabel(inv, `+${nNew} new`)
        : formatInventorySubLabel(inv, data.status === 'up_to_date' ? 'Up to date' : data.status || 'Synced');
    }
    showCaption(
      nNew > 0
        ? `Synced ${nNew} newly verified community Roman sector${nNew === 1 ? '' : 's'}!`
        : `Community inventory up to date (${nSec}/${Number(inv.totalSurveySectors || 36)} sectors started · ${Number(inv.remainingEpochs || 0).toLocaleString()} exposures still left).`,
      3600
    );
    // Refresh discoveries, regions & scanned tiles seamlessly
    try {
      const cfg = await fetch('/api/config').then((r) => r.json());
      if (cfg.scannedTiles) {
        state.config.scannedTiles = cfg.scannedTiles;
        state.scannedTilesMap = { ...cfg.scannedTiles };
      }
      if (cfg.regions) state.config.regions = cfg.regions;
      if (cfg.availableArchives) state.config.availableArchives = cfg.availableArchives;
      if (cfg.discoverySummary) state.config.discoverySummary = cfg.discoverySummary;
      renderer.revealDirty = true;
      updateHud();
      requestRender();
    } catch {}
  } catch {
    if (sub) sub.textContent = 'Offline · using local cached inventory';
    showCaption('Could not reach GitHub — using cached community inventory.', 3200);
  }
});

document.getElementById('menu-share-sector-btn')?.addEventListener('click', async () => {
  closeSkyMenu();
  const avail = Array.isArray(state.config.availableArchives) ? state.config.availableArchives : [];
  const localOnly = avail.filter((a) => !a.isContribution);
  if (localOnly.length === 0) {
    showCaption('No newly scanned local sectors found to share. Run `roman-star-analyzer batch plan && batch run --resume && batch export` to submit a verified multi-sector batch PR.', 5500);
    return;
  }
  const preferred = localOnly[0];
  const handle = window.prompt(
    `Opt-in Progress Sharing (zero data sent automatically).\nExporting local sector: ${preferred.sectorId}\nNote: GitHub PRs require a multi-sector batch (check 'roman-star-analyzer sectors --open --table').\nEnter a public contributor handle (1-24 letters/digits/_/-):`,
    'citizen-scientist'
  );
  if (!handle) return;
  const cleanHandle = handle.trim();
  if (!/^[A-Za-z0-9_-]{1,24}$/.test(cleanHandle)) {
    showCaption('Handle must be 1–24 ASCII letters, digits, _ or -.', 3500);
    return;
  }
  showCaption(`Exporting sanitized RCE3 shard (${preferred.sectorId}) for ${cleanHandle}...`, 2600);
  try {
    const resp = await fetch('/api/share/export', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({
        contributor: cleanHandle,
        archive: preferred.sectorId,
        regionId: preferred.regionId || 'milky-way-heart',
        tileGx: preferred.regionId === 'lmc' ? 15 : 10,
        tileGy: preferred.regionId === 'lmc' ? 16 : 17,
      }),
    });
    const data = await resp.json();
    if (!resp.ok || !data.ok) {
      showCaption(`Export rejected: ${data.error || 'Unknown error'}`, 4500);
      return;
    }
    const kb = Math.round((data.metadata?.totalBytes || 0) / 1024);
    showCaption(
      `Exported ${data.shardPath} (${kb} KB, privacy-stripped). Open a GitHub PR for automatic NASA S3 verification!`,
      6000
    );
  } catch {
    showCaption('Failed to export sanitized sector shard.', 3500);
  }
});

document.getElementById('btn-zoom-in')?.addEventListener('click', () => {
  animateCameraTo(state.cam.u, state.cam.v, state.cam.scale * 1.8, 340);
});

document.getElementById('btn-zoom-out')?.addEventListener('click', () => {
  animateCameraTo(state.cam.u, state.cam.v, state.cam.scale / 1.8, 340);
});

document.getElementById('btn-reset-view')?.addEventListener('click', () => {
  animateCameraTo(0.5, 0.55, 1.0, 520);
});

const sgrAViewer = createSgrAViewer();

modeBtnStars?.addEventListener('click', () => setAppMode('stars'));
modeBtnPlanets?.addEventListener('click', () => setAppMode('planets'));
modeBtnSgra?.addEventListener('click', () => {
  closeSkyMenu();
  sgrAViewer.open();
});
btnToggleDiscoveries?.addEventListener('click', () => {
  setShowDiscoveriesOnSky(!state.showDiscoveriesOnSky, true);
});
btnOpenLedger?.addEventListener('click', () => {
  if (state.discoveriesOpen) closeDiscoveriesLedger();
  else openDiscoveriesLedger();
});
document.getElementById('menu-discoveries-btn')?.addEventListener('click', openDiscoveriesLedger);
document.getElementById('menu-about-btn')?.addEventListener('click', openAboutModal);
btnOpenAbout?.addEventListener('click', openAboutModal);
document.getElementById('static-open-about')?.addEventListener('click', openAboutModal);
aboutCloseBtn?.addEventListener('click', closeAboutModal);
aboutDoneBtn?.addEventListener('click', closeAboutModal);
aboutBackdrop?.addEventListener('click', (e) => {
  if (e.target === aboutBackdrop) closeAboutModal();
});
algoCloseBtn?.addEventListener('click', closeAlgorithmModal);
algoDoneBtn?.addEventListener('click', closeAlgorithmModal);
algoBackdrop?.addEventListener('click', (e) => {
  if (e.target === algoBackdrop) closeAlgorithmModal();
});
document.getElementById('static-jump-bulge')?.addEventListener('click', () => {
  animateCameraTo(0.50, state.vw > 820 ? 0.50 : 0.46, state.vw > 820 ? 1.0 : 1.08, 650);
});
document.getElementById('static-jump-lmc')?.addEventListener('click', () => {
  animateCameraTo((15 + 0.5) / GRID_COLS, (16 + 0.5) / GRID_ROWS, 4.2, 650);
});
document.getElementById('static-jump-full')?.addEventListener('click', () => {
  animateCameraTo(0.5, 0.55, 1.0, 560);
});
document.getElementById('menu-sgra-btn')?.addEventListener('click', () => {
  closeSkyMenu();
  sgrAViewer.open();
});
discoveriesCloseBtn?.addEventListener('click', closeDiscoveriesLedger);

document.querySelectorAll('.batch-pill').forEach((btn) => {
  btn.addEventListener('click', () => {
    state.planetBatchSize = Math.max(1, Number(btn.dataset.batch || 1));
    document.querySelectorAll('.batch-pill').forEach((b) => b.classList.toggle('active', b === btn));
    updateHud();
  });
});

btnPrimary.addEventListener('click', () => {
  if (state.appMode === 'planets') {
    runRandomPlanetTileBatch(state.planetBatchSize);
    return;
  }
  if (state.mode === 'idle') {
    if (state.config.hasLiveScan) startLiveRustScan();
    else startReplayScan();
  } else if (state.mode === 'scanning' || state.mode === 'paused') {
    togglePauseResume();
  } else {
    setAppMode('planets');
  }
});

btnSecondary.addEventListener('click', async () => {
  if (state.appMode === 'planets') {
    openDiscoveriesLedger();
    return;
  }
  if (state.mode === 'idle') {
    loadPresavedInstant();
  } else {
    startReplayScan();
  }
});

btnTertiary.addEventListener('click', () => {
  if (state.appMode === 'planets') {
    const bulgeCell = state.cells[17 * GRID_COLS + 10] || { gx: 10, gy: 17, stars: 180000, sampleCol: 190, sampleRow: 320 };
    theater.openForTile(bulgeCell, 'The heart of the Milky Way');
    return;
  }
  if (state.mode === 'complete') {
    if (state.config.hasLiveScan) {
      startLiveRustScan();
    } else if (skyMenu) {
      skyMenu.classList.add('open');
      if (skyMenuMain) skyMenuMain.hidden = true;
      famousDrawer?.classList.add('open');
      updateFamousListDom();
    }
  } else {
    setAppMode('planets');
  }
});

btnFullscreen.addEventListener('click', toggleFullscreen);
document.addEventListener('fullscreenchange', syncFullscreenState);

tipStartBtn.addEventListener('click', () => {
  hideUnprocessedTip();
  if (state.config.hasLiveScan) startLiveRustScan();
  else startReplayScan();
});

tileCloseBtn.addEventListener('click', closeTileInspector);
tilePlanetBtn.addEventListener('click', () => {
  if (state.selectedTileIdx === null || !state.cells[state.selectedTileIdx]) return;
  const cell = state.cells[state.selectedTileIdx];
  const uCenter = (cell.gx + 0.5) / GRID_COLS;
  const vCenter = (cell.gy + 0.5) / GRID_ROWS;
  const nearestFamous = state.famousStars
    .map((s) => ({ s, d: Math.hypot(s.u - uCenter, s.v - vCenter) }))
    .sort((a, b) => a.d - b.d)[0];
  const label = nearestFamous && nearestFamous.d < 0.085
    ? `${nearestFamous.s.name} neighborhood`
    : '';
  closeTileInspector();
  theater.openForTile(cell, label);
});
tileZoomBtn.addEventListener('click', () => {
  if (state.selectedTileIdx === null || !state.cells[state.selectedTileIdx]) return;
  const c = state.cells[state.selectedTileIdx];
  animateCameraTo((c.gx + 0.5) / GRID_COLS, (c.gy + 0.5) / GRID_ROWS, Math.max(state.cam.scale * 1.9, 3.6), 650);
});

starCloseBtn.addEventListener('click', closeStarCard);
starPrevBtn.addEventListener('click', () => browseFamousStar(-1));
starNextBtn.addEventListener('click', () => browseFamousStar(1));

moverObsCloseBtn?.addEventListener('click', closeMoverObsCard);
moverObsPrevBtn?.addEventListener('click', () => {
  if (!state.selectedMoverObs) return;
  openMoverObservationCard(state.selectedMoverObs.entry, state.selectedMoverObs.obsIndex - 1);
});
moverObsNextBtn?.addEventListener('click', () => {
  if (!state.selectedMoverObs) return;
  openMoverObservationCard(state.selectedMoverObs.entry, state.selectedMoverObs.obsIndex + 1);
});
moverObsDetailBtn?.addEventListener('click', () => {
  const entry = state.selectedMoverObs?.entry;
  closeMoverObsCard();
  if (entry) openDiscoveryDetailFromSky(entry);
});
moverObsZoomBtn?.addEventListener('click', () => {
  const sel = state.selectedMoverObs;
  if (!sel?.entry) return;
  const pts = sel.entry.trackPoints || [];
  const mid = pts[Math.floor(pts.length / 2)] || pts[0];
  if (mid) {
    const uv = projectRaDecToSkyUv(sel.entry.regionId, sel.entry.tile?.gx, sel.entry.tile?.gy, mid.raDeg, mid.decDeg, sel.entry.id);
    animateCameraTo(uv.u, uv.v, Math.max(state.cam.scale * 2.0, 48.0), 680);
  }
});
skyCreditBtn?.addEventListener('click', openAboutModal);
starPlanetBtn.addEventListener('click', () => {
  const star = state.famousStars.find((s) => s.id === state.selectedStarId);
  if (!star) return;
  const gx = Math.min(GRID_COLS - 1, Math.max(0, Math.floor(star.u * GRID_COLS)));
  const gy = Math.min(GRID_ROWS - 1, Math.max(0, Math.floor(star.v * GRID_ROWS)));
  const cell = state.cells[gy * GRID_COLS + gx] || {
    gx,
    gy,
    sampleCol: Math.round(star.u * 380),
    sampleRow: Math.round(star.v * 421),
    stars: 0,
    topStars: [],
  };
  closeStarCard();
  theater.openForTile(cell, `${star.name} neighborhood`);
});
starZoomBtn.addEventListener('click', () => {
  const star = state.famousStars.find((s) => s.id === state.selectedStarId);
  if (star) animateCameraTo(star.u, star.v, Math.max(state.cam.scale * 1.9, 4.2), 680);
});

planetCloseBtn.addEventListener('click', closePlanetSheet);

// Close dropdown if clicking outside
document.addEventListener('click', (e) => {
  if (skyMenu?.classList.contains('open') && !skyMenu.contains(e.target) && !skyMenuBtn?.contains(e.target)) {
    closeSkyMenu();
  }
});

// Keyboard shortcuts (respecting focused inputs)
document.addEventListener('keydown', (e) => {
  const tag = (e.target && e.target.tagName) || '';
  if (tag === 'INPUT' || tag === 'TEXTAREA') {
    if (e.key === 'Escape') {
      closeSkyMenu();
      e.target.blur();
    }
    return;
  }

  resetIdleChromeTimer();
  const key = e.key.toLowerCase();

  if (key === 'f') {
    e.preventDefault();
    toggleFullscreen();
  } else if (e.key === ' ') {
    if (!IS_STATIC_PAGES && (state.mode === 'scanning' || state.mode === 'paused')) {
      e.preventDefault();
      togglePauseResume();
    }
  } else if (key === 'r' && !IS_STATIC_PAGES && state.presavedData) {
    e.preventDefault();
    startReplayScan();
  } else if (e.key === '+' || e.key === '=') {
    e.preventDefault();
    animateCameraTo(state.cam.u, state.cam.v, state.cam.scale * 1.5, 320);
  } else if (e.key === '-' || e.key === '_') {
    e.preventDefault();
    animateCameraTo(state.cam.u, state.cam.v, state.cam.scale / 1.5, 320);
  } else if (e.key === '0') {
    e.preventDefault();
    animateCameraTo(0.5, 0.55, 1.0, 500);
  } else if (e.key === 'Escape') {
    if (algoBackdrop && !algoBackdrop.hidden) closeAlgorithmModal();
    else if (aboutBackdrop && !aboutBackdrop.hidden) closeAboutModal();
    else if (theater.isDetailOpen?.()) theater.closeDetail();
    else if (theater.isOpen()) theater.close();
    else if (state.discoveriesOpen) closeDiscoveriesLedger();
    else if (skyMenu?.classList.contains('open')) closeSkyMenu();
    else if (state.planetOpen) closePlanetSheet();
    else if (starCard.classList.contains('open')) closeStarCard();
    else if (moverObsCard?.classList.contains('open')) closeMoverObsCard();
    else if (tileCard.classList.contains('open')) closeTileInspector();
    else if (unprocessedTip.classList.contains('open')) hideUnprocessedTip();
  } else if (e.key === 'ArrowRight' && starCard.classList.contains('open')) {
    e.preventDefault();
    browseFamousStar(1);
  } else if (e.key === 'ArrowLeft' && starCard.classList.contains('open')) {
    e.preventDefault();
    browseFamousStar(-1);
  }
});

// ---------------------------------------------------------------------------
// Resize Handling
// ---------------------------------------------------------------------------
function handleResize() {
  state.vw = window.innerWidth;
  state.vh = window.innerHeight;
  state.dpr = Math.min(window.devicePixelRatio || 1, 2);

  skyCanvas.width = Math.round(state.vw * state.dpr);
  skyCanvas.height = Math.round(state.vh * state.dpr);
  if (hiresCanvas) {
    hiresCanvas.width = Math.round(state.vw * state.dpr);
    hiresCanvas.height = Math.round(state.vh * state.dpr);
  }
  overlayCanvas.width = Math.round(state.vw * state.dpr);
  overlayCanvas.height = Math.round(state.vh * state.dpr);

  clampCamera();
  requestRender();
}

window.addEventListener('resize', handleResize);

function escapeHtml(str) {
  return String(str ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

// ---------------------------------------------------------------------------
// Starlight Theater Controller
// ---------------------------------------------------------------------------
const theater = createStarlightTheater({
  getCamera: () => state.cam,
  animateCameraTo,
  getTileByGrid: (gx, gy) => state.cells[gy * GRID_COLS + gx] || null,
  requestSkyRender: requestRender,
});

// ---------------------------------------------------------------------------
// Bootstrap
// ---------------------------------------------------------------------------
async function boot() {
  initRenderer();
  handleResize();

  // Load panorama photograph asynchronously
  const imgPromise = new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = 'async';
    img.onload = () => resolve(img);
    img.onerror = reject;
    img.src = './assets/milkyway_core.jpg';
  });

  const [cfgData, famousData, presavedData] = await Promise.all([
    fetchAppJson('/api/config').catch(() => null),
    fetchAppJson('/api/famous-stars').catch(() => null),
    fetchAppJson('/api/presaved').catch(() => null),
  ]);

  if (cfgData) {
    state.config = cfgData;
    state.scannedTilesMap = { ...(state.config.scannedTiles || {}) };
    if (state.config.regions.length > 0) {
      const firstAvail = state.config.regions.find((r) => r.available) || state.config.regions[0];
      state.selectedRegionId = firstAvail.id;
    }
    if (!state.config.hasLiveScan) {
      menuLiveSub.textContent = 'Replays the saved 69.1M-star Roman scan';
    }
    const invSub = document.getElementById('menu-inventory-sub');
    if (invSub && state.config.communityInventory?.available) {
      invSub.textContent = formatInventorySubLabel(state.config.communityInventory);
    }
  }

  if (famousData) {
    state.famousStars = famousData.map((s) => {
      if (Number.isFinite(Number(s?.raDeg)) && Number.isFinite(Number(s?.decDeg))) {
        const uv = projectGalacticCenterRaDecToUv(Number(s.raDeg), Number(s.decDeg));
        if (uv) return { ...s, u: uv.u, v: uv.v };
      }
      return s;
    });
    const fBadge = document.getElementById('famous-drawer-badge');
    if (fBadge) fBadge.textContent = String(state.famousStars.length);
  }

  if (presavedData) {
    state.presavedData = presavedData;
  }

  try {
    const img = await imgPromise;
    uploadSkyImage(img);
  } catch (err) {
    console.error('Failed to load Milky Way panorama:', err);
  }

  if (state.config.startPresaved && state.presavedData) {
    loadPresavedInstant();
  } else {
    updateHud();
    updateFamousListDom();
    requestRender();
  }
  syncDiscoveriesToggleUi();

  if (IS_STATIC_PAGES) {
    // Strip every backend-only scan/theater/SgrA DOM subtree so nothing leaks into the browser accessibility tree!
    document.querySelectorAll('[data-requires-backend="true"]').forEach((el) => el.remove());
    // Ensure all astrometrically verified Galactic Center stars & landmarks are unlocked immediately in static Pages mode!
    for (const star of state.famousStars) {
      if (star?.verifiedCatalogMatch === true && !state.famousUnlockedAt.has(star.id)) {
        state.famousUnlockedAt.set(star.id, 0);
      }
    }
    // In GitHub Pages read-only mode, turn discoveries ON by default (Planets & Lenses) and frame the real Roman Galactic Bulge!
    await refreshDiscoveriesLedger();
    state.showDiscoveriesOnSky = true;
    syncDiscoveriesToggleUi();
    renderStaticDock();
    animateCameraTo(0.50, state.vw > 820 ? 0.50 : 0.46, state.vw > 820 ? 1.0 : 1.08, 700);
  }
}

boot();
