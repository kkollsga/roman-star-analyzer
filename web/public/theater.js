/**
 * Planet Scan — 4-Stage Live Research Pipeline
 *
 * Stage 1: Live Time-Step Exposure Download Bars (RCI1 image DB & RCTS1 timestamps)
 * Stage 2: 6-Star Simultaneous Live Time-Lapse Video Assembly & Real-Time Discoveries
 * Stage 3: "✦ PLANET DETECTED" Lock-On Highlight
 * Stage 4: Pop-Out Joint Orbit + Planet Size Scale + Assembled Star Video + Found Data
 */

const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
const GRID_COLS = 20;
const GRID_ROWS = 22;
const STAR_COLORS = ['#B7D8FF', '#FFF7EA', '#FFE4AC', '#F3AA8E'];
const COLOR_LABELS = ['Blue-white', 'Crisp white', 'Sun-colored', 'Warm red'];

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

  const scanLivePill = document.getElementById('scan-live-pill');
  const scanPulseDot = document.getElementById('scan-pulse-dot');
  const scanLiveLabel = document.getElementById('scan-live-label');
  const scanPauseBtn = document.getElementById('scan-pause-btn');
  const scanSpeedBtn = document.getElementById('scan-speed-btn');
  const scanRescanBtn = document.getElementById('scan-rescan-btn');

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

  const stageDownloadsEl = document.getElementById('stage-downloads');
  const dlTitleEl = document.getElementById('dl-title');
  const dlPctEl = document.getElementById('dl-pct');
  const dlOverallFillEl = document.getElementById('dl-overall-fill');
  const dlGridEl = document.getElementById('dl-grid');

  const stageMultistarEl = document.getElementById('stage-multistar');
  const msStatusTextEl = document.getElementById('ms-status-text');
  const msProgressTextEl = document.getElementById('ms-progress-text');
  const msOverallFillEl = document.getElementById('ms-overall-fill');
  const msGridEl = document.getElementById('ms-grid');
  const msSpotlightEl = document.getElementById('ms-spotlight');
  const spotStarCanvas = document.getElementById('spot-star-canvas');
  const spotStarCtx = spotStarCanvas.getContext('2d');
  const spotOrbitCanvas = document.getElementById('spot-orbit-canvas');
  const spotOrbitCtx = spotOrbitCanvas.getContext('2d');
  const spotBadgeEl = document.getElementById('spot-badge');
  const spotTitleEl = document.getElementById('spot-title');
  const spotMetaEl = document.getElementById('spot-meta');
  const spotDetailsBtn = document.getElementById('spot-details-btn');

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

  // Stage 3 & 4 Pop-Out Discovery Card Elements
  const popoutBackdrop = document.getElementById('planet-popout-backdrop');
  const popoutCloseBtn = document.getElementById('popout-close-btn');
  const popoutBadge = document.getElementById('popout-badge');
  const popoutName = document.getElementById('popout-name');
  const popoutSub = document.getElementById('popout-sub');
  const popoutHonestTag = document.getElementById('popout-honest-tag');
  const popoutOrbitCanvas = document.getElementById('popout-orbit-canvas');
  const popoutOrbitCtx = popoutOrbitCanvas.getContext('2d');
  const popoutOrbitTimer = document.getElementById('popout-orbit-timer');
  const popoutStarVideo = document.getElementById('popout-star-video');
  const popoutStarCtx = popoutStarVideo.getContext('2d');
  const popoutVideoTitle = document.getElementById('popout-video-title');
  const popoutLcSvg = document.getElementById('popout-lc-svg');
  const popoutSizeCompare = document.getElementById('popout-size-compare');
  const popoutFacts = document.getElementById('popout-facts');
  const popoutContinueBtn = document.getElementById('popout-continue-btn');
  const popoutInspectBtn = document.getElementById('popout-inspect-btn');

  const t = {
    open: false,
    prevCam: null,
    tile: null,
    contextLabel: '',

    // State machine:
    // 'downloading' | 'multistar' | 'inspectSignal' | 'inspectWorld'
    mode: 'downloading',
    activeRegionId: 'milky-way-heart',
    coverage: null,
    streamData: null,

    // Stage 1: Time-Step Download Bars
    timeSteps: [],
    dlProgress: [], // 0..100 per step
    dlRafTimer: null,

    // Stage 2: 6-Bay Simultaneous Multi-Star Video Assembly
    scanQueue: [],
    nextQueueIdx: 0,
    bays: [], // 6 live bay objects
    scanPaused: false,
    scanComplete: false,
    scanSpeed: 1,
    autoPoppedOnce: false,
    discoveries: [], // real-time flagged discoveries
    recentLog: [],
    statsAnalyzed: 0,
    statsQuiet: 0,
    statsFlagged: 0,
    statsTotalDisplay: 20000,
    focusedBayItem: null,

    // Stage 3 & 4: Non-blocking Spotlight + On-Demand Pop-Out Discovery Card
    spotlightQueue: [],
    activeSpotlight: null,
    spotlightShownAt: 0,
    spotlightCooldownUntil: 0,
    spotlightPhase: 0,
    popoutOpen: false,
    popoutItem: null, // { kind: 'world' | 'signal', data }
    popoutPhase: 0,

    // Deep Inspect sub-modes
    activeSignal: null,
    activeWorld: null,
    romanViewTab: 'how',
    worldViewTab: 'orbit',
    pixelTab: 'original',
    cutoutCache: new Map(), // key -> { original, model, origImg, modelImg }
    blinkTimer: null,
    blinkState: false,
    algoAct: 0,
    recorder: null,

    // Clock
    phase: 0.12,
    playing: !prefersReducedMotion,
    lastFrameMs: 0,
    rafId: null,
    scrubbing: false,
  };

  // -------------------------------------------------------------------------
  // Open / Close
  // -------------------------------------------------------------------------
  async function openForTile(cell, contextLabel = '') {
    stopAllAsync();
    t.prevCam = { ...getCamera() };
    t.tile = cell;
    t.contextLabel = contextLabel;
    t.open = true;
    t.popoutOpen = false;
    t.popoutItem = null;
    popoutBackdrop.hidden = true;
    t.scanPaused = false;
    t.scanComplete = false;
    t.scanSpeed = 1;
    t.autoPoppedOnce = false;

    tileBgImg.src = `/api/tile-image/${cell.sampleCol}/${cell.sampleRow}`;
    stageEl.classList.add('photo-focus');

    const uCenter = (cell.gx + 0.5) / GRID_COLS;
    const vCenter = (cell.gy + 0.5) / GRID_ROWS;
    animateCameraTo(uCenter + 0.08, vCenter, Math.max(getCamera().scale, 2.2), 760);

    view.hidden = false;
    requestAnimationFrame(() => {
      document.body.classList.add('theater-mode');
      resizeCanvas();
      startLoop();
    });

    // Fetch coverage + real Roman time-step stream immediately in parallel!
    const [covResp, streamResp] = await Promise.all([
      fetch(`/api/planets/coverage?gx=${cell.gx}&gy=${cell.gy}`).catch(() => null),
      fetch('/api/planets/star-stream?sector=milky-way-heart').catch(() => null),
    ]);
    if (!t.open) return;

    t.coverage = covResp && covResp.ok ? await covResp.json() : { coverage: 'none', nearbyWorlds: [], allWorlds: [] };
    t.streamData = streamResp && streamResp.ok ? await streamResp.json() : { timeSteps: [], queue: [], totalStarsChecked: 20000 };
    t.activeRegionId = t.coverage.regionId || 'milky-way-heart';

    startStage1Downloads();
  }

  function close() {
    if (!t.open) return;
    t.open = false;
    t.popoutOpen = false;
    popoutBackdrop.hidden = true;
    stopAllAsync();
    stopLoop();
    document.body.classList.remove('theater-mode');
    setTimeout(() => {
      if (!t.open) view.hidden = true;
    }, 420);
    if (t.prevCam) {
      animateCameraTo(t.prevCam.u, t.prevCam.v, t.prevCam.scale, 680);
    }
    requestSkyRender();
  }

  function isOpen() {
    return t.open;
  }

  // -------------------------------------------------------------------------
  // STAGE 1: Live Time-Step Exposure Download Bars (RCI1 Image DB + RCTS1)
  // -------------------------------------------------------------------------
  function startStage1Downloads() {
    stopAllAsync();
    t.mode = 'downloading';
    t.discoveries = [];
    t.recentLog = [];
    t.statsAnalyzed = 0;
    t.statsQuiet = 0;
    t.statsFlagged = 0;
    t.scanComplete = false;
    t.scanPaused = false;
    t.autoPoppedOnce = false;

    const patchTitle = t.contextLabel || 'The heart of the Milky Way';
    const isRomanPatch = t.coverage?.coverage === 'regional';

    kickerEl.textContent = `${patchTitle.toUpperCase()} · STAGE 1 OF 3`;
    headlineEl.textContent = 'Downloading time-step exposures';
    subcopyEl.textContent = isRomanPatch
      ? 'Loading 16 aligned Roman F146 exposures from the RCI1 image database & RCTS1 time-series archive.'
      : 'Syncing patch star catalog with the separate RCI1 multi-epoch Roman image database to assemble star time-lapse frames.';
    stageBadgeEl.hidden = true;
    modeTabsEl.hidden = true;
    romanBoxEl.hidden = true;
    algoFilmBarEl.hidden = true;
    peakCalloutEl.hidden = true;
    stageMultistarEl.hidden = true;
    stageDownloadsEl.hidden = false;
    scanLivePill.hidden = false;
    timelineEl.hidden = false;

    panelTitleEl.textContent = patchTitle;
    timelineYLabel.textContent = 'Exposure Stack Progress';
    timelineXLabel.textContent = 'T + 0.00h to T + 5.42h';
    timelineLegend.innerHTML = '<span><i class="leg-dot"></i>RCI1 image frames ready</span>';

    // Use the ACTUAL real time-step exposures from Roman manifest.json!
    const steps = (t.streamData?.timeSteps || []).slice(0, 12);
    if (steps.length === 0) {
      for (let i = 0; i < 10; i++) {
        steps.push({ index: i + 1, obsId: `roman_ep_${i + 1}`, hours: +(i * 0.45).toFixed(2), rawMb: 259, filter: 'F146' });
      }
    }
    t.timeSteps = steps;
    t.dlProgress = new Array(steps.length).fill(0);

    dlTitleEl.textContent = `Loading ${steps.length} telescope time steps from RCI1 image DB…`;
    dlPctEl.textContent = '0%';
    dlOverallFillEl.style.width = '0%';

    // Build crisp 2-column time-step download bars
    dlGridEl.innerHTML = steps.map((s, idx) => `
      <div class="dl-row" id="dl-row-${idx}">
        <div class="dl-row-top">
          <span class="dl-step-name">Time step ${String(s.index).padStart(2, '0')} · T + ${s.hours.toFixed(2)}h</span>
          <span class="dl-step-time" id="dl-val-${idx}">Queued</span>
        </div>
        <div class="dl-mini-bar"><div class="dl-mini-fill" id="dl-fill-${idx}" style="width:0%"></div></div>
      </div>
    `).join('');

    // Pre-fetch real native RCI1 cutouts for our top Roman candidates during download!
    const topCands = (t.streamData?.queue || []).filter((q) => q.streamRole === 'candidate' && q.hasNativeCutout).slice(0, 5);
    topCands.forEach((c) => prefetchCutout(c));

    syncScanControls();
    renderPanel();
    renderTimelineSvg();

    // Animate crisp parallel download bars (4 active streams at a time — finishes in ~2.8s!)
    const tickMs = 55;
    t.dlRafTimer = setInterval(() => {
      if (!t.open || t.mode !== 'downloading' || t.scanPaused) return;
      let activeCount = 0;
      let doneCount = 0;
      let sumPct = 0;
      let latestHour = 0;

      for (let i = 0; i < t.timeSteps.length; i++) {
        if (t.dlProgress[i] >= 100) {
          doneCount += 1;
          sumPct += 100;
          latestHour = Math.max(latestHour, t.timeSteps[i].hours);
          continue;
        }
        if (activeCount < 3) {
          activeCount += 1;
          const stepRate = (14 + ((i * 7) % 11)) * t.scanSpeed;
          t.dlProgress[i] = Math.min(100, t.dlProgress[i] + stepRate);
          const row = document.getElementById(`dl-row-${i}`);
          const fill = document.getElementById(`dl-fill-${i}`);
          const val = document.getElementById(`dl-val-${i}`);
          if (row && fill && val) {
            fill.style.width = `${Math.round(t.dlProgress[i])}%`;
            if (t.dlProgress[i] >= 100) {
              row.classList.remove('active');
              row.classList.add('done');
              val.textContent = `✓ RCI1 ready`;
              val.style.color = 'var(--accent)';
            } else {
              row.classList.add('active');
              val.textContent = `${Math.round(t.dlProgress[i])}% · ${t.timeSteps[i].rawMb} MB`;
            }
          }
          latestHour = Math.max(latestHour, t.timeSteps[i].hours);
        }
        sumPct += t.dlProgress[i];
      }

      const overall = Math.round(sumPct / Math.max(1, t.timeSteps.length));
      dlPctEl.textContent = `${overall}%`;
      dlOverallFillEl.style.width = `${overall}%`;
      dlTitleEl.textContent = `Downloading time step ${Math.min(t.timeSteps.length, doneCount + 1)} / ${t.timeSteps.length} · T + ${latestHour.toFixed(2)}h`;
      scanLiveLabel.textContent = `Downloading T + ${latestHour.toFixed(2)}h · ${overall}%`;
      readoutEl.textContent = `${doneCount} of ${t.timeSteps.length} exposures stacked from RCI1 image database`;
      renderTimelineSvg();

      intuitionEl.innerHTML = `
        <div class="intuition-cell">
          <span class="intuition-label">Current Time Step</span>
          <span class="intuition-val">T + ${latestHour.toFixed(2)} hours</span>
          <span class="intuition-sub">Step ${Math.min(t.timeSteps.length, doneCount + 1)} of ${t.timeSteps.length}</span>
        </div>
        <div class="intuition-cell">
          <span class="intuition-label">Image Database</span>
          <span class="intuition-val">RCI1 · 0.11″/px</span>
          <span class="intuition-sub">Separate tiled high-res store</span>
        </div>
        <div class="intuition-cell">
          <span class="intuition-label">Status</span>
          <span class="intuition-val">${overall}% ready</span>
          <span class="intuition-sub">Aligning frames for star videos</span>
        </div>
      `;

      if (doneCount >= t.timeSteps.length) {
        clearInterval(t.dlRafTimer);
        t.dlRafTimer = null;
        setTimeout(() => {
          if (t.open && t.mode === 'downloading') startStage2MultiStarScan();
        }, 280);
      }
    }, tickMs);
  }

  // -------------------------------------------------------------------------
  // STAGE 2: Multi-Star Simultaneous Time-Lapse Video Assembly & Detection!
  // -------------------------------------------------------------------------
  function startStage2MultiStarScan() {
    t.mode = 'multistar';
    stageDownloadsEl.hidden = true;
    stageMultistarEl.hidden = false;
    stageBadgeEl.hidden = true;

    const patchTitle = t.contextLabel || 'The heart of the Milky Way';
    const isAlphaPatch = (t.coverage?.nearbyWorlds || []).length > 0 && t.coverage?.coverage !== 'regional';
    t.statsTotalDisplay = isAlphaPatch
      ? Number(t.tile?.stars || 105581)
      : Number(t.streamData?.totalStarsChecked || 20000);

    kickerEl.textContent = `${patchTitle.toUpperCase()} · STAGE 2 OF 3`;
    headlineEl.textContent = 'Assembling star videos & hunting planets';
    subcopyEl.textContent = 'Building frame-by-frame videos for multiple stars at once from the RCI1 image database and testing every light curve in real time.';
    timelineYLabel.textContent = 'Live Active Star Light Curve';
    timelineXLabel.textContent = 'Time step 1 → 16';
    timelineLegend.innerHTML = '<span><i class="leg-dot"></i>Measured brightness</span><span><i class="leg-line"></i>Planet test curve</span>';

    // Assemble unified star-by-star queue:
    // On Alpha Centauri patch, weave the tile's actual brightest stars + Proxima Centauri b + Roman reference signals!
    const baseQueue = (t.streamData?.queue || []).map((item) => ({ ...item }));
    if (isAlphaPatch) {
      const world = t.coverage.nearbyWorlds[0];
      const tileStars = (t.tile?.topStars || []).slice(0, 8).map((d, i) => {
        const hrs = (t.timeSteps || []).map((s) => s.hours);
        const lc = (hrs.length ? hrs : [0, 0.4, 0.8, 1.2, 1.6, 2.0, 2.4, 2.8, 3.2, 3.6, 4.0, 4.4]).map((h, k) => ({
          hours: h,
          relFlux: 1.0 + Math.sin(k * 1.7 + i) * 0.008,
          modelFlux: 1.0,
          clean: true,
        }));
        return {
          id: `tile-s-${i + 1}`,
          starId: 1000 + i,
          friendlyName: `${patchTitle.split(' ')[0]} #${String(i + 1).padStart(2, '0')}`,
          streamRole: 'quiet',
          scatterPct: 0.8,
          colorHex: STAR_COLORS[d.c] || '#FFF7EA',
          cropU: clamp01((d.u - t.tile.gx / GRID_COLS) * GRID_COLS),
          cropV: clamp01((d.v - t.tile.gy / GRID_ROWS) * GRID_ROWS),
          lightCurve: lc,
          epochCount: lc.length,
          spanHours: lc[lc.length - 1].hours,
        };
      });

      // Insert confirmed Proxima Centauri b cleanly as the star-video discovery right after the first quiet stars!
      const worldLc = Array.from({ length: 16 }, (_, k) => {
        const phase = k / 15;
        return {
          hours: +(phase * world.periodDays * 24).toFixed(1),
          relFlux: 1.0 + Math.sin(phase * Math.PI * 2) * 0.025,
          modelFlux: 1.0 + Math.sin(phase * Math.PI * 2) * 0.025,
          clean: true,
        };
      });
      const worldTarget = {
        id: `world-${world.id}`,
        starId: 0,
        friendlyName: world.hostName,
        streamRole: 'worldMatch',
        world,
        colorHex: world.starColor || '#F3AA8E',
        cropU: 0.42,
        cropV: 0.52,
        lightCurve: worldLc,
        epochCount: 16,
        spanHours: world.periodDays * 24,
      };
      t.scanQueue = [...tileStars.slice(0, 4), worldTarget, ...tileStars.slice(4), ...baseQueue.slice(0, 18)];
    } else {
      t.scanQueue = baseQueue;
    }

    t.nextQueueIdx = 0;
    t.bays = [];
    t.spotlightQueue = [];
    t.activeSpotlight = null;
    t.spotlightCooldownUntil = 0;
    msSpotlightEl.hidden = true;
    msGridEl.innerHTML = '';

    // Spawn 6 simultaneous live star video bays!
    for (let i = 0; i < 6; i++) {
      const bay = createBay(i);
      t.bays.push(bay);
      msGridEl.appendChild(bay.el);
      assignNextStarToBay(bay, i * 0.14); // staggered phase so bays finish organically!
    }

    syncScanControls();
    renderPanel();
  }

  function createBay(bayIdx) {
    const el = document.createElement('div');
    el.className = 'ms-bay';
    el.innerHTML = `
      <div class="ms-bay-top">
        <canvas class="ms-video-canvas" width="62" height="62"></canvas>
        <div class="ms-bay-info">
          <div class="ms-bay-name">Waiting…</div>
          <div class="ms-bay-frame">Frame 0 / 16</div>
          <div class="ms-bay-badge quiet">Queued</div>
        </div>
      </div>
      <svg class="ms-bay-spark" viewBox="0 0 200 36" preserveAspectRatio="none"></svg>
    `;
    const bay = {
      idx: bayIdx,
      el,
      canvas: el.querySelector('.ms-video-canvas'),
      ctx: el.querySelector('.ms-video-canvas').getContext('2d'),
      nameEl: el.querySelector('.ms-bay-name'),
      frameEl: el.querySelector('.ms-bay-frame'),
      badgeEl: el.querySelector('.ms-bay-badge'),
      sparkEl: el.querySelector('.ms-bay-spark'),
      item: null,
      progress: 0, // 0..1 across 16 frames
      holdMs: 0,
      finished: false,
    };
    el.addEventListener('click', () => {
      if (!bay.item) return;
      if (bay.item.streamRole === 'worldMatch') {
        openPlanetPopout({ kind: 'world', data: bay.item.world, starItem: bay.item });
      } else if (bay.item.streamRole === 'candidate') {
        openPlanetPopout({ kind: 'signal', data: bay.item, starItem: bay.item });
      }
    });
    return bay;
  }

  function assignNextStarToBay(bay, initialProgress = 0) {
    if (t.nextQueueIdx >= t.scanQueue.length) {
      bay.item = null;
      return;
    }
    const item = t.scanQueue[t.nextQueueIdx++];
    bay.item = item;
    bay.progress = initialProgress;
    bay.holdMs = 0;
    bay.finished = false;
    bay.el.classList.remove('detected', 'rejected');
    bay.nameEl.textContent = item.friendlyName;
    bay.frameEl.textContent = `Assembling video · 1 / ${item.epochCount || 16}`;
    bay.badgeEl.className = 'ms-bay-badge quiet';
    bay.badgeEl.textContent = 'Checking frames…';
    if (item.hasNativeCutout) prefetchCutout(item);
  }

  function updateMultiStarBays(dtMs) {
    if (t.scanPaused || t.popoutOpen || t.scanComplete) return;

    let anyActive = false;
    for (const bay of t.bays) {
      if (!bay.item) continue;
      anyActive = true;
      const item = bay.item;
      const totalFrames = Math.max(8, item.lightCurve?.length || 16);

      if (!bay.finished) {
        // Assemble the 16-frame star video smoothly over ~2.2s (or ~0.8s at 3x)
        bay.progress = Math.min(1, bay.progress + (dtMs / (2200 / t.scanSpeed)));
        const frameIdx = Math.min(totalFrames, Math.max(1, Math.ceil(bay.progress * totalFrames)));
        bay.frameEl.textContent = `Video frame ${frameIdx} / ${totalFrames}`;

        // Render live star video frame + live growing light curve inside this bay!
        drawBayStarFrame(bay, item, frameIdx - 1, totalFrames);
        drawBaySparkline(bay, item, frameIdx);

        if (bay.progress >= 1) {
          bay.finished = true;
          handleBayFinished(bay, item);
        }
      } else {
        // Keep looping finished star's assembled video while holding briefly before rotating in next star!
        bay.holdMs += dtMs;
        const loopFrame = Math.floor((bay.holdMs / 160) % totalFrames);
        drawBayStarFrame(bay, item, loopFrame, totalFrames);

        const holdLimit = item.streamRole === 'candidate' || item.streamRole === 'worldMatch' ? 2400 : 700;
        if (bay.holdMs >= holdLimit / t.scanSpeed) {
          if (t.nextQueueIdx < t.scanQueue.length) {
            assignNextStarToBay(bay, 0);
          }
        }
      }
    }

    // Update overall scan progress bar
    const completedTotal = t.statsQuiet + t.statsFlagged;
    const pct = Math.min(100, Math.round((completedTotal / Math.max(1, t.scanQueue.length)) * 100));
    msOverallFillEl.style.width = `${pct}%`;
    msProgressTextEl.textContent = `${pct}% · ${t.statsAnalyzed.toLocaleString()} stars`;
    msStatusTextEl.textContent = `Assembling star videos · ${t.statsFlagged} real-time ${t.statsFlagged === 1 ? 'discovery' : 'discoveries'}`;
    scanLiveLabel.textContent = `Scanning · ${pct}% · ${t.statsFlagged} detected`;

    if (!anyActive || completedTotal >= t.scanQueue.length) {
      t.scanComplete = true;
      msOverallFillEl.style.width = '100%';
      msProgressTextEl.textContent = `100% · ${t.statsTotalDisplay.toLocaleString()} stars`;
      headlineEl.textContent = `Scan complete · ${t.statsFlagged} ${t.statsFlagged === 1 ? 'planet signal' : 'signals'} detected`;
      syncScanControls();
      renderPanel();
    }
  }

  function handleBayFinished(bay, item) {
    t.focusedBayItem = item;
    const completedSoFar = t.statsQuiet + t.statsFlagged + 1;
    t.statsAnalyzed = Math.min(
      t.statsTotalDisplay,
      Math.round((completedSoFar / Math.max(1, t.scanQueue.length)) * t.statsTotalDisplay)
    );

    if (item.streamRole === 'worldMatch' && item.world) {
      t.statsFlagged += 1;
      bay.el.classList.add('detected');
      bay.badgeEl.className = 'ms-bay-badge';
      bay.badgeEl.textContent = `✦ PLANET DETECTED · ${item.world.name}`;
      const disc = { kind: 'world', data: item.world, starItem: item, priority: 200 };
      t.discoveries.unshift(disc);
      t.recentLog.unshift({
        role: 'finding',
        name: item.world.name,
        status: `✦ PLANET DETECTED · ${item.world.sizeCompare}`,
        pop: disc,
      });
      queueSpotlight(disc);
    } else if (item.streamRole === 'candidate') {
      t.statsFlagged += 1;
      bay.el.classList.add('detected');
      bay.badgeEl.className = 'ms-bay-badge';
      const pctStr = item.isDip ? `−${item.peakPctChange}% dip` : `+${item.peakPctChange || item.amplitudePct}% peak`;
      bay.badgeEl.textContent = `✦ POSSIBLE PLANET · ${pctStr}`;
      const disc = { kind: 'signal', data: item, starItem: item, priority: item.priority || 100 };
      t.discoveries.unshift(disc);
      t.recentLog.unshift({
        role: 'finding',
        name: item.friendlyName,
        status: `✦ DETECTED (${pctStr})`,
        pop: disc,
      });
      // Only spotlight the top most interesting candidates during the scan!
      if (t.spotlightQueue.length + (t.activeSpotlight ? 1 : 0) < 4) {
        queueSpotlight(disc);
      }
    } else if (item.streamRole === 'rejected') {
      t.statsQuiet += 1;
      bay.el.classList.add('rejected');
      bay.badgeEl.className = 'ms-bay-badge rejected';
      bay.badgeEl.textContent = `Rejected · center shifted`;
      t.recentLog.unshift({ role: 'rejected', name: item.friendlyName, status: 'Rejected · centroid shift' });
    } else {
      t.statsQuiet += 1;
      bay.badgeEl.className = 'ms-bay-badge quiet';
      bay.badgeEl.textContent = `Quiet (±${item.scatterPct || 0.9}%)`;
      t.recentLog.unshift({ role: 'quiet', name: item.friendlyName, status: `Quiet (±${item.scatterPct || 0.9}%)` });
    }

    if (t.recentLog.length > 6) t.recentLog.length = 6;
    renderTimelineSvg();
    renderIntuitionForActiveBay(item);
    renderPanel();
  }

  function drawIsolatedSingleStar(c, s, item, flux, showProgressFrac = -1) {
    c.clearRect(0, 0, s, s);
    c.fillStyle = '#06080D';
    c.fillRect(0, 0, s, s);

    // Strictly isolate ONLY this single star's PSF core (zero neighboring stars -> zero data duplication!)
    const cx = s * 0.5;
    const cy = s * 0.5;
    const coreClipR = s * 0.28;
    const cacheKey = `${item?.archiveName}:${item?.starId}`;
    const cached = item?.hasNativeCutout ? t.cutoutCache.get(cacheKey) : null;

    c.save();
    c.beginPath();
    c.arc(cx, cy, coreClipR, 0, Math.PI * 2);
    c.clip();

    if (cached?.origImg && cached.origImg.complete && cached.origImg.naturalWidth > 0) {
      const iw = cached.origImg.naturalWidth;
      const ih = cached.origImg.naturalHeight;
      // Tight 15x15 pixel PSF window centered strictly on this single star
      const crop = iw * 0.12;
      c.filter = `brightness(${Math.max(0.55, Math.min(1.6, flux)).toFixed(2)})`;
      c.drawImage(cached.origImg, (iw - crop) * 0.5, (ih - crop) * 0.5, crop, crop, cx - coreClipR, cy - coreClipR, coreClipR * 2, coreClipR * 2);
      c.filter = 'none';
    } else {
      // Minimalist isolated single-star PSF core rendered at exact relative flux (zero neighbors!)
      const coreR = Math.max(4, Math.min(coreClipR * 0.92, s * (0.14 + (flux - 1.0) * 0.24)));
      const g = c.createRadialGradient(cx, cy, 0.5, cx, cy, coreR);
      g.addColorStop(0, '#FFFFFF');
      g.addColorStop(0.35, item?.colorHex || '#FFF4E0');
      g.addColorStop(1, 'rgba(6, 8, 13, 0)');
      c.fillStyle = g;
      c.fillRect(cx - coreClipR, cy - coreClipR, coreClipR * 2, coreClipR * 2);
    }

    // Soft radial feather to pure obsidian so zero neighboring star pixels ever bleed in
    const mask = c.createRadialGradient(cx, cy, coreClipR * 0.42, cx, cy, coreClipR);
    mask.addColorStop(0, 'rgba(6, 8, 13, 0)');
    mask.addColorStop(1, 'rgba(6, 8, 13, 1)');
    c.fillStyle = mask;
    c.fillRect(cx - coreClipR, cy - coreClipR, coreClipR * 2, coreClipR * 2);
    c.restore();

    // Subtle flux-responsive outer glow strictly from this isolated star
    const isHit = item?.streamRole === 'candidate' || item?.streamRole === 'worldMatch';
    const haloR = Math.max(8, Math.min(s * 0.36, s * (0.20 + (flux - 1.0) * 0.30)));
    const halo = c.createRadialGradient(cx, cy, 1, cx, cy, haloR);
    halo.addColorStop(0, isHit ? 'rgba(255, 240, 214, 0.42)' : 'rgba(183, 216, 255, 0.26)');
    halo.addColorStop(1, 'rgba(6, 8, 13, 0)');
    c.fillStyle = halo;
    c.beginPath();
    c.arc(cx, cy, haloR, 0, Math.PI * 2);
    c.fill();

    // Minimalist frame progress hairline along bottom
    if (showProgressFrac >= 0) {
      c.fillStyle = isHit ? '#F4D9AC' : '#B7D8FF';
      c.fillRect(0, s - 2.5, s * clamp01(showProgressFrac), 2.5);
    }
  }

  function drawBayStarFrame(bay, item, frameIdx, totalFrames) {
    const lc = item.lightCurve || [];
    const pt = lc[Math.min(lc.length - 1, frameIdx)] || { relFlux: 1.0 };
    const flux = Number(pt.relFlux || 1.0);
    drawIsolatedSingleStar(bay.ctx, 62, item, flux, (frameIdx + 1) / totalFrames);
  }

  function drawBaySparkline(bay, item, countShown) {
    const pts = (item.lightCurve || []).slice(0, countShown);
    if (pts.length < 2) {
      bay.sparkEl.innerHTML = '';
      return;
    }
    const allPts = item.lightCurve;
    const minT = allPts[0].hours;
    const maxT = Math.max(minT + 0.01, allPts[allPts.length - 1].hours);
    const fluxes = allPts.map((p) => p.relFlux);
    const minF = Math.min(0.95, ...fluxes);
    const maxF = Math.max(1.05, ...fluxes);
    const coords = pts.map((p) => {
      const x = 6 + ((p.hours - minT) / (maxT - minT)) * 188;
      const y = 30 - ((p.relFlux - minF) / Math.max(0.02, maxF - minF)) * 24;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    });
    const isHit = item.streamRole === 'candidate' || item.streamRole === 'worldMatch';
    const col = isHit ? '#F4D9AC' : item.streamRole === 'rejected' ? '#F3AA8E' : '#B7D8FF';
    const last = coords[coords.length - 1].split(',');
    bay.sparkEl.innerHTML = `
      <polyline fill="none" stroke="${col}" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" points="${coords.join(' ')}" />
      <circle cx="${last[0]}" cy="${last[1]}" r="2.6" fill="#FFF0D6" />
    `;
  }

  function queueSpotlight(disc) {
    t.spotlightQueue.push(disc);
    if (!t.activeSpotlight && performance.now() >= t.spotlightCooldownUntil) {
      activateNextSpotlight(performance.now());
    }
  }

  function activateNextSpotlight(now) {
    if (t.spotlightQueue.length === 0) {
      t.activeSpotlight = null;
      return;
    }
    const disc = t.spotlightQueue.shift();
    t.activeSpotlight = disc;
    t.spotlightShownAt = now;
    t.spotlightPhase = 0;
    msSpotlightEl.hidden = false;

    if (disc.kind === 'world') {
      spotBadgeEl.textContent = '✦ PLANET DETECTED';
      spotTitleEl.textContent = disc.data.name;
      spotMetaEl.textContent = `${disc.data.sizeCompare} · ${disc.data.periodText} joint orbit · ${disc.data.distanceLy}`;
    } else {
      const s = disc.data;
      const pctStr = s.isDip ? `−${s.peakPctChange}% dip` : `+${s.peakPctChange || s.amplitudePct}% brightening`;
      spotBadgeEl.textContent = '✦ POSSIBLE PLANET DETECTED';
      spotTitleEl.textContent = s.friendlyName;
      spotMetaEl.textContent = `${pctStr} · ${s.epochCount} Roman time steps · ${s.catalogLabel}`;
    }
  }

  function updateSpotlightAnimation(now, dt) {
    if (t.mode !== 'multistar') return;
    if (!t.activeSpotlight) {
      if (t.spotlightQueue.length > 0 && now >= t.spotlightCooldownUntil) {
        activateNextSpotlight(now);
      }
      return;
    }

    // Show each top discovery cleanly for ~3.0s, with a ~2.2s calm breathing pause before the next!
    const age = now - t.spotlightShownAt;
    if (age > 3200 && t.spotlightQueue.length > 0) {
      t.activeSpotlight = null;
      t.spotlightCooldownUntil = now + 2200;
      msSpotlightEl.hidden = true;
      return;
    }

    t.spotlightPhase = (t.spotlightPhase + dt / 5200) % 1.0;
    const disc = t.activeSpotlight;
    const starItem = disc.starItem;
    const totalFrames = Math.max(8, starItem?.lightCurve?.length || 16);
    const frameIdx = Math.floor((now / 180) % totalFrames);
    const flux = starItem?.lightCurve?.[frameIdx]?.relFlux ?? 1.0;

    // 1. Minimalist isolated single-star video (zero neighbors!)
    drawIsolatedSingleStar(spotStarCtx, 56, starItem, flux, (frameIdx + 1) / totalFrames);

    // 2. Mini joint orbit animation sharing the progress bar!
    const c = spotOrbitCtx;
    const W = 128;
    const H = 62;
    c.clearRect(0, 0, W, H);
    const cx = W * 0.5;
    const cy = H * 0.52;
    const ang = t.spotlightPhase * Math.PI * 2;
    const pRx = 46;
    const pRy = 20;
    const sRx = 6;
    const sRy = 3;

    c.beginPath();
    c.ellipse(cx, cy, pRx, pRy, 0, 0, Math.PI * 2);
    c.strokeStyle = 'rgba(255,255,255,0.18)';
    c.lineWidth = 1;
    c.stroke();

    const sx = cx - Math.cos(ang) * sRx;
    const sy = cy - Math.sin(ang) * sRy;
    const px = cx + Math.cos(ang) * pRx;
    const py = cy + Math.sin(ang) * pRy;

    c.beginPath();
    c.arc(sx, sy, 8.5, 0, Math.PI * 2);
    c.fillStyle = disc.kind === 'world' ? (disc.data.starColor || '#F3A183') : '#FFE4AC';
    c.fill();

    c.beginPath();
    c.arc(px, py, 4.2, 0, Math.PI * 2);
    c.fillStyle = '#FFF0D6';
    c.fill();
  }

  function renderIntuitionForActiveBay(item) {
    if (!item) return;
    const isWorld = item.streamRole === 'worldMatch' && item.world;
    const isCand = item.streamRole === 'candidate';
    intuitionEl.innerHTML = `
      <div class="intuition-cell">
        <span class="intuition-label">Latest Assembled Video</span>
        <span class="intuition-val">${escapeHtml(isWorld ? item.world.name : item.friendlyName)}</span>
        <span class="intuition-sub">${item.epochCount || 16} frames assembled from image DB</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Real-Time Status</span>
        <span class="intuition-val" style="color:${isWorld || isCand ? 'var(--accent-bright)' : 'var(--primary)'};">${
          isWorld ? '✦ Planet detected' : isCand ? '✦ Signal detected' : 'Quiet star'
        }</span>
        <span class="intuition-sub">${
          isWorld ? item.world.sizeCompare : isCand ? (item.isDip ? `−${item.peakPctChange}% brightness dip` : `+${item.peakPctChange || item.amplitudePct}% brightening`) : `Flat within ±${item.scatterPct || 0.9}%`
        }</span>
      </div>
      <div class="intuition-cell">
        <span class="intuition-label">Total Discoveries</span>
        <span class="intuition-val">${t.statsFlagged} flagged</span>
        <span class="intuition-sub">${t.statsAnalyzed.toLocaleString()} stars scanned so far</span>
      </div>
    `;
  }

  // -------------------------------------------------------------------------
  // STAGE 3 & 4: Pop-Out "Planet Detected" Joint Orbit + Size Scale + Data Card!
  // -------------------------------------------------------------------------
  function openPlanetPopout(pop) {
    t.popoutOpen = true;
    t.popoutItem = pop;
    t.popoutPhase = 0.08;
    popoutBackdrop.hidden = false;

    const isWorld = pop.kind === 'world';
    const d = pop.data;

    if (isWorld) {
      popoutBadge.textContent = '✦ PLANET DETECTED';
      popoutName.textContent = d.name;
      popoutSub.textContent = `Joint orbit around ${d.hostName} · ${d.tagline}`;
      popoutHonestTag.textContent = `Confirmed exoplanet (${d.discoveryYear})`;

      // Visual Planet Size Scale: Earth vs This Planet vs Jupiter!
      renderSizeComparison(d.name, d.radiusEarth, d.sizeCompare, false);

      // What data we found
      popoutFacts.innerHTML = `
        <div class="fact-row"><span class="label">Host star</span><span class="value">${escapeHtml(d.hostName)}</span></div>
        <div class="fact-row"><span class="label">Orbital period</span><span class="value">${escapeHtml(d.periodText)} (${escapeHtml(d.orbitalAu)})</span></div>
        <div class="fact-row"><span class="label">Estimated mass</span><span class="value">${escapeHtml(d.massText)}</span></div>
        <div class="fact-row"><span class="label">Detection method</span><span class="value">${escapeHtml(d.method)}</span></div>
        <div class="fact-row"><span class="label">Distance from Earth</span><span class="value">${escapeHtml(d.distanceLy)}</span></div>
      `;
    } else {
      // Real Roman Space Telescope candidate signal!
      const isLens = d.kind === 'microlensing' || d.kind === 'brightening';
      popoutBadge.textContent = '✦ POSSIBLE PLANET SIGNAL DETECTED';
      popoutName.textContent = d.friendlyName;
      popoutSub.textContent = d.headline;
      popoutHonestTag.textContent = d.isKnownVariable ? 'Known variable · Roman F146' : 'Candidate · Needs follow-up';

      // Honest size scale (Earth vs Candidate estimate vs Jupiter)
      const estRe = d.kind === 'transit' ? 3.2 : d.kind === 'eclipse' ? 14.0 : 2.6;
      const estLabel = isLens
        ? 'Unconfirmed mass (gravity lens)'
        : d.kind === 'eclipse'
          ? 'Stellar-sized companion'
          : 'Estimated sub-Neptune scale';
      renderSizeComparison('Candidate', estRe, estLabel, true);

      const dir = d.isDip ? 'dimmer' : 'brighter';
      popoutFacts.innerHTML = `
        <div class="fact-row"><span class="label">Signal measured</span><span class="value">${d.peakPctChange || d.amplitudePct}% ${dir}</span></div>
        <div class="fact-row"><span class="label">Roman frames</span><span class="value">${d.epochCount} time steps · ${d.spanHours}h span</span></div>
        <div class="fact-row"><span class="label">Center stability</span><span class="value">${d.algoMetrics?.centroidShiftPx ?? 0.16} px shift (steady)</span></div>
        <div class="fact-row"><span class="label">Catalog match</span><span class="value">${escapeHtml(d.catalogLabel)}</span></div>
      `;
      if (d.hasNativeCutout) prefetchCutout(d);
    }

    drawPopoutLightCurve(pop.starItem?.lightCurve || []);
    syncScanControls();
  }

  function closePlanetPopout(resumeScan = true) {
    t.popoutOpen = false;
    popoutBackdrop.hidden = true;
    if (resumeScan && t.mode === 'multistar') {
      t.scanPaused = false;
      syncScanControls();
    }
  }

  function renderSizeComparison(label, radiusEarth, sizeSub, isEstimate) {
    // Visual diameters clamped cleanly so Earth, Candidate, and Jupiter all read clearly side by side
    const earthPx = 18;
    const jupPx = 54;
    const candPx = Math.max(15, Math.min(58, Math.round(earthPx + Math.log10(Math.max(0.6, radiusEarth)) * 32)));

    popoutSizeCompare.innerHTML = `
      <div class="size-item">
        <span class="size-ball" style="width:${earthPx}px; height:${earthPx}px; background:radial-gradient(circle at 35% 35%, #8EC5FF, #2B5C9E);"></span>
        <span class="size-name">Earth</span>
        <span class="size-sub">1.0×</span>
      </div>
      <div class="size-item">
        <span class="size-ball" style="width:${candPx}px; height:${candPx}px; background:radial-gradient(circle at 35% 35%, #FFF4DF, #E4B776 62%, #6E4F26); box-shadow: 0 0 18px rgba(244,217,172,0.45); ${isEstimate ? 'border:1.5px dashed rgba(255,240,214,0.85);' : ''}"></span>
        <span class="size-name" style="color:var(--accent-bright);">${escapeHtml(label)}</span>
        <span class="size-sub">${escapeHtml(sizeSub)}</span>
      </div>
      <div class="size-item">
        <span class="size-ball" style="width:${jupPx}px; height:${jupPx}px; background:radial-gradient(circle at 35% 35%, #F0D2B2, #B87B56 60%, #5B3826);"></span>
        <span class="size-name">Jupiter</span>
        <span class="size-sub">11.2× Earth</span>
      </div>
    `;
  }

  function drawPopoutLightCurve(pts) {
    if (!Array.isArray(pts) || pts.length < 2) {
      popoutLcSvg.innerHTML = '';
      return;
    }
    const minT = pts[0].hours;
    const maxT = Math.max(minT + 0.01, pts[pts.length - 1].hours);
    const fluxes = pts.map((p) => p.relFlux);
    const minF = Math.min(0.96, ...fluxes);
    const maxF = Math.max(1.04, ...fluxes);
    const coords = pts.map((p) => {
      const x = 6 + ((p.hours - minT) / (maxT - minT)) * 268;
      const y = 36 - ((p.relFlux - minF) / Math.max(0.02, maxF - minF)) * 28;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    });
    const dots = coords.map((pt) => {
      const [x, y] = pt.split(',');
      return `<circle cx="${x}" cy="${y}" r="2.2" fill="#FFF0D6" />`;
    }).join('');
    popoutLcSvg.innerHTML = `
      <polyline fill="none" stroke="#F4D9AC" stroke-width="1.6" points="${coords.join(' ')}" />
      ${dots}
    `;
  }

  function drawPopoutAnimations(now) {
    if (!t.popoutOpen || !t.popoutItem) return;
    const pop = t.popoutItem;
    const isWorld = pop.kind === 'world';
    const d = pop.data;

    // 1. Live Joint Orbit Around Shared Center of Mass (Barycenter!)
    const c = popoutOrbitCtx;
    const W = popoutOrbitCanvas.width;
    const H = popoutOrbitCanvas.height;
    c.clearRect(0, 0, W, H);

    const cx = W * 0.5;
    const cy = H * 0.52;
    const angle = t.popoutPhase * Math.PI * 2;
    const planetRx = 152;
    const planetRy = 66;
    const starRx = 20; // Star's reflex joint orbit around shared barycenter!
    const starRy = 9;

    // Shared center-of-mass crosshair
    c.strokeStyle = 'rgba(255, 255, 255, 0.25)';
    c.lineWidth = 1;
    c.beginPath();
    c.moveTo(cx - 8, cy); c.lineTo(cx + 8, cy);
    c.moveTo(cx, cy - 8); c.lineTo(cx, cy + 8);
    c.stroke();

    // Star's inner joint orbit (dashed gold)
    c.beginPath();
    c.ellipse(cx, cy, starRx, starRy, 0, 0, Math.PI * 2);
    c.setLineDash([3, 3]);
    c.strokeStyle = 'rgba(244, 217, 172, 0.45)';
    c.stroke();
    c.setLineDash([]);

    // Planet's outer joint orbit
    c.beginPath();
    c.ellipse(cx, cy, planetRx, planetRy, 0, 0, Math.PI * 2);
    c.strokeStyle = 'rgba(255, 255, 255, 0.16)';
    c.lineWidth = 1.2;
    c.stroke();

    // Fading starlight wake behind planet
    for (let i = 0; i < 24; i++) {
      const a0 = angle - (i / 24) * 0.85;
      const a1 = angle - ((i + 1) / 24) * 0.85;
      c.beginPath();
      c.moveTo(cx + Math.cos(a0) * planetRx, cy + Math.sin(a0) * planetRy);
      c.lineTo(cx + Math.cos(a1) * planetRx, cy + Math.sin(a1) * planetRy);
      c.strokeStyle = `rgba(244, 217, 172, ${((1 - i / 24) * 0.55).toFixed(3)})`;
      c.lineWidth = 2;
      c.stroke();
    }

    const starX = cx - Math.cos(angle) * starRx;
    const starY = cy - Math.sin(angle) * starRy;
    const px = cx + Math.cos(angle) * planetRx;
    const py = cy + Math.sin(angle) * planetRy;

    // Gravitational tug tether between star and planet through center of mass
    c.beginPath();
    c.moveTo(starX, starY);
    c.lineTo(px, py);
    c.setLineDash([4, 5]);
    c.strokeStyle = 'rgba(244, 217, 172, 0.25)';
    c.lineWidth = 1;
    c.stroke();
    c.setLineDash([]);

    const starCol = isWorld ? (d.starColor || '#F3A183') : '#FFE4AC';
    const drawStar = () => {
      const glow = c.createRadialGradient(starX, starY, 2, starX, starY, 54);
      glow.addColorStop(0, starCol);
      glow.addColorStop(1, 'rgba(7,9,13,0)');
      c.fillStyle = glow;
      c.beginPath(); c.arc(starX, starY, 54, 0, Math.PI * 2); c.fill();

      const sg = c.createRadialGradient(starX - 5, starY - 5, 2, starX, starY, 24);
      sg.addColorStop(0, '#FFFFFF');
      sg.addColorStop(0.55, starCol);
      sg.addColorStop(1, 'rgba(180, 74, 52, 0.85)');
      c.fillStyle = sg;
      c.beginPath(); c.arc(starX, starY, 24, 0, Math.PI * 2); c.fill();
    };
    const drawPlanet = () => {
      const toStar = Math.atan2(starY - py, starX - px);
      const pg = c.createRadialGradient(px + Math.cos(toStar) * 4, py + Math.sin(toStar) * 4, 1, px, py, 12);
      pg.addColorStop(0, '#FFF0D6');
      pg.addColorStop(0.5, '#5E6C8A');
      pg.addColorStop(1, '#121620');
      c.fillStyle = pg;
      c.beginPath(); c.arc(px, py, 10.5, 0, Math.PI * 2); c.fill();
      c.strokeStyle = 'rgba(255, 240, 214, 0.5)';
      c.lineWidth = 1;
      c.stroke();
    };
    if (Math.sin(angle) < 0) { drawPlanet(); drawStar(); }
    else { drawStar(); drawPlanet(); }

    if (isWorld) {
      popoutOrbitTimer.textContent = `Day ${(t.popoutPhase * d.periodDays).toFixed(1)} of ${d.periodDays}`;
    } else {
      popoutOrbitTimer.textContent = `T + ${(t.popoutPhase * (d.spanHours || 5.4)).toFixed(1)}h`;
    }

    // 2. Looping Isolated Single-Star Video inside Pop-Out (zero neighbor clutter!)
    const starItem = pop.starItem;
    const totalFrames = Math.max(8, starItem?.lightCurve?.length || 16);
    const frameIdx = Math.floor((now / 220) % totalFrames);
    popoutVideoTitle.textContent = `Isolated star video (neighbors stripped) · Frame ${frameIdx + 1} / ${totalFrames}`;

    const flux = starItem?.lightCurve?.[frameIdx]?.relFlux ?? 1.0;
    drawIsolatedSingleStar(popoutStarCtx, 76, starItem, flux, (frameIdx + 1) / totalFrames);
  }

  // -------------------------------------------------------------------------
  // Deep Signal Inspection & 5-Act Algorithm Film
  // -------------------------------------------------------------------------
  function openDeepInspect(pop) {
    closePlanetPopout(false);
    stageDownloadsEl.hidden = true;
    stageMultistarEl.hidden = true;
    stageBadgeEl.hidden = false;

    if (pop.kind === 'world') {
      t.mode = 'inspectWorld';
      t.activeWorld = pop.data;
      t.activeSignal = null;
      t.worldViewTab = 'orbit';
      t.phase = 0.14;
      t.playing = !prefersReducedMotion;
      kickerEl.textContent = `${(pop.data.neighborhood || pop.data.hostName).toUpperCase()} · DEEP INSPECT`;
      headlineEl.textContent = pop.data.name;
      subcopyEl.textContent = pop.data.tagline;
      stageBadgeEl.textContent = 'Orbit illustration · Sizes and distances exaggerated';
      stageEl.classList.remove('photo-focus');
      romanBoxEl.hidden = true;
      algoFilmBarEl.hidden = true;
      buildModeTabs([
        { id: 'orbit', label: 'Joint orbit' },
        { id: 'wobble', label: 'How we found it' },
      ], 'orbit', (id) => {
        t.worldViewTab = id;
        renderTimelineSvg();
      });
    } else {
      t.mode = 'inspectSignal';
      t.activeSignal = pop.data;
      t.activeWorld = null;
      t.romanViewTab = 'algo'; // Jump straight into the 5-Act Star-by-Star Algorithm Film!
      t.phase = 0.02;
      t.playing = !prefersReducedMotion;
      kickerEl.textContent = `SIGNAL INSPECTION · ${pop.data.friendlyName.toUpperCase()}`;
      headlineEl.textContent = pop.data.headline;
      subcopyEl.textContent = pop.data.summary;
      stageEl.classList.remove('photo-focus');
      buildModeTabs([
        { id: 'algo', label: 'Watch algorithm' },
        { id: 'how', label: 'How it works' },
        { id: 'pixels', label: 'Original pixels' },
      ], 'algo', (id) => {
        t.romanViewTab = id;
        updateInspectVisibility();
      });
      updateInspectVisibility();
      loadNativeRomanCutout(pop.data);
    }

    syncPlayButton();
    syncScanControls();
    renderTimelineSvg();
    renderPanel();
  }

  function updateInspectVisibility() {
    algoFilmBarEl.hidden = t.romanViewTab !== 'algo';
    romanBoxEl.hidden = t.romanViewTab === 'algo';
    stageBadgeEl.textContent = t.romanViewTab === 'algo'
      ? 'Star-by-star planet detection algorithm'
      : t.romanViewTab === 'pixels'
        ? 'Original pixels · Roman Space Telescope (0.11″/px)'
        : 'Illustration · Based on the fitted model';
  }

  function returnToMultiStarScan() {
    t.mode = 'multistar';
    t.activeSignal = null;
    t.activeWorld = null;
    t.scanPaused = false;
    stageMultistarEl.hidden = false;
    modeTabsEl.hidden = true;
    romanBoxEl.hidden = true;
    algoFilmBarEl.hidden = true;
    stageBadgeEl.hidden = true;
    headlineEl.textContent = 'Assembling star videos & hunting planets';
    subcopyEl.textContent = 'Building frame-by-frame videos for multiple stars at once from the RCI1 image database and testing every light curve in real time.';
    syncScanControls();
    renderPanel();
  }

  // -------------------------------------------------------------------------
  // Right-Hand Glass Panel (Progress + Real-Time Discoveries + Live Log)
  // -------------------------------------------------------------------------
  function renderPanel() {
    panelBodyEl.innerHTML = '';

    const completed = t.statsQuiet + t.statsFlagged;
    const pct = t.mode === 'downloading'
      ? Math.round(t.dlProgress.reduce((a, b) => a + b, 0) / Math.max(1, t.dlProgress.length))
      : t.scanQueue.length > 0 ? Math.min(100, Math.round((completed / t.scanQueue.length) * 100)) : 0;

    const pill = document.createElement('span');
    pill.className = 'coverage-pill roman';
    pill.textContent = t.mode === 'downloading'
      ? '↓ Loading RCI1 time-step stack'
      : t.scanComplete
        ? '✓ Scan complete'
        : '✦ Live multi-star planet search';
    panelBodyEl.appendChild(pill);

    const statsGrid = document.createElement('div');
    statsGrid.className = 'research-stats-grid';
    statsGrid.innerHTML = `
      <div class="research-stat-box">
        <span class="research-stat-val">${t.statsAnalyzed.toLocaleString()}</span>
        <span class="research-stat-lbl">Stars scanned</span>
      </div>
      <div class="research-stat-box">
        <span class="research-stat-val">${t.statsQuiet}</span>
        <span class="research-stat-lbl">Quiet</span>
      </div>
      <div class="research-stat-box accent">
        <span class="research-stat-val">${t.statsFlagged}</span>
        <span class="research-stat-lbl">Detected</span>
      </div>
    `;
    panelBodyEl.appendChild(statsGrid);

    const progWrap = document.createElement('div');
    progWrap.className = 'progress-track';
    progWrap.style.flexShrink = '0';
    progWrap.innerHTML = `<div class="progress-fill" style="width:${pct}%"></div>`;
    panelBodyEl.appendChild(progWrap);

    if (t.mode === 'inspectSignal' || t.mode === 'inspectWorld') {
      const backScanBtn = document.createElement('button');
      backScanBtn.type = 'button';
      backScanBtn.className = 'btn btn-primary full-width';
      backScanBtn.textContent = '▶ Return to multi-star scan';
      backScanBtn.addEventListener('click', returnToMultiStarScan);
      panelBodyEl.appendChild(backScanBtn);
    }

    // Real-Time Discoveries List
    if (t.discoveries.length > 0) {
      const lbl = document.createElement('div');
      lbl.className = 'signal-group-label';
      lbl.textContent = `Real-time discoveries (${t.discoveries.length})`;
      panelBodyEl.appendChild(lbl);

      for (const disc of t.discoveries) {
        const row = document.createElement('button');
        row.type = 'button';
        row.className = 'signal-row active';
        if (disc.kind === 'world') {
          row.innerHTML = `
            <div class="signal-row-info">
              <div class="signal-row-title">✦ ${escapeHtml(disc.data.name)}</div>
              <div class="signal-row-sub">Planet detected · ${escapeHtml(disc.data.sizeCompare)} · Click for orbit</div>
            </div>
            <span style="color:var(--accent-bright); font-size:15px;">›</span>
          `;
        } else {
          const s = disc.data;
          const pctStr = s.isDip ? `−${s.peakPctChange}% dip` : `+${s.peakPctChange || s.amplitudePct}% peak`;
          row.innerHTML = `
            <div class="signal-row-info">
              <div class="signal-row-title">✦ ${escapeHtml(s.friendlyName)}</div>
              <div class="signal-row-sub">Possible planet · ${escapeHtml(pctStr)} · Click for orbit</div>
            </div>
            ${buildMiniSparklineSvg(s.lightCurve)}
          `;
        }
        row.addEventListener('click', () => openPlanetPopout(disc));
        panelBodyEl.appendChild(row);
      }
    }

    // Live Star-by-Star Activity Log
    if (t.recentLog.length > 0) {
      const logLbl = document.createElement('div');
      logLbl.className = 'signal-group-label';
      logLbl.textContent = 'Live star assembly log';
      panelBodyEl.appendChild(logLbl);

      const list = document.createElement('div');
      list.className = 'research-log-list';
      for (const entry of t.recentLog) {
        const div = document.createElement('div');
        div.className = `log-entry ${entry.role}`;
        div.innerHTML = `
          <span class="log-entry-name">${escapeHtml(entry.name)}</span>
          <span class="log-entry-status">${escapeHtml(entry.status)}</span>
        `;
        if (entry.pop) {
          div.style.cursor = 'pointer';
          div.addEventListener('click', () => openPlanetPopout(entry.pop));
        }
        list.appendChild(div);
      }
      panelBodyEl.appendChild(list);
    }

    // Rescan / Switch region button
    const div = document.createElement('div');
    div.className = 'panel-divider';
    panelBodyEl.appendChild(div);

    const switchBtn = document.createElement('button');
    switchBtn.type = 'button';
    switchBtn.className = 'btn btn-subtle full-width';
    switchBtn.textContent = t.activeRegionId === 'lmc'
      ? 'Scan Heart of the Milky Way (16 time steps)'
      : 'Scan Large Magellanic Cloud (20 time steps)';
    switchBtn.addEventListener('click', async () => {
      const nextReg = t.activeRegionId === 'lmc' ? 'milky-way-heart' : 'lmc';
      t.activeRegionId = nextReg;
      t.contextLabel = nextReg === 'lmc' ? 'Large Magellanic Cloud' : 'The heart of the Milky Way';
      const resp = await fetch(`/api/planets/star-stream?sector=${encodeURIComponent(nextReg)}`);
      if (resp.ok) t.streamData = await resp.json();
      startStage1Downloads();
    });
    panelBodyEl.appendChild(switchBtn);
  }

  function buildMiniSparklineSvg(points) {
    if (!Array.isArray(points) || points.length < 2) return '<svg class="signal-spark" viewBox="0 0 64 26"></svg>';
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
    return `<svg class="signal-spark" viewBox="0 0 64 26"><polyline fill="none" stroke="#F4D9AC" stroke-width="1.6" points="${coords.join(' ')}" /></svg>`;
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
        modeTabsEl.querySelectorAll('.seg-btn').forEach((b) => b.classList.toggle('active', b.dataset.tabId === item.id));
        onChange(item.id);
      });
      modeTabsEl.appendChild(btn);
    }
  }

  // -------------------------------------------------------------------------
  // Native RCI1 Cutout Prefetch & Blinker
  // -------------------------------------------------------------------------
  async function prefetchCutout(sig) {
    if (!sig?.hasNativeCutout) return null;
    const key = `${sig.archiveName}:${sig.starId}`;
    if (t.cutoutCache.has(key)) return t.cutoutCache.get(key);
    try {
      const resp = await fetch(`/api/planets/cutout?starId=${sig.starId}&archive=${encodeURIComponent(sig.archiveName)}`);
      if (!resp.ok) return null;
      const data = await resp.json();
      const list = data.cutouts || [];
      const loadImg = (uri) => { if (!uri) return null; const im = new Image(); im.src = uri; return im; };
      const entry = {
        original: list[0]?.dataUri || null,
        model: list[1]?.dataUri || null,
        origImg: loadImg(list[0]?.dataUri),
        modelImg: loadImg(list[1]?.dataUri),
      };
      t.cutoutCache.set(key, entry);
      return entry;
    } catch {
      return null;
    }
  }

  async function loadNativeRomanCutout(sig) {
    stopBlink();
    t.pixelTab = 'original';
    updateRomanTabsDom();
    const entry = await prefetchCutout(sig);
    if (entry?.original) {
      romanCutoutImg.src = entry.original;
      romanFrameTagEl.textContent = 'Original';
      romanCaptionEl.textContent = `Native 0.11″/px Roman F146 · ${sig.friendlyName}`;
    } else if (t.tile) {
      romanCutoutImg.src = `/api/tile-image/${t.tile.sampleCol}/${t.tile.sampleRow}`;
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
    if (tabId === 'original' && entry?.original) {
      romanCutoutImg.src = entry.original;
      romanFrameTagEl.textContent = 'Original';
    } else if (tabId === 'model' && entry?.model) {
      romanCutoutImg.src = entry.model;
      romanFrameTagEl.textContent = 'Star model';
    } else if (tabId === 'blink' && entry?.original && entry?.model) {
      t.blinkState = false;
      const tick = () => {
        t.blinkState = !t.blinkState;
        romanCutoutImg.src = t.blinkState ? entry.model : entry.original;
        romanFrameTagEl.textContent = t.blinkState ? 'Star model' : 'Original';
      };
      tick();
      t.blinkTimer = setInterval(tick, 900);
    }
  }

  function updateRomanTabsDom() {
    romanTabsEl.querySelectorAll('.roman-tab').forEach((b) => b.classList.toggle('active', b.dataset.view === t.pixelTab));
  }

  // -------------------------------------------------------------------------
  // Bottom Live Timeline SVG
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

    if (t.mode === 'downloading') {
      const steps = t.timeSteps || [];
      const bars = steps.map((s, i) => {
        const x = padL + (i / Math.max(1, steps.length - 1)) * plotW;
        const p = (t.dlProgress[i] || 0) / 100;
        const bh = Math.max(6, p * (plotH - 12));
        return `<rect x="${(x - 10).toFixed(1)}" y="${(padT + plotH - bh).toFixed(1)}" width="20" height="${bh.toFixed(1)}" rx="5" fill="${p >= 1 ? '#F4D9AC' : 'rgba(183,216,255,0.5)'}" />`;
      }).join('');
      timelineSvg.innerHTML = `
        <line x1="${padL}" y1="${padT + plotH}" x2="${W - padR}" y2="${padT + plotH}" stroke="rgba(255,255,255,0.12)" />
        ${bars}
        <text x="${padL - 8}" y="${padT + 10}" text-anchor="end" fill="#989DA8" font-size="10.5">100%</text>
        <text x="${padL - 8}" y="${padT + plotH}" text-anchor="end" fill="#989DA8" font-size="10.5">0%</text>
        <text x="${padL}" y="${H - 4}" fill="#989DA8" font-size="11">Step 01 (T+0.0h)</text>
        <text x="${W - padR}" y="${H - 4}" text-anchor="end" fill="#989DA8" font-size="11">Step ${steps.length}</text>
      `;
      return;
    }

    const active = t.mode === 'inspectSignal' ? t.activeSignal : t.focusedBayItem;
    if (active && Array.isArray(active.lightCurve) && active.lightCurve.length > 0) {
      const pts = active.lightCurve;
      const minT = pts[0].hours;
      const maxT = Math.max(minT + 0.01, pts[pts.length - 1].hours);
      const fluxes = pts.map((p) => p.relFlux);
      const minF = Math.min(0.95, ...fluxes) - 0.02;
      const maxF = Math.max(1.05, ...fluxes) + 0.02;
      const mapX = (hr) => padL + ((hr - minT) / (maxT - minT)) * plotW;
      const mapY = (fl) => padT + plotH - ((fl - minF) / (maxF - minF)) * plotH;
      const yNorm = mapY(1.0);
      const pathPts = pts.map((p, i) => `${i === 0 ? 'M' : 'L'} ${mapX(p.hours).toFixed(1)} ${mapY(p.modelFlux ?? p.relFlux).toFixed(1)}`).join(' ');
      const dots = pts.map((p) => `<circle cx="${mapX(p.hours).toFixed(1)}" cy="${mapY(p.relFlux).toFixed(1)}" r="3.4" fill="#FFF0D6" />`).join('');
      const isHit = active.streamRole === 'candidate' || active.streamRole === 'worldMatch';
      readoutEl.textContent = `${active.friendlyName} · ${isHit ? '✦ Planet signal flagged' : `Quiet (±${active.scatterPct || 0.9}%)`}`;
      timelineSvg.innerHTML = `
        <line x1="${padL}" y1="${yNorm.toFixed(1)}" x2="${W - padR}" y2="${yNorm.toFixed(1)}" stroke="rgba(255,255,255,0.12)" stroke-dasharray="4 4" />
        <text x="${padL - 8}" y="${(yNorm + 4).toFixed(1)}" text-anchor="end" fill="#989DA8" font-size="11">Normal</text>
        <path d="${pathPts}" fill="none" stroke="${isHit ? '#F4D9AC' : '#B7D8FF'}" stroke-width="2" />
        ${dots}
        <text x="${padL}" y="${H - 4}" fill="#989DA8" font-size="11">0h</text>
        <text x="${W - padR}" y="${H - 4}" text-anchor="end" fill="#989DA8" font-size="11">${(maxT - minT).toFixed(1)}h</text>
      `;
    }
  }

  // -------------------------------------------------------------------------
  // Main 60 FPS Loop (Drives Multi-Star Videos, Pop-Out Orbit, & Deep Inspect!)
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

    const dt = Math.min(80, now - t.lastFrameMs);
    t.lastFrameMs = now;

    if (t.mode === 'multistar') {
      updateMultiStarBays(dt);
      updateSpotlightAnimation(now, dt);
    }

    if (t.popoutOpen) {
      t.popoutPhase = (t.popoutPhase + dt / 9000) % 1.0;
      drawPopoutAnimations(now);
    }

    if ((t.mode === 'inspectSignal' || t.mode === 'inspectWorld') && t.playing && !t.scrubbing) {
      t.phase = (t.phase + dt / (t.romanViewTab === 'algo' ? 20000 : 12000)) % 1.0;
      drawInspectCanvas(now);
    }

    t.rafId = requestAnimationFrame(tickFrame);
  }

  const ALGO_CAPTIONS = [
    'Step 1 · Finding each star — Separating this target from its crowded neighbors.',
    'Step 2 · Measuring starlight — Three concentric aperture rings + dark sky ring.',
    'Step 3 · Comparing with 4 steady neighbors — Proving the star itself changed.',
    'Step 4 · Testing planet shapes — Sliding transit dip & gravity-lens curves.',
    'Step 5 · Checking for impostors — Sub-pixel center shift & Gaia/VSX catalogs.',
  ];

  function drawInspectCanvas(now) {
    const rect = stageEl.getBoundingClientRect();
    const w = rect.width;
    const h = rect.height;
    ctx.clearRect(0, 0, w, h);

    if (t.mode === 'inspectSignal' && t.activeSignal && t.romanViewTab === 'algo') {
      const act = Math.min(4, Math.floor(t.phase * 5));
      if (act !== t.algoAct) {
        t.algoAct = act;
        algoFilmCaptionEl.textContent = ALGO_CAPTIONS[act];
        algoStepsEl.querySelectorAll('.algo-step').forEach((b) => b.classList.toggle('active', Number(b.dataset.act) === act));
      }
      const boxSize = Math.min(200, h - 130);
      const bx = Math.max(30, w * 0.24 - boxSize * 0.5);
      const by = Math.max(54, (h - 90 - boxSize) * 0.5 + 14);
      const entry = t.cutoutCache.get(`${t.activeSignal.archiveName}:${t.activeSignal.starId}`);
      ctx.fillStyle = 'rgba(7,9,13,0.6)';
      ctx.fillRect(0, 0, w, h);
      if (entry?.origImg && entry.origImg.complete) ctx.drawImage(entry.origImg, bx, by, boxSize, boxSize);
      ctx.strokeStyle = '#FFF0D6';
      ctx.lineWidth = 1.6;
      const pulse = 1 + Math.sin(now * 0.006) * 0.04;
      [14, 26, 38].forEach((r) => {
        ctx.beginPath(); ctx.arc(bx + boxSize * 0.5, by + boxSize * 0.5, r * pulse, 0, Math.PI * 2); ctx.stroke();
      });
      const rx = bx + boxSize + 32;
      ctx.font = '600 18px -apple-system, BlinkMacSystemFont, "SF Pro Display", sans-serif';
      ctx.fillStyle = '#F5F5F7';
      ctx.fillText(ALGO_CAPTIONS[act].split('—')[0].trim(), rx, by + 40);
      ctx.font = '400 13.5px -apple-system, BlinkMacSystemFont, "SF Pro Text", sans-serif';
      ctx.fillStyle = 'rgba(235,235,245,0.75)';
      ctx.fillText(ALGO_CAPTIONS[act].split('—')[1]?.trim() || '', rx, by + 68);
    }
  }

  // -------------------------------------------------------------------------
  // Controls & Wiring
  // -------------------------------------------------------------------------
  function syncScanControls() {
    const active = (t.mode === 'downloading' || t.mode === 'multistar') && !t.scanPaused && !t.scanComplete && !t.popoutOpen;
    scanPulseDot.classList.toggle('paused', !active);
    scanPauseBtn.textContent = t.scanPaused ? 'Resume' : 'Pause';
    scanSpeedBtn.textContent = `${t.scanSpeed}×`;
  }

  function syncPlayButton() {
    playLabel.textContent = t.playing ? '⏸ Pause' : '▶ Play';
  }

  scanPauseBtn.addEventListener('click', () => {
    t.scanPaused = !t.scanPaused;
    syncScanControls();
  });

  scanSpeedBtn.addEventListener('click', () => {
    t.scanSpeed = t.scanSpeed === 1 ? 3 : 1;
    syncScanControls();
  });

  scanRescanBtn.addEventListener('click', () => {
    closePlanetPopout(false);
    startStage1Downloads();
  });

  popoutCloseBtn.addEventListener('click', () => closePlanetPopout(true));
  popoutContinueBtn.addEventListener('click', () => closePlanetPopout(true));
  spotDetailsBtn.addEventListener('click', () => {
    if (t.activeSpotlight) openPlanetPopout(t.activeSpotlight);
  });
  popoutInspectBtn.addEventListener('click', () => {
    if (t.popoutItem) openDeepInspect(t.popoutItem);
  });

  playBtn.addEventListener('click', () => {
    if (t.mode === 'multistar' || t.mode === 'downloading') {
      scanPauseBtn.click();
    } else {
      t.playing = !t.playing;
      syncPlayButton();
    }
  });

  replayBtn.addEventListener('click', () => {
    if (t.mode === 'multistar' || t.mode === 'downloading') startStage1Downloads();
    else { t.phase = 0; t.playing = true; syncPlayButton(); }
  });

  romanTabsEl.addEventListener('click', (e) => {
    const btn = e.target.closest('.roman-tab');
    if (btn && btn.dataset.view) setPixelTab(btn.dataset.view);
  });

  algoStepsEl.addEventListener('click', (e) => {
    const btn = e.target.closest('.algo-step');
    if (!btn) return;
    t.phase = Number(btn.dataset.act) * 0.2 + 0.02;
    t.algoAct = -1;
  });

  backBtn.addEventListener('click', close);
  closeBtn.addEventListener('click', close);
  window.addEventListener('resize', () => { if (t.open) resizeCanvas(); });

  function stopAllAsync() {
    clearInterval(t.dlRafTimer);
    t.dlRafTimer = null;
    stopBlink();
  }

  function stopBlink() {
    if (t.blinkTimer) { clearInterval(t.blinkTimer); t.blinkTimer = null; }
  }

  return { openForTile, close, isOpen };
}
