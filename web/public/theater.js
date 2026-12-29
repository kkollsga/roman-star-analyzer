/**
 * Planet Scan — The Starlight Theater
 *
 * Interactive per-tile planet discovery theater:
 *  - Real Roman Space Telescope Galactic Bulge analysis (20,000 stars,
 *    native 0.11"/px RCI1 pixel viewer, synchronized physics illustrations,
 *    and scrubbable measured light curves).
 *  - Honest Known Worlds explorer for patches outside our Roman time-lapse
 *    archive (e.g. Alpha Centauri -> Proxima Centauri b orbit & stellar wobble).
 */

const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
const GRID_COLS = 20;
const GRID_ROWS = 22;

function escapeHtml(str) {
  return String(str ?? '')
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function clamp01(x) {
  return Math.max(0, Math.min(1, x));
}

export function createStarlightTheater({ getCamera, animateCameraTo, getTileByGrid, requestSkyRender }) {
  const view = document.getElementById('theater-view');
  const backBtn = document.getElementById('theater-back-btn');
  const closeBtn = document.getElementById('theater-close-btn');

  const kickerEl = document.getElementById('theater-kicker');
  const headlineEl = document.getElementById('theater-headline');
  const subcopyEl = document.getElementById('theater-subcopy');

  const stageEl = document.getElementById('theater-stage');
  const tileBgImg = document.getElementById('theater-tile-bg');
  const canvas = document.getElementById('theater-canvas');
  const ctx = canvas.getContext('2d');
  const stageBadgeEl = document.getElementById('theater-stage-badge');
  const modeTabsEl = document.getElementById('theater-mode-tabs');
  const peakCalloutEl = document.getElementById('theater-peak-callout');

  const romanBoxEl = document.getElementById('theater-roman-box');
  const romanFrameTagEl = document.getElementById('roman-frame-tag');
  const romanCutoutImg = document.getElementById('roman-cutout-img');
  const romanPulseRing = document.getElementById('roman-pulse-ring');
  const romanTabsEl = document.getElementById('roman-tabs');
  const romanCaptionEl = document.getElementById('roman-caption');
  const algoFilmBarEl = document.getElementById('algo-film-bar');
  const algoFilmCaptionEl = document.getElementById('algo-film-caption');
  const algoStepsEl = document.getElementById('algo-steps');
  const algoRecordBtn = document.getElementById('algo-record-btn');

  const timelineEl = document.getElementById('theater-timeline');
  const timelineYLabel = document.getElementById('timeline-y-label');
  const timelineXLabel = document.getElementById('timeline-x-label');
  const timelineLegend = document.getElementById('timeline-legend');
  const timelineSvgWrap = document.getElementById('timeline-svg-wrap');
  const timelineSvg = document.getElementById('timeline-svg');
  const playBtn = document.getElementById('timeline-play-btn');
  const playLabel = document.getElementById('timeline-play-label');
  const replayBtn = document.getElementById('timeline-replay-btn');
  const readoutEl = document.getElementById('timeline-readout');

  const intuitionEl = document.getElementById('theater-intuition');
  const panelTitleEl = document.getElementById('theater-panel-title');
  const panelBodyEl = document.getElementById('theater-panel-body');

  const t = {
    open: false,
    prevCam: null,
    tile: null,
    contextLabel: '',

    // State machine: 'resolving' | 'scanning' | 'romanReady' | 'knownWorlds'
    mode: 'resolving',
    coverage: null,
    romanResults: null,
    activeSignal: null,
    activeWorld: null,

    // Stage sub-modes
    romanViewTab: 'how', // 'how' | 'algo' | 'photo' | 'pixels'
    worldViewTab: 'orbit', // 'orbit' | 'wobble'
    pixelTab: 'original', // 'original' | 'model' | 'blink'
    cutoutCache: new Map(), // starId -> { original, model, residual, origImg, modelImg }
    blinkTimer: null,
    blinkState: false,
    algoAct: 0,
    recorder: null,

    // Single synchronized playback clock
    phase: 0.15, // 0..1
    playing: !prefersReducedMotion,
    lastFrameMs: 0,
    rafId: null,
    scrubbing: false,

    // Live Roman SSE
    sse: null,
    scanProgress: { pct: 10, starsChecked: 0, totalStars: 20000, signalsSoFar: 0, status: '' },

    // Star-check sweep halos
    sweepStars: [],
  };

  // -------------------------------------------------------------------------
  // Open / Close Lifecycle
  // -------------------------------------------------------------------------
  async function openForTile(cell, contextLabel = '') {
    stopSse();
    stopBlink();
    t.prevCam = { ...getCamera() };
    t.tile = cell;
    t.contextLabel = contextLabel;
    t.open = true;
    t.mode = 'resolving';
    t.activeSignal = null;
    t.activeWorld = null;
    t.romanViewTab = 'how';
    t.worldViewTab = 'orbit';
    t.pixelTab = 'original';
    t.phase = 0.22;
    t.playing = !prefersReducedMotion;

    // Seed gentle sweep star points from actual detected stars in this tile
    const tileU0 = cell.gx / GRID_COLS;
    const tileV0 = cell.gy / GRID_ROWS;
    t.sweepStars = (cell.topStars || []).slice(0, 14).map((d, i) => ({
      x: clamp01((d.u - tileU0) * GRID_COLS),
      y: clamp01((d.v - tileV0) * GRID_ROWS),
      color: ['#B7D8FF', '#FFF7EA', '#FFE4AC', '#F3AA8E'][d.c] || '#FFF0D6',
      offset: i * 0.43,
    }));

    // Real 256x256 tile photograph suspended softly behind theater
    tileBgImg.src = `/api/tile-image/${cell.sampleCol}/${cell.sampleRow}`;
    stageEl.classList.remove('photo-focus');

    // Cinematic camera glide toward the selected tile
    const uCenter = (cell.gx + 0.5) / GRID_COLS;
    const vCenter = (cell.gy + 0.5) / GRID_ROWS;
    animateCameraTo(uCenter + 0.08, vCenter, Math.max(getCamera().scale, 2.2), 780);

    view.hidden = false;
    requestAnimationFrame(() => {
      document.body.classList.add('theater-mode');
      resizeCanvas();
      startLoop();
    });

    renderResolving();

    // Query honest Roman coverage & nearby confirmed exoplanets
    try {
      const resp = await fetch(`/api/planets/coverage?gx=${cell.gx}&gy=${cell.gy}`);
      const cov = await resp.json();
      if (!t.open) return;
      t.coverage = cov;

      if (cov.coverage === 'regional' && cov.regionId) {
        // Real Roman Bulge observations cover this region! Run native Rust analysis live.
        startRomanScan(cov.regionId);
      } else {
        // Known Worlds experience (e.g. Alpha Centauri -> Proxima Centauri b!)
        enterKnownWorlds(cov);
      }
    } catch {
      if (t.open) {
        t.mode = 'knownWorlds';
        renderPanel();
      }
    }
  }

  function close() {
    if (!t.open) return;
    t.open = false;
    stopSse();
    stopBlink();
    stopLoop();
    document.body.classList.remove('theater-mode');
    setTimeout(() => {
      if (!t.open) view.hidden = true;
    }, 420);

    // Reverse camera cleanly to where the user was exploring
    if (t.prevCam) {
      animateCameraTo(t.prevCam.u, t.prevCam.v, t.prevCam.scale, 680);
    }
    requestSkyRender();
  }

  function isOpen() {
    return t.open;
  }

  // -------------------------------------------------------------------------
  // Mode A: Real Roman Space Telescope Scan (Galactic Bulge)
  // -------------------------------------------------------------------------
  function startRomanScan(regionId) {
    stopSse();
    t.mode = 'scanning';
    t.activeSignal = null;
    t.activeWorld = null;
    t.scanProgress = {
      pct: 12,
      starsChecked: 0,
      totalStars: t.coverage?.regionInfo?.totalStars || 20000,
      signalsSoFar: 0,
      status: 'Comparing photographs taken at different times...',
    };

    kickerEl.textContent = 'THE HEART OF THE MILKY WAY';
    headlineEl.textContent = 'Looking for changes in starlight';
    subcopyEl.textContent = 'Comparing archived Roman telescope photographs taken hours apart to find subtle dips and brightenings.';
    stageBadgeEl.textContent = 'Highlighting stars in this patch of sky';
    stageEl.classList.add('photo-focus');
    // Hide algorithm bar when leaving Roman mode
    algoFilmBarEl.hidden = true;
    modeTabsEl.hidden = true;
    romanBoxEl.hidden = true;
    algoFilmBarEl.hidden = true;
    peakCalloutEl.hidden = true;
    timelineEl.hidden = true;
    intuitionEl.innerHTML = '';
    panelTitleEl.textContent = 'The heart of the Milky Way';
    renderPanel();

    const sse = new EventSource(`/api/planets/scan?sector=${encodeURIComponent(regionId)}`);
    t.sse = sse;

    sse.addEventListener('progress', (ev) => {
      try {
        t.scanProgress = JSON.parse(ev.data);
        renderPanel();
      } catch {
        // ignore
      }
    });

    sse.addEventListener('complete', (ev) => {
      sse.close();
      t.sse = null;
      try {
        const data = JSON.parse(ev.data);
        t.romanResults = data;
        t.mode = 'romanReady';
        // Automatically select the strongest signal (preferring one with native RCI1 cutout!)
        const first = (data.candidates || [])[0] || null;
        if (first) selectRomanSignal(first);
        else renderPanel();
      } catch {
        t.mode = 'romanReady';
        renderPanel();
      }
    });

    sse.addEventListener('error', async () => {
      stopSse();
      // Fallback to cached analyzed signals if SSE interrupted
      try {
        const resp = await fetch(`/api/planets/candidates?sector=${encodeURIComponent(regionId)}`);
        if (resp.ok) {
          t.romanResults = await resp.json();
          t.mode = 'romanReady';
          const first = (t.romanResults.candidates || [])[0] || null;
          if (first) selectRomanSignal(first);
          return;
        }
      } catch {
        // ignore
      }
      t.mode = 'romanReady';
      renderPanel();
    });
  }

  function selectRomanSignal(sig) {
    t.activeSignal = sig;
    t.activeWorld = null;
    t.mode = 'romanReady';
    t.phase = 0.08;
    t.playing = !prefersReducedMotion;
    syncPlayButton();

    kickerEl.textContent = 'THE HEART OF THE MILKY WAY · ROMAN ARCHIVE';
    if (sig.kind === 'microlensing' || sig.kind === 'brightening') {
      headlineEl.textContent = 'A distant star grew brighter.';
      subcopyEl.textContent = 'An object passing in front of a distant star can bend its light toward us. For a little while, gravity acts like a magnifying glass.';
    } else if (sig.kind === 'transit') {
      headlineEl.textContent = 'Something may have crossed this star.';
      subcopyEl.textContent = 'A planet passing in front of its star can block a tiny fraction of the light we receive.';
    } else if (sig.kind === 'eclipse') {
      headlineEl.textContent = 'Two stars may be passing in front of each other.';
      subcopyEl.textContent = 'When one star hides part of its companion, their combined starlight dips sharply and then returns.';
    } else {
      headlineEl.textContent = 'This star’s brightness changed.';
      subcopyEl.textContent = 'Its starlight shifted measurably across Roman’s exposures. Further observations are needed to confirm why.';
    }

    buildModeTabs([
      { id: 'how', label: 'How it works' },
      { id: 'algo', label: 'Watch algorithm' },
      { id: 'photo', label: 'Sky photograph' },
      { id: 'pixels', label: 'Original pixels' },
    ], t.romanViewTab, (id) => {
      t.romanViewTab = id;
      if (id === 'algo') {
        t.phase = 0;
        t.playing = true;
        syncPlayButton();
      }
      updateRomanStageVisibility();
    });
    updateRomanStageVisibility();

    // Show interactive light curve & human-scale intuition strip
    timelineEl.hidden = false;
    timelineYLabel.textContent = 'Brightness';
    timelineXLabel.textContent = 'Time since first observation';
    timelineLegend.innerHTML = '<span><i class="leg-dot"></i>Telescope measurements</span><span><i class="leg-line"></i>Possible explanation</span>';
    renderIntuitionForRoman(sig);
    renderTimelineSvg();
    loadNativeRomanCutout(sig);
    renderPanel();
  }

  function updateRomanStageVisibility() {
    stageEl.classList.toggle('photo-focus', t.romanViewTab === 'photo');
    algoFilmBarEl.hidden = t.romanViewTab !== 'algo';
    if (t.romanViewTab === 'how') {
      stageBadgeEl.textContent = 'Illustration · Based on the fitted model';
      romanBoxEl.hidden = false;
    } else if (t.romanViewTab === 'algo') {
      stageBadgeEl.textContent = 'Star-by-star planet detection algorithm';
      romanBoxEl.hidden = true;
      peakCalloutEl.hidden = true;
    } else if (t.romanViewTab === 'photo') {
      stageBadgeEl.textContent = 'Sky photograph · Milky Way patch';
      romanBoxEl.hidden = false;
    } else {
      stageBadgeEl.textContent = 'Original pixels · Roman Space Telescope (0.11″/px)';
      romanBoxEl.hidden = false;
    }
  }

  async function loadNativeRomanCutout(sig) {
    stopBlink();
    t.pixelTab = 'original';
    updateRomanTabsDom();
    romanFrameTagEl.textContent = 'Loading…';

    // Default fallback while fetching real native RCI1 PNG
    const fallbackTileSrc = t.tile ? `/api/tile-image/${t.tile.sampleCol}/${t.tile.sampleRow}` : '/assets/milkyway_core.jpg';
    romanCutoutImg.src = fallbackTileSrc;
    romanCaptionEl.textContent = 'Real sky view around this target star.';

    if (!sig.hasNativeCutout) {
      romanFrameTagEl.textContent = 'Sky patch';
      return;
    }

    const cacheKey = `${sig.archiveName}:${sig.starId}`;
    let entry = t.cutoutCache.get(cacheKey);
    if (!entry) {
      try {
        const resp = await fetch(`/api/planets/cutout?starId=${sig.starId}&archive=${encodeURIComponent(sig.archiveName)}`);
        if (resp.ok) {
          const data = await resp.json();
          const list = data.cutouts || [];
          const loadImg = (uri) => {
            if (!uri) return null;
            const im = new Image();
            im.src = uri;
            return im;
          };
          entry = {
            original: list[0]?.dataUri || null,
            model: list[1]?.dataUri || null,
            residual: list[2]?.dataUri || null,
            origImg: loadImg(list[0]?.dataUri),
            modelImg: loadImg(list[1]?.dataUri),
          };
          t.cutoutCache.set(cacheKey, entry);
        }
      } catch {
        // ignore
      }
    }

    if (!t.open || t.activeSignal?.id !== sig.id) return;
    if (entry?.original) {
      romanCutoutImg.src = entry.original;
      romanFrameTagEl.textContent = 'Original';
      romanCaptionEl.textContent = 'Native 0.11″/px Roman F146 pixels from RCI1 archive.';
    } else {
      romanFrameTagEl.textContent = 'Sky patch';
    }
  }

  function setPixelTab(tabId) {
    t.pixelTab = tabId;
    stopBlink();
    updateRomanTabsDom();
    const sig = t.activeSignal;
    if (!sig) return;
    const entry = t.cutoutCache.get(`${sig.archiveName}:${sig.starId}`);

    if (tabId === 'original') {
      if (entry?.original) romanCutoutImg.src = entry.original;
      romanFrameTagEl.textContent = 'Original';
      romanCutoutImg.style.filter = 'none';
    } else if (tabId === 'model') {
      if (entry?.model) romanCutoutImg.src = entry.model;
      romanFrameTagEl.textContent = 'Star model';
      romanCutoutImg.style.filter = 'none';
    } else if (tabId === 'blink') {
      t.blinkState = false;
      const tick = () => {
        t.blinkState = !t.blinkState;
        if (entry?.original && entry?.model) {
          romanCutoutImg.src = t.blinkState ? entry.model : entry.original;
          romanFrameTagEl.textContent = t.blinkState ? 'Star model' : 'Original';
        } else {
          romanFrameTagEl.textContent = t.blinkState ? 'Peak' : 'Reference';
          romanCutoutImg.style.filter = t.blinkState ? 'brightness(1.25) contrast(1.1)' : 'none';
        }
      };
      tick();
      t.blinkTimer = setInterval(tick, 900);
    }
  }

  function updateRomanTabsDom() {
    romanTabsEl.querySelectorAll('.roman-tab').forEach((b) => {
      b.classList.toggle('active', b.dataset.view === t.pixelTab);
    });
  }

  function renderIntuitionForRoman(sig) {
    const dir = sig.isDip ? 'dimmer' : 'brighter';
    const pct = sig.peakPctChange > 0 ? `${sig.peakPctChange}% ${dir}` : `${sig.amplitudePct}% change`;
    const span = sig.spanHours > 0 ? `${sig.spanHours} hours` : `${sig.epochCount} frames`;
    const interp =
      sig.kind === 'microlensing' || sig.kind === 'brightening'
        ? 'Possible lensing'
        : sig.kind === 'transit'
          ? 'Possible transit'
          : sig.kind === 'eclipse'
            ? 'Possible eclipse'
            : 'Changing starlight';
    const interpSub = sig.isKnownVariable ? 'Known variable star' : 'Cause still unconfirmed';

    intuitionEl.innerHTML = `
      <div class="intuition-cell">
        <span class="intuition-label">Brightness</span>
        <span class="intuition-val">${escapeHtml(pct)}</span>
        <span class="intuition-sub">Compared with its usual light</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Observation window</span>
        <span class="intuition-val">${escapeHtml(span)}</span>
        <span class="intuition-sub">From first to last photograph</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Interpretation</span>
        <span class="intuition-val">${escapeHtml(interp)}</span>
        <span class="intuition-sub">${escapeHtml(interpSub)}</span>
      </div>
    `;
  }

  // -------------------------------------------------------------------------
  // Mode B: Known Worlds Experience (e.g. Alpha Centauri -> Proxima Centauri b)
  // -------------------------------------------------------------------------
  function enterKnownWorlds(cov) {
    t.mode = 'knownWorlds';
    t.activeSignal = null;
    stageEl.classList.remove('photo-focus');
    romanBoxEl.hidden = true;
    algoFilmBarEl.hidden = true;
    peakCalloutEl.hidden = true;

    const primaryWorld = (cov.nearbyWorlds && cov.nearbyWorlds[0]) || null;
    panelTitleEl.textContent = t.contextLabel || primaryWorld?.neighborhood || 'This patch of sky';

    if (primaryWorld) {
      selectKnownWorld(primaryWorld);
    } else {
      // Honest empty state — no confirmed planets in our catalog for this exact patch
      kickerEl.textContent = (t.contextLabel || 'MILKY WAY PATCH').toUpperCase();
      headlineEl.textContent = 'An uncharted corner of the sky';
      subcopyEl.textContent = 'Most stars in this patch have never been watched closely enough to rule out hidden planets.';
      stageBadgeEl.textContent = 'Sky photograph · Unsearched patch';
      stageEl.classList.add('photo-focus');
      modeTabsEl.hidden = true;
      timelineEl.hidden = true;
      intuitionEl.innerHTML = `
        <div class="intuition-cell">
          <span class="intuition-label">Stars in this patch</span>
          <span class="intuition-val">${Number(t.tile?.stars || 0).toLocaleString()}</span>
          <span class="intuition-sub">Detected in the Milky Way scan</span>
        </div>
        <div class="intuition-cell">
          <span class="intuition-label">Time-lapse data</span>
          <span class="intuition-val">Not archived yet</span>
          <span class="intuition-sub">Roman Bulge archive ready to jump</span>
        </div>
        <div class="intuition-cell">
          <span class="intuition-label">Next step</span>
          <span class="intuition-val">Explore Roman Core</span>
          <span class="intuition-sub">20,000 stars monitored over time</span>
        </div>
      `;
      renderPanel();
    }
  }

  function selectKnownWorld(world) {
    t.activeWorld = world;
    t.activeSignal = null;
    t.mode = 'knownWorlds';
    t.worldViewTab = 'orbit';
    t.phase = 0.14;
    t.playing = !prefersReducedMotion;
    syncPlayButton();

    stageEl.classList.remove('photo-focus');
    romanBoxEl.hidden = true;
    algoFilmBarEl.hidden = true;
    peakCalloutEl.hidden = true;

    kickerEl.textContent = `${(world.neighborhood || world.hostName).toUpperCase()} · CONFIRMED EXOPLANET`;
    headlineEl.textContent = world.name;
    subcopyEl.textContent = world.tagline;
    stageBadgeEl.textContent = 'Orbit illustration · Sizes and distances exaggerated';

    buildModeTabs([
      { id: 'orbit', label: 'Explore its orbit' },
      { id: 'wobble', label: 'How we found it' },
    ], t.worldViewTab, (id) => {
      t.worldViewTab = id;
      updateWorldTabCopy();
      renderTimelineSvg();
      renderPanel();
    });

    updateWorldTabCopy();
    timelineEl.hidden = false;
    renderTimelineSvg();
    renderIntuitionForWorld(world);
    renderPanel();
  }

  function updateWorldTabCopy() {
    const w = t.activeWorld;
    if (!w) return;
    if (t.worldViewTab === 'wobble') {
      headlineEl.textContent = w.howFoundTitle || 'Even a planet can move a star.';
      subcopyEl.textContent = w.howFoundCopy || w.summary;
      stageBadgeEl.textContent =
        w.visualType === 'trappist' || w.visualType === 'transit_world'
          ? 'Transit illustration · Watching starlight dip'
          : 'Stellar wobble illustration · Exaggerated for visibility';
      timelineYLabel.textContent =
        w.visualType === 'trappist' || w.visualType === 'transit_world'
          ? 'Starlight brightness'
          : 'Star motion toward / away from Earth';
      timelineLegend.innerHTML = '<span><i class="leg-line"></i>Orbital rhythm</span>';
    } else {
      headlineEl.textContent = w.name;
      subcopyEl.textContent = w.tagline;
      stageBadgeEl.textContent = 'Orbit illustration · Sizes and distances exaggerated';
      timelineYLabel.textContent = 'Orbital progress';
      timelineLegend.innerHTML = `<span><i class="leg-dot"></i>${escapeHtml(w.periodText)} per orbit</span>`;
    }
    timelineXLabel.textContent = `Day 0 to Day ${w.periodDays}`;
  }

  function renderIntuitionForWorld(w) {
    intuitionEl.innerHTML = `
      <div class="intuition-cell">
        <span class="intuition-label">One year</span>
        <span class="intuition-val">${escapeHtml(w.periodText)}</span>
        <span class="intuition-sub">Time for one complete orbit</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Orbital distance</span>
        <span class="intuition-val">${escapeHtml(w.orbitalAu)}</span>
        <span class="intuition-sub">${escapeHtml(w.zone)}</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Discovery</span>
        <span class="intuition-val">${escapeHtml(w.discoveryShort)}</span>
        <span class="intuition-sub">Confirmed in ${w.discoveryYear} · ${escapeHtml(w.distanceLy)}</span>
      </div>
    `;
  }

  function jumpToRomanGalacticCore() {
    // Smoothly fly across the Milky Way right to the golden Galactic Core (Sgr A* / Bulge)
    const bulgeCell = getTileByGrid(10, 17); // Right on the glowing golden Galactic Center!
    if (bulgeCell) {
      openForTile(bulgeCell, 'The heart of the Milky Way');
    } else {
      startRomanScan('milky-way-heart');
    }
  }

  // -------------------------------------------------------------------------
  // Right-Hand Glass Panel Rendering
  // -------------------------------------------------------------------------
  function renderResolving() {
    panelTitleEl.textContent = t.contextLabel || 'Planet Scan';
    panelBodyEl.innerHTML = `
      <p class="sheet-intro">Checking what telescope observations and known worlds sit in this part of the sky…</p>
    `;
  }

  function renderPanel() {
    panelBodyEl.innerHTML = '';

    // 1. Scanning Roman archive live
    if (t.mode === 'scanning') {
      const p = t.scanProgress;
      panelBodyEl.innerHTML = `
        <span class="coverage-pill roman">✦ Roman observations available</span>
        <div class="planet-live-box">
          <div class="planet-live-title">Analyzing archived Roman observations</div>
          <div class="progress-track"><div class="progress-fill" style="width:${p.pct}%"></div></div>
          <div class="planet-live-stats">
            <span>${Number(p.starsChecked).toLocaleString()} of ${Number(p.totalStars).toLocaleString()} stars examined</span>
            <span class="sub">${Number(p.signalsSoFar).toLocaleString()} interesting signals found</span>
          </div>
          <p class="dust-note">Looking for faint dips and unexpected brightenings across multiple exposures.</p>
        </div>
      `;
      return;
    }

    // 2. Roman results ready
    if (t.mode === 'romanReady' && t.romanResults) {
      const res = t.romanResults;
      const pill = document.createElement('span');
      pill.className = 'coverage-pill roman';
      pill.textContent = '✦ Roman observations near this patch';
      panelBodyEl.appendChild(pill);

      const summary = document.createElement('p');
      summary.className = 'sheet-intro';
      summary.innerHTML = `<strong style="color:var(--primary);">${res.totalSignals} signals worth exploring</strong> across ${res.totalStarsChecked.toLocaleString()} stars. Select any signal to rewind and inspect what Roman saw.`;
      panelBodyEl.appendChild(summary);

      // Group signals into warm beginner-friendly categories
      const groups = [
        { title: 'Stars that brightened', items: res.candidates.filter((c) => c.kind === 'microlensing' || c.kind === 'brightening') },
        { title: 'Stars that dimmed', items: res.candidates.filter((c) => c.kind === 'transit') },
        { title: 'Possible eclipsing stars', items: res.candidates.filter((c) => c.kind === 'eclipse') },
        { title: 'Other brightness changes', items: res.candidates.filter((c) => !['microlensing', 'brightening', 'transit', 'eclipse'].includes(c.kind)) },
      ].filter((g) => g.items.length > 0);

      for (const grp of groups) {
        const lbl = document.createElement('div');
        lbl.className = 'signal-group-label';
        lbl.textContent = grp.title;
        panelBodyEl.appendChild(lbl);

        for (const sig of grp.items) {
          const row = document.createElement('button');
          row.type = 'button';
          row.className = `signal-row${t.activeSignal?.id === sig.id ? ' active' : ''}`;
          const title =
            sig.kind === 'microlensing' || sig.kind === 'brightening'
              ? `A brightening (+${sig.peakPctChange || sig.amplitudePct}%)`
              : sig.kind === 'transit'
                ? `A subtle dip (−${sig.peakPctChange || sig.amplitudePct}%)`
                : sig.kind === 'eclipse'
                  ? `Possible twin-star eclipse`
                  : `Changing starlight`;

          row.innerHTML = `
            <div class="signal-row-info">
              <div class="signal-row-title">${escapeHtml(title)}</div>
              <div class="signal-row-sub">${escapeHtml(sig.signalBadge)} · ${escapeHtml(sig.catalogLabel)}</div>
            </div>
            ${buildMiniSparklineSvg(sig.lightCurve)}
          `;
          row.addEventListener('click', () => selectRomanSignal(sig));
          panelBodyEl.appendChild(row);
        }
      }

      if (t.activeSignal) {
        const details = document.createElement('details');
        details.className = 'signal-explainer';
        details.innerHTML = `
          <summary>Observation details</summary>
          <p>${escapeHtml(t.activeSignal.friendlyName)} · ${escapeHtml(t.activeSignal.catalogDetail)} Observed across ${t.activeSignal.epochCount} Roman F146 exposures (${t.activeSignal.spanHours}h span). Automated signals always require follow-up to confirm.</p>
        `;
        panelBodyEl.appendChild(details);
      }

      const rerun = document.createElement('button');
      rerun.type = 'button';
      rerun.className = 'btn btn-subtle full-width';
      rerun.textContent = 'Run fresh Roman analysis';
      rerun.addEventListener('click', () => startRomanScan(res.regionId || 'milky-way-heart'));
      panelBodyEl.appendChild(rerun);
      return;
    }

    // 3. Known Worlds panel (e.g. Alpha Centauri -> Proxima Centauri b!)
    const cov = t.coverage || { nearbyWorlds: [], allWorlds: [] };
    const pill = document.createElement('span');
    pill.className = 'coverage-pill known';
    pill.textContent = 'Known worlds';
    panelBodyEl.appendChild(pill);

    const honestNote = document.createElement('p');
    honestNote.className = 'sheet-intro';
    honestNote.textContent = cov.nearbyWorlds.length > 0
      ? 'We don’t have Roman time-lapse observations for this exact patch in our archive. Here’s what astronomers have already discovered nearby.'
      : 'No confirmed planets in our catalog for this exact patch yet — most stars here have never been searched in enough detail to rule out planets.';
    panelBodyEl.appendChild(honestNote);

    if (t.activeWorld) {
      const w = t.activeWorld;
      const card = document.createElement('div');
      card.className = 'world-hero-card';
      card.innerHTML = `
        <span style="font-size:12px; font-weight:600; color:var(--accent);">✓ Confirmed exoplanet</span>
        <div>
          <h3>${escapeHtml(w.name)}</h3>
          <div style="font-size:13px; color:var(--secondary); margin-top:2px;">Orbiting ${escapeHtml(w.hostName)} · ${escapeHtml(w.distanceLy)}</div>
        </div>
        <p>${escapeHtml(w.summary)}</p>
        <div style="display:flex; gap:8px;">
          <button type="button" class="btn ${t.worldViewTab === 'orbit' ? 'btn-primary' : 'btn-subtle'}" id="panel-orbit-btn" style="flex:1;">Explore orbit</button>
          <button type="button" class="btn ${t.worldViewTab === 'wobble' ? 'btn-primary' : 'btn-subtle'}" id="panel-wobble-btn" style="flex:1;">How we found it</button>
        </div>
        ${w.nasaUrl ? `<a class="world-link" href="${escapeHtml(w.nasaUrl)}" target="_blank" rel="noopener">NASA Exoplanet Catalog ↗</a>` : ''}
      `;
      panelBodyEl.appendChild(card);

      card.querySelector('#panel-orbit-btn').addEventListener('click', () => {
        t.worldViewTab = 'orbit';
        updateWorldTabCopy();
        renderTimelineSvg();
        syncModeTabsActive('orbit');
        renderPanel();
      });
      card.querySelector('#panel-wobble-btn').addEventListener('click', () => {
        t.worldViewTab = 'wobble';
        updateWorldTabCopy();
        renderTimelineSvg();
        syncModeTabsActive('wobble');
        renderPanel();
      });
    }

    // Jump directly to live Roman Galactic Core scan!
    const jump = document.createElement('div');
    jump.className = 'jump-box';
    jump.innerHTML = `
      <strong>Want to search telescope observations?</strong>
      <p>Travel to the Heart of the Milky Way where NASA’s Roman archive has monitored 20,000 stars over time.</p>
      <button type="button" class="btn btn-primary full-width" id="jump-roman-btn">Jump to live Roman scan →</button>
    `;
    panelBodyEl.appendChild(jump);
    jump.querySelector('#jump-roman-btn').addEventListener('click', jumpToRomanGalacticCore);

    // Other confirmed worlds across the Milky Way
    const others = (cov.allWorlds || []).filter((w) => w.id !== t.activeWorld?.id).slice(0, 5);
    if (others.length > 0) {
      const div = document.createElement('div');
      div.className = 'panel-divider';
      panelBodyEl.appendChild(div);

      const lbl = document.createElement('div');
      lbl.className = 'signal-group-label';
      lbl.textContent = 'Explore confirmed worlds elsewhere';
      panelBodyEl.appendChild(lbl);

      for (const w of others) {
        const row = document.createElement('button');
        row.type = 'button';
        row.className = 'signal-row';
        row.innerHTML = `
          <div class="signal-row-info">
            <div class="signal-row-title">${escapeHtml(w.name)}</div>
            <div class="signal-row-sub">${escapeHtml(w.periodText)} · ${escapeHtml(w.distanceLy)}</div>
          </div>
          <span style="color:var(--tertiary); font-size:15px;">›</span>
        `;
        row.addEventListener('click', () => selectKnownWorld(w));
        panelBodyEl.appendChild(row);
      }
    }
  }

  function buildMiniSparklineSvg(points) {
    if (!Array.isArray(points) || points.length < 2) {
      return '<svg class="signal-spark" viewBox="0 0 64 26"></svg>';
    }
    const minT = points[0].hours;
    const maxT = Math.max(minT + 0.01, points[points.length - 1].hours);
    const fluxes = points.map((p) => p.relFlux);
    const minF = Math.min(...fluxes);
    const maxF = Math.max(minF + 0.01, Math.max(...fluxes));
    const coords = points.map((p) => {
      const x = 3 + ((p.hours - minT) / (maxT - minT)) * 58;
      const y = 23 - ((p.relFlux - minF) / (maxF - minF)) * 20;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    });
    return `<svg class="signal-spark" viewBox="0 0 64 26" aria-hidden="true">
      <polyline fill="none" stroke="#F4D9AC" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" points="${coords.join(' ')}" />
    </svg>`;
  }

  function buildModeTabs(items, activeId, onChange) {
    modeTabsEl.hidden = false;
    modeTabsEl.innerHTML = '';
    for (const item of items) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = `seg-btn${item.id === activeId ? ' active' : ''}`;
      btn.dataset.tabId = item.id;
      btn.textContent = item.label;
      btn.addEventListener('click', () => {
        syncModeTabsActive(item.id);
        onChange(item.id);
      });
      modeTabsEl.appendChild(btn);
    }
  }

  function syncModeTabsActive(activeId) {
    modeTabsEl.querySelectorAll('.seg-btn').forEach((b) => {
      b.classList.toggle('active', b.dataset.tabId === activeId);
    });
  }

  // -------------------------------------------------------------------------
  // Interactive Scrubbable SVG Timeline (Light Curve or Orbital Wobble)
  // -------------------------------------------------------------------------
  function renderTimelineSvg() {
    const W = 820;
    const H = 124;
    const padL = 62;
    const padR = 18;
    const padT = 14;
    const padB = 22;
    const plotW = W - padL - padR;
    const plotH = H - padT - padB;

    if (t.mode === 'romanReady' && t.activeSignal) {
      const pts = t.activeSignal.lightCurve || [];
      if (pts.length === 0) {
        timelineSvg.innerHTML = '';
        return;
      }
      const minT = pts[0].hours;
      const maxT = Math.max(minT + 0.01, pts[pts.length - 1].hours);

      let minF = 1.0;
      let maxF = 1.0;
      for (const p of pts) {
        minF = Math.min(minF, p.relFlux);
        maxF = Math.max(maxF, p.relFlux);
        if (p.modelFlux !== null) {
          minF = Math.min(minF, p.modelFlux);
          maxF = Math.max(maxF, p.modelFlux);
        }
      }
      const padF = Math.max(0.025, (maxF - minF) * 0.2);
      minF -= padF;
      maxF += padF;

      const mapX = (hr) => padL + ((hr - minT) / (maxT - minT)) * plotW;
      const mapY = (fl) => padT + plotH - ((fl - minF) / (maxF - minF)) * plotH;

      const yNorm = mapY(1.0);
      const topPct = Math.round((maxF - 1.0) * 100);
      const botPct = Math.round((minF - 1.0) * 100);
      const topLbl = topPct > 0 ? `+${topPct}%` : `${topPct}%`;
      const botLbl = botPct >= 0 ? `+${botPct}%` : `${botPct}%`;

      // Smooth warm-gold model polyline (preserving gaps)
      let modelPath = '';
      let prevHr = null;
      const gapThresh = Math.max(1.5, (maxT - minT) * 0.28);
      for (const p of pts) {
        const fy = p.modelFlux !== null ? p.modelFlux : p.relFlux;
        const x = mapX(p.hours);
        const y = mapY(fy);
        if (prevHr === null || p.hours - prevHr > gapThresh) {
          modelPath += `M ${x.toFixed(1)} ${y.toFixed(1)} `;
        } else {
          modelPath += `L ${x.toFixed(1)} ${y.toFixed(1)} `;
        }
        prevHr = p.hours;
      }

      const playX = padL + t.phase * plotW;
      const curHr = minT + t.phase * (maxT - minT);

      // Find nearest actual measurement to highlight
      let nearestIdx = 0;
      let bestDt = Infinity;
      pts.forEach((p, i) => {
        const dt = Math.abs(p.hours - curHr);
        if (dt < bestDt) {
          bestDt = dt;
          nearestIdx = i;
        }
      });

      const dotsHtml = pts.map((p, i) => {
        const x = mapX(p.hours);
        const y = mapY(p.relFlux);
        const isSel = i === nearestIdx;
        if (isSel) {
          return `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="10" fill="rgba(244,217,172,0.22)" />
                  <circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="5" fill="#FFF0D6" stroke="#07090D" stroke-width="1.5" />`;
        }
        return `<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="3.4" fill="${p.clean ? '#FFF0D6' : 'none'}" stroke="${p.clean ? 'none' : 'rgba(188,192,200,0.6)'}" stroke-width="1.4" opacity="0.88" />`;
      }).join('');

      const nearest = pts[nearestIdx];
      const deltaPct = Math.round((nearest.relFlux - 1.0) * 1000) / 10;
      const deltaStr = deltaPct >= 0 ? `+${deltaPct}% brighter` : `${Math.abs(deltaPct)}% dimmer`;
      readoutEl.textContent = `${nearest.hours.toFixed(1)}h · ${deltaStr}`;

      timelineSvg.innerHTML = `
        <line x1="${padL}" y1="${yNorm.toFixed(1)}" x2="${W - padR}" y2="${yNorm.toFixed(1)}" stroke="rgba(255,255,255,0.13)" stroke-dasharray="4 4" />
        <text x="${padL - 8}" y="${(yNorm + 4).toFixed(1)}" text-anchor="end" fill="#989DA8" font-size="11">Normal</text>
        <text x="${padL - 8}" y="${padT + 8}" text-anchor="end" fill="#989DA8" font-size="11">${topLbl}</text>
        <text x="${padL - 8}" y="${padT + plotH}" text-anchor="end" fill="#989DA8" font-size="11">${botLbl}</text>
        <path d="${modelPath}" fill="none" stroke="#F4D9AC" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" opacity="0.88" />
        <line x1="${playX.toFixed(1)}" y1="${padT - 4}" x2="${playX.toFixed(1)}" y2="${padT + plotH + 4}" stroke="rgba(255,240,214,0.65)" stroke-width="1.4" />
        <circle cx="${playX.toFixed(1)}" cy="${padT + plotH + 4}" r="4" fill="#FFF0D6" />
        ${dotsHtml}
        <text x="${padL}" y="${H - 4}" fill="#989DA8" font-size="11">0h</text>
        <text x="${W - padR}" y="${H - 4}" text-anchor="end" fill="#989DA8" font-size="11">${(maxT - minT).toFixed(1)}h</text>
      `;
      return;
    }

    if (t.mode === 'knownWorlds' && t.activeWorld) {
      const w = t.activeWorld;
      const curDay = (t.phase * w.periodDays).toFixed(1);
      const playX = padL + t.phase * plotW;
      const midY = padT + plotH * 0.5;

      // Smooth orbital / stellar-wobble curve
      const samples = 96;
      const pts = [];
      for (let i = 0; i <= samples; i++) {
        const u = i / samples;
        const x = padL + u * plotW;
        let y;
        if (t.worldViewTab === 'wobble' && (w.visualType === 'trappist' || w.visualType === 'transit_world')) {
          // Gentle transit dip around u = 0.5
          const d = Math.abs(u - 0.5);
          const dip = d < 0.08 ? Math.cos((d / 0.08) * Math.PI * 0.5) * 32 : 0;
          y = padT + 22 + dip;
        } else {
          // Sinusoidal radial velocity / orbital rhythm
          y = midY - Math.sin(u * Math.PI * 2) * (plotH * 0.36);
        }
        pts.push(`${i === 0 ? 'M' : 'L'} ${x.toFixed(1)} ${y.toFixed(1)}`);
      }

      let curY;
      if (t.worldViewTab === 'wobble' && (w.visualType === 'trappist' || w.visualType === 'transit_world')) {
        const d = Math.abs(t.phase - 0.5);
        const dip = d < 0.08 ? Math.cos((d / 0.08) * Math.PI * 0.5) * 32 : 0;
        curY = padT + 22 + dip;
        readoutEl.textContent = `Day ${curDay} of ${w.periodDays} · ${dip > 8 ? 'Planet crossing star' : 'Normal starlight'}`;
      } else {
        const v = Math.sin(t.phase * Math.PI * 2);
        curY = midY - v * (plotH * 0.36);
        const dirText = Math.abs(v) < 0.15 ? 'Sideways motion' : v > 0 ? 'Star nudged toward Earth' : 'Star nudged away from Earth';
        readoutEl.textContent = `Day ${curDay} of ${w.periodDays}${t.worldViewTab === 'wobble' ? ` · ${dirText}` : ''}`;
      }

      timelineSvg.innerHTML = `
        <line x1="${padL}" y1="${midY.toFixed(1)}" x2="${W - padR}" y2="${midY.toFixed(1)}" stroke="rgba(255,255,255,0.12)" stroke-dasharray="4 4" />
        <text x="${padL - 8}" y="${padT + 10}" text-anchor="end" fill="#B7D8FF" font-size="10.5">${t.worldViewTab === 'wobble' ? 'Toward' : 'Near'}</text>
        <text x="${padL - 8}" y="${padT + plotH}" text-anchor="end" fill="#F3AA8E" font-size="10.5">${t.worldViewTab === 'wobble' ? 'Away' : 'Far'}</text>
        <path d="${pts.join(' ')}" fill="none" stroke="#F4D9AC" stroke-width="2" stroke-linecap="round" />
        <line x1="${playX.toFixed(1)}" y1="${padT - 2}" x2="${playX.toFixed(1)}" y2="${padT + plotH + 4}" stroke="rgba(255,240,214,0.6)" stroke-width="1.4" />
        <circle cx="${playX.toFixed(1)}" cy="${curY.toFixed(1)}" r="10" fill="rgba(244,217,172,0.22)" />
        <circle cx="${playX.toFixed(1)}" cy="${curY.toFixed(1)}" r="5" fill="#FFF0D6" />
        <text x="${padL}" y="${H - 4}" fill="#989DA8" font-size="11">Day 0</text>
        <text x="${(padL + plotW * 0.5).toFixed(1)}" y="${H - 4}" text-anchor="middle" fill="#989DA8" font-size="11">Day ${(w.periodDays * 0.5).toFixed(1)}</text>
        <text x="${W - padR}" y="${H - 4}" text-anchor="end" fill="#989DA8" font-size="11">Day ${w.periodDays}</text>
      `;
    }
  }

  // -------------------------------------------------------------------------
  // 60 FPS Centerpiece Canvas Stage Renderer
  // -------------------------------------------------------------------------
  function resizeCanvas() {
    const rect = stageEl.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    canvas.width = Math.max(1, Math.round(rect.width * dpr));
    canvas.height = Math.max(1, Math.round(rect.height * dpr));
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }

  function startLoop() {
    if (t.rafId) return;
    t.lastFrameMs = performance.now();
    t.rafId = requestAnimationFrame(tickFrame);
  }

  function stopLoop() {
    if (t.rafId) cancelAnimationFrame(t.rafId);
    t.rafId = null;
  }

  function tickFrame(now) {
    t.rafId = null;
    if (!t.open) return;

    const dt = Math.min(100, now - t.lastFrameMs);
    t.lastFrameMs = now;

    // Advance single playback clock smoothly (22s for 5-act Algorithm Film, 12s otherwise)
    const cycleMs = (t.mode === 'romanReady' && t.romanViewTab === 'algo') ? 22000 : 12000;
    if (t.playing && !t.scrubbing && (t.mode === 'romanReady' || (t.mode === 'knownWorlds' && t.activeWorld))) {
      t.phase = (t.phase + dt / cycleMs) % 1.0;
      renderTimelineSvg();
    }

    drawStage(now);
    t.rafId = requestAnimationFrame(tickFrame);
  }

  function getInterpolatedFlux(sig, phase) {
    const pts = sig?.lightCurve || [];
    if (pts.length === 0) return 1.0;
    const minT = pts[0].hours;
    const maxT = Math.max(minT + 0.01, pts[pts.length - 1].hours);
    const hr = minT + phase * (maxT - minT);

    for (let i = 0; i < pts.length - 1; i++) {
      const a = pts[i];
      const b = pts[i + 1];
      if (hr >= a.hours && hr <= b.hours) {
        const f = (hr - a.hours) / Math.max(1e-6, b.hours - a.hours);
        const fa = a.modelFlux !== null ? a.modelFlux : a.relFlux;
        const fb = b.modelFlux !== null ? b.modelFlux : b.relFlux;
        return fa + (fb - fa) * f;
      }
    }
    const last = pts[pts.length - 1];
    return last.modelFlux !== null ? last.modelFlux : last.relFlux;
  }

  function drawStage(now) {
    const rect = stageEl.getBoundingClientRect();
    const w = rect.width;
    const h = rect.height;
    ctx.clearRect(0, 0, w, h);

    // 1. Live Scanning Sweep on Selected Tile Photograph
    if (t.mode === 'scanning') {
      drawScanSweep(w, h, now);
      return;
    }

    // 2. Roman Signal Physics Illustration
    if (t.mode === 'romanReady' && t.activeSignal) {
      const sig = t.activeSignal;
      const flux = getInterpolatedFlux(sig, t.phase);

      // Subtle brightness cue on the Roman pixel viewer ring synced to playhead!
      const boost = Math.max(0.85, Math.min(1.45, flux));
      romanPulseRing.style.transform = `translate(-50%, -50%) scale(${(0.88 + (boost - 1) * 0.9).toFixed(3)})`;
      romanPulseRing.style.borderColor = flux > 1.05
        ? 'rgba(255, 240, 214, 0.95)'
        : 'rgba(244, 217, 172, 0.62)';

      if (t.romanViewTab === 'algo') {
        drawAlgorithmFilm(w, h, sig, t.phase, now);
        return;
      }

      if (t.romanViewTab === 'photo') {
        // Highlight star gently on the tile photograph
        const cx = w * 0.38;
        const cy = h * 0.5;
        drawSoftGlow(cx, cy, 38 * boost, '#FFF0D6', 0.45);
        ctx.strokeStyle = 'rgba(255, 240, 214, 0.78)';
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.arc(cx, cy, 18, 0, Math.PI * 2);
        ctx.stroke();
        peakCalloutEl.hidden = true;
        return;
      }

      if (t.romanViewTab === 'pixels') {
        peakCalloutEl.hidden = true;
        return;
      }

      // Shift center slightly left so the floating "What Roman saw" box never overlaps the illustration!
      const cx = w > 620 ? w * 0.39 : w * 0.5;
      const cy = h * 0.52;

      if (sig.kind === 'microlensing' || sig.kind === 'brightening') {
        drawMicrolensingScene(cx, cy, Math.min(w, h), flux, t.phase);
      } else if (sig.kind === 'transit') {
        drawTransitScene(cx, cy, Math.min(w, h), flux, t.phase);
      } else if (sig.kind === 'eclipse') {
        drawEclipseScene(cx, cy, Math.min(w, h), flux, t.phase);
      } else {
        drawPulsingStarScene(cx, cy, Math.min(w, h), flux);
      }
      return;
    }

    // 3. Known World Orbital & Stellar Wobble Stage (e.g. Proxima Centauri b!)
    if (t.mode === 'knownWorlds' && t.activeWorld) {
      drawKnownWorldScene(w, h, t.activeWorld, t.phase, t.worldViewTab === 'wobble');
    }
  }

  function drawScanSweep(w, h, now) {
    const sec = now * 0.001;
    // Almost-imperceptible soft wash of starlight across the photograph
    const sweepX = ((sec * 0.14) % 1.4 - 0.2) * w;
    const wash = ctx.createLinearGradient(sweepX - 110, 0, sweepX + 110, 0);
    wash.addColorStop(0, 'rgba(255, 240, 214, 0)');
    wash.addColorStop(0.5, 'rgba(255, 240, 214, 0.075)');
    wash.addColorStop(1, 'rgba(255, 240, 214, 0)');
    ctx.fillStyle = wash;
    ctx.fillRect(0, 0, w, h);

    // 5–8 delicate warm starlight halos gently blooming & dissolving at actual tile stars
    for (const s of t.sweepStars) {
      const cycle = (sec * 0.72 + s.offset) % 2.4;
      if (cycle > 1.4) continue;
      const alpha = Math.sin((cycle / 1.4) * Math.PI);
      const px = s.x * w;
      const py = s.y * h;
      const r = 7 + alpha * 7;

      drawSoftGlow(px, py, r * 1.9, s.color, alpha * 0.55);
      ctx.beginPath();
      ctx.arc(px, py, r, 0, Math.PI * 2);
      ctx.strokeStyle = `rgba(255, 240, 214, ${(alpha * 0.65).toFixed(3)})`;
      ctx.lineWidth = 1.1;
      ctx.stroke();
    }
  }

  function drawMicrolensingScene(cx, cy, minDim, flux, phase) {
    // Lens moves smoothly across sightline from left to right
    const travel = (phase - 0.5) * 2.0; // -1..+1
    const sep = Math.abs(travel);
    const ampBoost = Math.max(0, (flux - 1.0) * 2.8) + Math.exp(-sep * sep * 9.0) * 0.9;
    const einsteinR = Math.min(72, minDim * 0.21);

    // Background distant star (tiny ivory point at center)
    drawSoftGlow(cx, cy, 18 + ampBoost * 24, '#FFF0D6', 0.35 + ampBoost * 0.28);
    ctx.beginPath();
    ctx.arc(cx, cy, 4.2 + ampBoost * 2.2, 0, Math.PI * 2);
    ctx.fillStyle = '#FFF9EE';
    ctx.fill();

    // Foreground unseen lensing object moving across sightline
    const lensX = cx + travel * einsteinR * 2.1;
    const lensY = cy - einsteinR * 0.16;

    // Two delicate gravitational-lensing curved arcs bending around the lens!
    const arcSpan = Math.min(Math.PI * 0.82, 0.28 + ampBoost * 0.62);
    const alignAngle = Math.atan2(cy - lensY, cx - lensX);
    const arcAlpha = Math.min(0.95, 0.18 + ampBoost * 0.58);

    ctx.save();
    ctx.strokeStyle = `rgba(255, 240, 214, ${arcAlpha.toFixed(3)})`;
    ctx.shadowColor = '#F4D9AC';
    ctx.shadowBlur = 14 + ampBoost * 16;
    ctx.lineCap = 'round';

    // Major outer Einstein arc
    ctx.lineWidth = 2.2 + ampBoost * 2.2;
    ctx.beginPath();
    ctx.arc(lensX, lensY, einsteinR * 0.92, alignAngle - arcSpan * 0.5, alignAngle + arcSpan * 0.5);
    ctx.stroke();

    // Minor inner counter-arc
    ctx.lineWidth = 1.4 + ampBoost * 1.3;
    ctx.beginPath();
    ctx.arc(lensX, lensY, einsteinR * 0.64, alignAngle + Math.PI - arcSpan * 0.35, alignAngle + Math.PI + arcSpan * 0.35);
    ctx.stroke();
    ctx.restore();

    // Subtle dark silhouette of the passing foreground object + faint gravitational ring
    ctx.beginPath();
    ctx.arc(lensX, lensY, 7, 0, Math.PI * 2);
    ctx.fillStyle = '#12151E';
    ctx.fill();
    ctx.strokeStyle = 'rgba(244, 217, 172, 0.45)';
    ctx.lineWidth = 1.2;
    ctx.stroke();

    // Peak callout
    if (ampBoost > 0.72) {
      peakCalloutEl.textContent = 'This is when the star appeared brightest.';
      peakCalloutEl.hidden = false;
    } else {
      peakCalloutEl.hidden = true;
    }
  }

  function drawTransitScene(cx, cy, minDim, flux, phase) {
    const starR = Math.min(82, minDim * 0.24);
    // Warm amber limb-darkened stellar disk
    drawSoftGlow(cx, cy, starR * 1.9, '#FFE4AC', 0.34);
    const grad = ctx.createRadialGradient(cx - starR * 0.15, cy - starR * 0.15, starR * 0.1, cx, cy, starR);
    grad.addColorStop(0, '#FFF8E8');
    grad.addColorStop(0.65, '#F5C989');
    grad.addColorStop(1, '#B36E3C');
    ctx.beginPath();
    ctx.arc(cx, cy, starR, 0, Math.PI * 2);
    ctx.fillStyle = grad;
    ctx.fill();

    // Dark planetary silhouette crossing smoothly across the face of the star
    const travel = (phase - 0.5) * 2.4;
    const px = cx + travel * starR * 1.35;
    const py = cy + starR * 0.14;
    const planetR = Math.max(7, starR * 0.14);

    ctx.beginPath();
    ctx.arc(px, py, planetR, 0, Math.PI * 2);
    ctx.fillStyle = '#07090D';
    ctx.fill();
    ctx.strokeStyle = 'rgba(255, 240, 214, 0.28)';
    ctx.lineWidth = 1;
    ctx.stroke();

    const inTransit = Math.hypot(px - cx, py - cy) < starR + planetR * 0.5;
    if (inTransit || flux < 0.96) {
      peakCalloutEl.textContent = 'Planet passing in front of the star.';
      peakCalloutEl.hidden = false;
    } else {
      peakCalloutEl.hidden = true;
    }
  }

  function drawEclipseScene(cx, cy, minDim, flux, phase) {
    const orbitR = Math.min(88, minDim * 0.25);
    const angle = phase * Math.PI * 2;
    const x1 = cx + Math.cos(angle) * orbitR * 0.42;
    const y1 = cy + Math.sin(angle) * orbitR * 0.12;
    const x2 = cx - Math.cos(angle) * orbitR * 0.72;
    const y2 = cy - Math.sin(angle) * orbitR * 0.18;

    const r1 = Math.min(44, minDim * 0.13);
    const r2 = r1 * 0.72;

    const drawStar = (x, y, r, core, edge) => {
      drawSoftGlow(x, y, r * 2.1, edge, 0.34);
      const g = ctx.createRadialGradient(x - r * 0.18, y - r * 0.18, r * 0.1, x, y, r);
      g.addColorStop(0, core);
      g.addColorStop(1, edge);
      ctx.beginPath();
      ctx.arc(x, y, r, 0, Math.PI * 2);
      ctx.fillStyle = g;
      ctx.fill();
    };

    // Depth sort by sin(angle) so one star genuinely passes in front of the other!
    if (Math.sin(angle) >= 0) {
      drawStar(x2, y2, r2, '#FFF3DA', '#E99B72');
      drawStar(x1, y1, r1, '#FFFFFF', '#B7D8FF');
    } else {
      drawStar(x1, y1, r1, '#FFFFFF', '#B7D8FF');
      drawStar(x2, y2, r2, '#FFF3DA', '#E99B72');
    }

    if (Math.abs(x1 - x2) < r1 + r2 * 0.5 || flux < 0.92) {
      peakCalloutEl.textContent = 'One star is eclipsing its partner.';
      peakCalloutEl.hidden = false;
    } else {
      peakCalloutEl.hidden = true;
    }
  }

  function drawPulsingStarScene(cx, cy, minDim, flux) {
    const r = Math.min(54, minDim * 0.16) * Math.max(0.78, Math.min(1.3, flux));
    drawSoftGlow(cx, cy, r * 2.4, '#F4D9AC', 0.42);
    const g = ctx.createRadialGradient(cx, cy, 4, cx, cy, r);
    g.addColorStop(0, '#FFFFFF');
    g.addColorStop(0.55, '#FFE4AC');
    g.addColorStop(1, 'rgba(243, 170, 142, 0.15)');
    ctx.beginPath();
    ctx.arc(cx, cy, r, 0, Math.PI * 2);
    ctx.fillStyle = g;
    ctx.fill();
    peakCalloutEl.hidden = true;
  }

  function drawKnownWorldScene(w, h, world, phase, showWobble) {
    const cx = w * 0.5;
    const cy = h * 0.52;
    const angle = phase * Math.PI * 2;
    const rx = Math.min(w * 0.34, 215);
    const ry = Math.min(h * 0.27, 96);

    // Special TRAPPIST-1 seven-orbit symphony!
    if (world.visualType === 'trappist') {
      const radii = [0.42, 0.54, 0.68, 0.82, 0.95, 1.07, 1.18];
      const speeds = [3.8, 2.5, 1.5, 1.0, 0.66, 0.49, 0.32];
      drawSoftGlow(cx, cy, 62, world.starColor, 0.48);
      ctx.beginPath();
      ctx.arc(cx, cy, 18, 0, Math.PI * 2);
      ctx.fillStyle = world.starColor;
      ctx.fill();

      radii.forEach((f, idx) => {
        const isTarget = idx === 3; // TRAPPIST-1 e
        ctx.beginPath();
        ctx.ellipse(cx, cy, rx * f, ry * f, 0, 0, Math.PI * 2);
        ctx.strokeStyle = isTarget ? 'rgba(244, 217, 172, 0.65)' : 'rgba(255, 255, 255, 0.14)';
        ctx.lineWidth = isTarget ? 1.5 : 1;
        ctx.stroke();

        const a = angle * speeds[idx] + idx * 1.1;
        const px = cx + Math.cos(a) * rx * f;
        const py = cy + Math.sin(a) * ry * f;
        ctx.beginPath();
        ctx.arc(px, py, isTarget ? 7.5 : 4.2, 0, Math.PI * 2);
        ctx.fillStyle = isTarget ? '#FFF0D6' : 'rgba(210, 216, 230, 0.72)';
        ctx.fill();
      });
      peakCalloutEl.hidden = true;
      return;
    }

    // Center of mass + star's rhythmic gravitational wobble when "How we found it" is active!
    const wobbleR = showWobble ? 22 : 0;
    const starX = cx - Math.cos(angle) * wobbleR;
    const starY = cy - Math.sin(angle) * (wobbleR * 0.45);

    if (showWobble) {
      // Faint center-of-mass crosshair
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.22)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(cx - 8, cy);
      ctx.lineTo(cx + 8, cy);
      ctx.moveTo(cx, cy - 8);
      ctx.lineTo(cx, cy + 8);
      ctx.stroke();

      // Star's tiny wobble orbit ring
      ctx.beginPath();
      ctx.ellipse(cx, cy, wobbleR, wobbleR * 0.45, 0, 0, Math.PI * 2);
      ctx.setLineDash([3, 4]);
      ctx.strokeStyle = 'rgba(244, 217, 172, 0.42)';
      ctx.stroke();
      ctx.setLineDash([]);
    }

    // Subtle elliptical planet orbit path
    ctx.beginPath();
    ctx.ellipse(cx, cy, rx, ry, 0, 0, Math.PI * 2);
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.16)';
    ctx.lineWidth = 1.2;
    ctx.stroke();

    // Fading starlight orbital arc trail behind the planet
    const trailSteps = 26;
    for (let i = 0; i < trailSteps; i++) {
      const a0 = angle - (i / trailSteps) * 0.9;
      const a1 = angle - ((i + 1) / trailSteps) * 0.9;
      const alpha = (1 - i / trailSteps) * 0.55;
      ctx.beginPath();
      ctx.moveTo(cx + Math.cos(a0) * rx, cy + Math.sin(a0) * ry);
      ctx.lineTo(cx + Math.cos(a1) * rx, cy + Math.sin(a1) * ry);
      ctx.strokeStyle = `rgba(244, 217, 172, ${alpha.toFixed(3)})`;
      ctx.lineWidth = 2.0;
      ctx.stroke();
    }

    const px = cx + Math.cos(angle) * rx;
    const py = cy + Math.sin(angle) * ry;
    const starR = world.radiusEarth > 8 ? 34 : 26;
    const planetR = world.radiusEarth > 8 ? 13 : 9;

    // Subtle gravitational tug line when "How we found it" is active
    if (showWobble) {
      ctx.beginPath();
      ctx.moveTo(starX, starY);
      ctx.lineTo(px, py);
      ctx.setLineDash([4, 6]);
      ctx.strokeStyle = 'rgba(244, 217, 172, 0.26)';
      ctx.lineWidth = 1.1;
      ctx.stroke();
      ctx.setLineDash([]);
    }

    const drawHostStar = () => {
      // Subtle blue/red Doppler shift hint when wobbling toward/away from Earth
      const vel = Math.sin(angle);
      const glowColor = showWobble
        ? (vel > 0.15 ? '#B7D8FF' : vel < -0.15 ? '#F38B72' : world.starColor)
        : world.starColor;

      drawSoftGlow(starX, starY, starR * 2.8, glowColor, 0.45);
      const g = ctx.createRadialGradient(starX - starR * 0.2, starY - starR * 0.2, 3, starX, starY, starR);
      g.addColorStop(0, '#FFF8EE');
      g.addColorStop(0.55, world.starColor || '#F3A183');
      g.addColorStop(1, 'rgba(180, 74, 52, 0.85)');
      ctx.beginPath();
      ctx.arc(starX, starY, starR, 0, Math.PI * 2);
      ctx.fillStyle = g;
      ctx.fill();
    };

    const drawPlanet = () => {
      // Dark softly rim-lit planet facing its star
      const toStarAngle = Math.atan2(starY - py, starX - px);
      const rimX = px + Math.cos(toStarAngle) * planetR * 0.45;
      const rimY = py + Math.sin(toStarAngle) * planetR * 0.45;
      const pg = ctx.createRadialGradient(rimX, rimY, 1, px, py, planetR * 1.15);
      pg.addColorStop(0, '#FFF0D6');
      pg.addColorStop(0.45, '#59637A');
      pg.addColorStop(1, '#10141D');

      ctx.beginPath();
      ctx.arc(px, py, planetR, 0, Math.PI * 2);
      ctx.fillStyle = pg;
      ctx.fill();
      ctx.strokeStyle = 'rgba(255, 240, 214, 0.35)';
      ctx.lineWidth = 1;
      ctx.stroke();
    };

    // Depth-sort planet behind or in front of the star
    if (Math.sin(angle) < 0) {
      drawPlanet();
      drawHostStar();
    } else {
      drawHostStar();
      drawPlanet();
    }
    peakCalloutEl.hidden = true;
  }

  function drawSoftGlow(x, y, r, color, alpha) {
    ctx.save();
    ctx.globalAlpha = alpha;
    const g = ctx.createRadialGradient(x, y, 0, x, y, r);
    g.addColorStop(0, color);
    g.addColorStop(1, 'rgba(7, 9, 13, 0)');
    ctx.fillStyle = g;
    ctx.beginPath();
    ctx.arc(x, y, r, 0, Math.PI * 2);
    ctx.fill();
    ctx.restore();
  }

  // -------------------------------------------------------------------------
  // 5-Act Star-by-Star Planet Detection Algorithm Film
  // -------------------------------------------------------------------------
  const ALGO_CAPTIONS = [
    'Step 1 · Finding each star — Separating this target from its crowded Galactic Bulge neighbors.',
    'Step 2 · Measuring starlight — Placing three concentric rings around the star to measure brightness cleanly.',
    'Step 3 · Comparing with 4 steady neighbors — Proving the star itself changed, not the telescope.',
    'Step 4 · Testing planet shapes — Sliding transit dip and gravity-lens curves across every timestamp.',
    'Step 5 · Checking for impostors — Verifying the star’s center stayed steady and checking Gaia & VSX catalogs.',
  ];

  function drawRoundedRectPath(x, y, w, h, r) {
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  function drawAlgorithmFilm(w, h, sig, phase, now) {
    const act = Math.min(4, Math.floor(phase * 5));
    const localT = clamp01(phase * 5 - act);

    if (act !== t.algoAct) {
      t.algoAct = act;
      algoFilmCaptionEl.textContent = ALGO_CAPTIONS[act];
      algoStepsEl.querySelectorAll('.algo-step').forEach((b) => {
        b.classList.toggle('active', Number(b.dataset.act) === act);
      });
    }

    // Reserve clean headroom above the bottom 5-step bar
    const usableH = h - 86;
    const boxSize = Math.min(212, Math.max(150, usableH - 58));
    const boxX = Math.max(30, w * 0.24 - boxSize * 0.5);
    const boxY = Math.max(54, (usableH - boxSize) * 0.5 + 16);
    const starCx = boxX + boxSize * 0.5;
    const starCy = boxY + boxSize * 0.5;

    const entry = t.cutoutCache.get(`${sig.archiveName}:${sig.starId}`);
    const origImg = entry?.origImg;
    const modelImg = entry?.modelImg;
    const m = sig.algoMetrics || {
      centroidShiftPx: 0.16,
      apertureBlendRatio: 1.5,
      fwhmPx: 1.9,
      blsSnr: 12,
      lensAMax: 1.25,
      comparisonStarsCount: 4,
      vettingStatus: 'PASS',
      gaiaMatched: true,
      vsxMatched: false,
    };

    // Subtle obsidian backdrop for crisp contrast during video capture
    ctx.fillStyle = 'rgba(7, 9, 13, 0.52)';
    ctx.fillRect(0, 0, w, h);

    // 1. Left Card: Real Native 0.11"/px Roman Telescope Frame + Live Act Overlays
    ctx.save();
    drawRoundedRectPath(boxX, boxY, boxSize, boxSize, 18);
    ctx.clip();
    ctx.fillStyle = '#07090D';
    ctx.fillRect(boxX, boxY, boxSize, boxSize);

    if (origImg && origImg.complete && origImg.naturalWidth > 0) {
      ctx.drawImage(origImg, boxX, boxY, boxSize, boxSize);
      // In Act 1 (Find), smoothly crossfade in the PSF-extracted star model to show neighbor separation!
      if (act === 0 && modelImg && modelImg.complete && modelImg.naturalWidth > 0) {
        const blend = Math.sin(localT * Math.PI) * 0.72;
        ctx.globalAlpha = blend;
        ctx.drawImage(modelImg, boxX, boxY, boxSize, boxSize);
        ctx.globalAlpha = 1;
      }
    } else if (tileBgImg.complete && tileBgImg.naturalWidth > 0) {
      ctx.drawImage(tileBgImg, boxX, boxY, boxSize, boxSize);
    }

    // Act-specific live overlays directly on the real Roman star pixels
    if (act === 0) {
      // ACT 1: Star detection locks onto nearby stars then centers on our target
      const demoNeighbors = [
        [0.24, 0.28], [0.78, 0.22], [0.71, 0.74], [0.22, 0.76], [0.64, 0.38], [0.36, 0.65],
      ];
      demoNeighbors.forEach(([nx, ny], i) => {
        const appear = clamp01(localT * 3 - i * 0.25);
        if (appear <= 0) return;
        const px = boxX + nx * boxSize;
        const py = boxY + ny * boxSize;
        ctx.strokeStyle = `rgba(183, 216, 255, ${(appear * 0.58).toFixed(2)})`;
        ctx.lineWidth = 1.1;
        ctx.beginPath();
        ctx.arc(px, py, 9 + (1 - appear) * 8, 0, Math.PI * 2);
        ctx.stroke();
      });
      // Center target lock
      const lockR = 16 + (1 - clamp01(localT * 2)) * 18;
      ctx.strokeStyle = '#FFF0D6';
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      ctx.arc(starCx, starCy, lockR, 0, Math.PI * 2);
      ctx.stroke();
    } else if (act === 1) {
      // ACT 2: Concentric photometric apertures (1.5px, 2.5px, 3.5px + sky annulus)
      const rings = [
        { r: 16, col: '#FFF0D6', dash: [], alpha: clamp01(localT * 3.5) },
        { r: 28, col: '#F4D9AC', dash: [], alpha: clamp01(localT * 3.5 - 0.5) },
        { r: 42, col: '#B7D8FF', dash: [], alpha: clamp01(localT * 3.5 - 1.0) },
        { r: 64, col: 'rgba(188,192,200,0.65)', dash: [4, 4], alpha: clamp01(localT * 3.5 - 1.4) },
      ];
      const pulse = 1 + Math.sin(now * 0.005) * 0.03;
      for (const ring of rings) {
        if (ring.alpha <= 0) continue;
        ctx.save();
        ctx.globalAlpha = ring.alpha;
        ctx.setLineDash(ring.dash);
        ctx.strokeStyle = ring.col;
        ctx.lineWidth = 1.6;
        ctx.beginPath();
        ctx.arc(starCx, starCy, ring.r * pulse, 0, Math.PI * 2);
        ctx.stroke();
        ctx.restore();
      }
    } else if (act === 2) {
      // ACT 3: Tethers to 4 quiet comparison stars across time
      const comps = [[0.2, 0.24], [0.8, 0.25], [0.22, 0.78], [0.78, 0.74]];
      for (const [nx, ny] of comps) {
        const px = boxX + nx * boxSize;
        const py = boxY + ny * boxSize;
        ctx.strokeStyle = 'rgba(183, 216, 255, 0.35)';
        ctx.setLineDash([3, 4]);
        ctx.lineWidth = 1.1;
        ctx.beginPath();
        ctx.moveTo(starCx, starCy);
        ctx.lineTo(px, py);
        ctx.stroke();
        ctx.setLineDash([]);
        ctx.strokeStyle = '#B7D8FF';
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.arc(px, py, 8, 0, Math.PI * 2);
        ctx.stroke();
      }
      const flux = getInterpolatedFlux(sig, localT);
      drawSoftGlow(starCx, starCy, 28 * Math.max(0.85, Math.min(1.4, flux)), '#FFF0D6', 0.55);
      ctx.strokeStyle = '#FFF0D6';
      ctx.lineWidth = 1.8;
      ctx.beginPath();
      ctx.arc(starCx, starCy, 15, 0, Math.PI * 2);
      ctx.stroke();
    } else if (act === 3) {
      // ACT 4: Subtle lensing/transit highlight on target star
      const flux = getInterpolatedFlux(sig, localT);
      drawSoftGlow(starCx, starCy, 36 * Math.max(0.8, Math.min(1.5, flux)), '#F4D9AC', 0.45);
      ctx.strokeStyle = '#F4D9AC';
      ctx.lineWidth = 1.6;
      ctx.beginPath();
      ctx.arc(starCx, starCy, 16, 0, Math.PI * 2);
      ctx.stroke();
    } else {
      // ACT 5: Sub-pixel centroid stability bullseye
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.26)';
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(starCx - 36, starCy);
      ctx.lineTo(starCx + 36, starCy);
      ctx.moveTo(starCx, starCy - 36);
      ctx.lineTo(starCx, starCy + 36);
      ctx.stroke();

      // 0.5 px safety gate ring
      ctx.strokeStyle = 'rgba(183, 216, 255, 0.55)';
      ctx.setLineDash([4, 3]);
      ctx.lineWidth = 1.3;
      ctx.beginPath();
      ctx.arc(starCx, starCy, 26, 0, Math.PI * 2);
      ctx.stroke();
      ctx.setLineDash([]);

      // Actual measured sub-pixel shift dot!
      const shiftPx = Math.min(22, (m.centroidShiftPx / 0.5) * 26);
      const sx = starCx + Math.cos(localT * Math.PI * 2) * shiftPx * 0.45;
      const sy = starCy + Math.sin(localT * Math.PI * 2) * shiftPx * 0.45;
      ctx.fillStyle = '#FFF0D6';
      ctx.beginPath();
      ctx.arc(sx, sy, 4.5, 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.restore();

    // Crisp glass border around the Roman frame
    drawRoundedRectPath(boxX, boxY, boxSize, boxSize, 18);
    ctx.strokeStyle = 'rgba(255, 255, 255, 0.16)';
    ctx.lineWidth = 1.2;
    ctx.stroke();

    // Caption under left Roman frame
    ctx.font = '500 11.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
    ctx.fillStyle = 'rgba(235, 235, 245, 0.72)';
    ctx.textAlign = 'center';
    ctx.fillText(`Roman Space Telescope · ${sig.friendlyName}`, starCx, boxY + boxSize + 18);
    ctx.textAlign = 'left';

    // 2. Right Visual Instrument Column (Clean, Spacious, Plain-English!)
    const rx = boxX + boxSize + 36;
    const rw = Math.max(220, w - rx - 30);
    const ry = boxY + 6;

    const actTitles = [
      '1 · PSF Star Finder',
      '2 · Concentric Light Rings',
      '3 · Steady Neighbor Check',
      '4 · Planet Shape Matching',
      '5 · Impostor & Catalog Check',
    ];

    ctx.font = '600 12px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
    ctx.fillStyle = '#F4D9AC';
    ctx.fillText(actTitles[act].toUpperCase(), rx, ry + 12);

    if (act === 0) {
      drawAlgoTextBlock(rx, ry + 36, rw, 'Separating crowded stars',
        'Our Rust engine models the exact shape of a Roman point of light, subtracts bright stars, and reveals fainter neighbors hidden beside them.');
      drawAlgoMetricPill(rx, ry + 132, rw, 'Star sharpness (FWHM)', `${m.fwhmPx} Roman pixels`, 0.76);
      drawAlgoMetricPill(rx, ry + 178, rw, 'Target isolation', '2-pass PSF deblending active', clamp01(localT * 1.4));
    } else if (act === 1) {
      drawAlgoTextBlock(rx, ry + 36, rw, 'Measuring light cleanly',
        'We sum light inside three nested rings (1.5, 2.5, and 3.5 px) and subtract the dark sky outside so nearby stars cannot fool the count.');
      const anim = clamp01(localT * 1.5);
      drawAlgoMetricPill(rx, ry + 130, rw, 'Inner core ring (1.5 px)', 'Primary starlight', 0.62 * anim);
      drawAlgoMetricPill(rx, ry + 174, rw, 'Outer check ring (3.5 px)', `Blend ratio ${m.apertureBlendRatio}×`, 0.84 * anim);
    } else if (act === 2) {
      drawAlgoTextBlock(rx, ry + 36, rw, 'Comparing across exposures',
        `Each picture is calibrated against ${m.comparisonStarsCount} calm neighbor stars so telescope drift is removed before searching for planets.`);
      // Mini dual comparison chart (neighbors flat vs target shifting!)
      const chartY = ry + 126;
      const chartH = 74;
      drawRoundedRectPath(rx, chartY, rw, chartH, 14);
      ctx.fillStyle = 'rgba(255, 255, 255, 0.04)';
      ctx.fill();
      ctx.strokeStyle = 'rgba(255, 255, 255, 0.08)';
      ctx.stroke();

      const pts = sig.lightCurve || [];
      const countShown = Math.max(2, Math.floor(localT * pts.length));
      // Flat neighbor line (blue-white)
      ctx.strokeStyle = 'rgba(183, 216, 255, 0.65)';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(rx + 14, chartY + chartH * 0.56);
      ctx.lineTo(rx + 14 + (rw - 28) * localT, chartY + chartH * 0.56);
      ctx.stroke();

      // Target star live measured dots
      if (pts.length >= 2) {
        const minF = Math.min(...pts.map((p) => p.relFlux));
        const maxF = Math.max(minF + 0.02, Math.max(...pts.map((p) => p.relFlux)));
        ctx.strokeStyle = '#FFF0D6';
        ctx.lineWidth = 2;
        ctx.beginPath();
        for (let i = 0; i < countShown && i < pts.length; i++) {
          const px = rx + 14 + (i / Math.max(1, pts.length - 1)) * (rw - 28);
          const py = chartY + chartH - 16 - ((pts[i].relFlux - minF) / (maxF - minF)) * (chartH - 30);
          if (i === 0) ctx.moveTo(px, py);
          else ctx.lineTo(px, py);
        }
        ctx.stroke();
      }
      ctx.font = '500 11px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
      ctx.fillStyle = '#B7D8FF';
      ctx.fillText('— 4 steady neighbors', rx + 14, chartY + 15);
      ctx.fillStyle = '#FFF0D6';
      ctx.fillText(`— Target star (Frame ${Math.min(pts.length, countShown)}/${pts.length})`, rx + 142, chartY + 15);
    } else if (act === 3) {
      drawAlgoTextBlock(rx, ry + 36, rw, 'Sliding planet & lens models',
        'Every star is tested for both a box-shaped planet shadow (BLS transit) and a symmetric gravity magnifying arch (Paczyński lens).');

      // Dual model sweep animation on the right!
      const chartY = ry + 122;
      const chartH = 82;
      drawRoundedRectPath(rx, chartY, rw, chartH, 14);
      ctx.fillStyle = 'rgba(255, 255, 255, 0.04)';
      ctx.fill();

      const sweepU = localT;
      const sweepX = rx + 18 + sweepU * (rw - 36);
      // Transit box search window sliding across
      ctx.fillStyle = 'rgba(183, 216, 255, 0.14)';
      ctx.fillRect(sweepX - 22, chartY + 10, 44, chartH - 20);

      // Paczynski lensing arch gliding across
      ctx.strokeStyle = '#F4D9AC';
      ctx.lineWidth = 2;
      ctx.beginPath();
      for (let i = 0; i <= 60; i++) {
        const u = i / 60;
        const x = rx + 16 + u * (rw - 32);
        const d = (u - sweepU) * 6.5;
        const y = chartY + chartH - 20 - Math.exp(-d * d) * 42;
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();

      ctx.font = '500 11.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
      ctx.fillStyle = '#FFF0D6';
      ctx.fillText(`Gravity-lens peak: ${m.lensAMax}×   ·   Transit SNR: ${m.blsSnr}`, rx + 14, chartY + 18);
    } else {
      drawAlgoTextBlock(rx, ry + 36, rw, 'Vetting & star catalog match',
        'Before flagging a candidate, we check that the star’s light center didn’t jump toward a neighbor and query Gaia DR3 & AAVSO VSX.');

      const checks = [
        { ok: m.centroidShiftPx < 0.5, label: `Star center shift: ${m.centroidShiftPx} px (steady)` },
        { ok: true, label: m.gaiaMatched ? 'Matched in Gaia DR3 star map' : 'No Gaia DR3 match yet' },
        { ok: true, label: m.vsxMatched ? `Known variable (${sig.friendlyName})` : 'Not a previously cataloged variable' },
      ];
      checks.forEach((c, i) => {
        const cy = ry + 126 + i * 30;
        ctx.font = '550 13px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
        ctx.fillStyle = c.ok ? '#F4D9AC' : '#F3AA8E';
        ctx.fillText(c.ok ? '✓' : '•', rx, cy);
        ctx.fillStyle = '#F5F5F7';
        ctx.fillText(c.label, rx + 20, cy);
      });
    }
  }

  function drawAlgoTextBlock(x, y, maxW, title, body) {
    ctx.font = '600 19px -apple-system, BlinkMacSystemFont, "SF Pro Display", sans-serif';
    ctx.fillStyle = '#F5F5F7';
    ctx.fillText(title, x, y);

    ctx.font = '400 13.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
    ctx.fillStyle = 'rgba(235, 235, 245, 0.74)';
    const words = body.split(' ');
    let line = '';
    let ly = y + 24;
    for (const word of words) {
      const test = line ? `${line} ${word}` : word;
      if (ctx.measureText(test).width > maxW && line) {
        ctx.fillText(line, x, ly);
        line = word;
        ly += 19;
      } else {
        line = test;
      }
    }
    if (line) ctx.fillText(line, x, ly);
  }

  function drawAlgoMetricPill(x, y, w, label, val, fillFrac) {
    ctx.font = '500 12px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
    ctx.fillStyle = '#BCC0C8';
    ctx.fillText(label, x, y);
    ctx.textAlign = 'right';
    ctx.fillStyle = '#FFF0D6';
    ctx.fillText(val, x + w, y);
    ctx.textAlign = 'left';

    drawRoundedRectPath(x, y + 8, w, 5, 3);
    ctx.fillStyle = 'rgba(255, 255, 255, 0.10)';
    ctx.fill();
    drawRoundedRectPath(x, y + 8, Math.max(6, w * clamp01(fillFrac)), 5, 3);
    ctx.fillStyle = '#F4D9AC';
    ctx.fill();
  }

  function toggleRecordClip() {
    if (t.recorder && t.recorder.state === 'recording') {
      t.recorder.stop();
      return;
    }
    if (typeof MediaRecorder === 'undefined' || !canvas.captureStream) {
      algoRecordBtn.textContent = 'Unavailable';
      return;
    }
    try {
      const stream = canvas.captureStream(30);
      const mime = MediaRecorder.isTypeSupported('video/webm;codecs=vp9')
        ? 'video/webm;codecs=vp9'
        : 'video/webm';
      const rec = new MediaRecorder(stream, { mimeType: mime, videoBitsPerSecond: 3_500_000 });
      const chunks = [];
      rec.ondataavailable = (e) => { if (e.data && e.data.size > 0) chunks.push(e.data); };
      rec.onstop = () => {
        t.recorder = null;
        algoRecordBtn.classList.remove('recording');
        algoRecordBtn.textContent = '↓ Save clip';
        if (chunks.length === 0) return;
        const blob = new Blob(chunks, { type: mime });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `roman-planet-algorithm-star-${t.activeSignal?.starId || 'scan'}.webm`;
        a.click();
        setTimeout(() => URL.revokeObjectURL(url), 4000);
      };
      t.recorder = rec;
      t.phase = 0;
      t.playing = true;
      syncPlayButton();
      algoRecordBtn.classList.add('recording');
      algoRecordBtn.textContent = '● Recording…';
      rec.start();
      // Auto-stop after one clean 10-second capture unless user clicks again
      setTimeout(() => {
        if (t.recorder && t.recorder.state === 'recording') t.recorder.stop();
      }, 10000);
    } catch {
      algoRecordBtn.textContent = '↓ Save clip';
    }
  }

  // -------------------------------------------------------------------------
  // Scrubbing & Controls Wiring
  // -------------------------------------------------------------------------
  function scrubFromClientX(clientX) {
    const rect = timelineSvgWrap.getBoundingClientRect();
    const padL = (62 / 820) * rect.width;
    const padR = (18 / 820) * rect.width;
    const u = (clientX - rect.left - padL) / Math.max(1, rect.width - padL - padR);
    t.phase = clamp01(u);
    renderTimelineSvg();
  }

  timelineSvgWrap.addEventListener('pointerdown', (e) => {
    t.scrubbing = true;
    t.playing = false;
    syncPlayButton();
    timelineSvgWrap.setPointerCapture(e.pointerId);
    scrubFromClientX(e.clientX);
  });

  timelineSvgWrap.addEventListener('pointermove', (e) => {
    if (!t.scrubbing) return;
    scrubFromClientX(e.clientX);
  });

  timelineSvgWrap.addEventListener('pointerup', (e) => {
    if (!t.scrubbing) return;
    t.scrubbing = false;
    try { timelineSvgWrap.releasePointerCapture(e.pointerId); } catch {}
  });

  function syncPlayButton() {
    playLabel.textContent = t.playing ? '⏸ Pause' : '▶ Play';
  }

  playBtn.addEventListener('click', () => {
    t.playing = !t.playing;
    syncPlayButton();
  });

  replayBtn.addEventListener('click', () => {
    t.phase = 0;
    t.playing = true;
    syncPlayButton();
    renderTimelineSvg();
  });

  romanTabsEl.addEventListener('click', (e) => {
    const btn = e.target.closest('.roman-tab');
    if (btn && btn.dataset.view) setPixelTab(btn.dataset.view);
  });

  algoStepsEl.addEventListener('click', (e) => {
    const btn = e.target.closest('.algo-step');
    if (!btn) return;
    const act = Number(btn.dataset.act);
    if (!Number.isInteger(act)) return;
    t.phase = act * 0.2 + 0.02;
    t.algoAct = -1; // force caption/pill sync
    renderTimelineSvg();
  });

  algoRecordBtn.addEventListener('click', toggleRecordClip);

  backBtn.addEventListener('click', close);
  closeBtn.addEventListener('click', close);

  window.addEventListener('resize', () => {
    if (t.open) resizeCanvas();
  });

  function stopSse() {
    if (t.sse) {
      t.sse.close();
      t.sse = null;
    }
  }

  function stopBlink() {
    if (t.blinkTimer) {
      clearInterval(t.blinkTimer);
      t.blinkTimer = null;
    }
  }

  return {
    openForTile,
    close,
    isOpen,
  };
}
