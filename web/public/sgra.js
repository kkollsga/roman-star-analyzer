/**
 * Sagittarius A* Supermassive Black Hole — Native 0.11"/px Roman WFI14 Special View
 *
 * Interactive high-resolution viewer across all Roman timestamps (both Visit-stacked and
 * all individual sub-exposures), live difference imaging (CUR - DEEP MEDIAN), multi-band
 * infrared RGB composite (F213 + F146 + F087), Sgr A* core aperture light curve, and full-res MP4 playback.
 */

export function createSgrAViewer({ onClose } = {}) {
  const overlay = document.getElementById('sgra-overlay');
  const closeBtn = document.getElementById('sgra-close-btn');
  const loadingEl = document.getElementById('sgra-loading');
  const errorEl = document.getElementById('sgra-error');
  const titleEl = document.getElementById('sgra-title');
  const subtitleEl = document.getElementById('sgra-subtitle');

  const tabTimelapse = document.getElementById('sgra-tab-timelapse');
  const tabRgb = document.getElementById('sgra-tab-rgb');
  const tabVideo = document.getElementById('sgra-tab-video');
  const tabAsteroid = document.getElementById('sgra-tab-asteroid');
  const panelTimelapse = document.getElementById('sgra-panel-timelapse');
  const panelRgb = document.getElementById('sgra-panel-rgb');
  const panelVideo = document.getElementById('sgra-panel-video');
  const panelAsteroid = document.getElementById('sgra-panel-asteroid');

  const btnCadenceVisits = document.getElementById('sgra-cadence-visits');
  const btnCadenceAll = document.getElementById('sgra-cadence-all');
  const zoomBtns = [...document.querySelectorAll('.sgra-zoom-btn')];
  const rgbZoomBtns = [...document.querySelectorAll('.sgra-rgb-zoom')];
  const speedBtns = [...document.querySelectorAll('.sgra-speed-btn')];
  const chkCrosshair = document.getElementById('sgra-chk-crosshair');
  const chkVars = document.getElementById('sgra-chk-vars');

  const rawCanvas = document.getElementById('sgra-raw-canvas');
  const diffCanvas = document.getElementById('sgra-diff-canvas');
  const rgbCanvas = document.getElementById('sgra-rgb-canvas');
  const rawCtx = rawCanvas?.getContext('2d');
  const diffCtx = diffCanvas?.getContext('2d');
  const rgbCtx = rgbCanvas?.getContext('2d');

  const rawLabelEl = document.getElementById('sgra-raw-label');
  const clockBadgeEl = document.getElementById('sgra-clock-badge');
  const prevBtn = document.getElementById('sgra-prev-btn');
  const playBtn = document.getElementById('sgra-play-btn');
  const nextBtn = document.getElementById('sgra-next-btn');
  const scrubber = document.getElementById('sgra-scrubber');
  const stepCounterEl = document.getElementById('sgra-step-counter');
  const fluxReadoutEl = document.getElementById('sgra-flux-readout');
  const lcSvg = document.getElementById('sgra-lc-svg');
  const obsIdEl = document.getElementById('sgra-obs-id');
  const telemetryGrid = document.getElementById('sgra-telemetry-grid');

  const bandRgbBtn = document.getElementById('sgra-band-rgb');
  const bandF213Btn = document.getElementById('sgra-band-f213');
  const bandF146Btn = document.getElementById('sgra-band-f146');
  const rgbCaptionEl = document.getElementById('sgra-rgb-caption');
  const varsSummaryEl = document.getElementById('sgra-vars-summary');

  const videoEl = document.getElementById('sgra-video-el');
  const videoDownloadEl = document.getElementById('sgra-video-download');
  const asteroidEl = document.getElementById('sgra-asteroid-el');
  const asteroidDownloadEl = document.getElementById('sgra-asteroid-download');

  const state = {
    open: false,
    loaded: false,
    mediaBase: '/api/sgra/media/',
    videoUrl: null,
    asteroidVideoUrl: null,
    manifest: null,
    activeTab: 'video',
    cadenceMode: 'visits', // 'visits' | 'all'
    zoom: 1,
    rgbZoom: 1,
    rgbBand: 'rgb', // 'rgb' | 'f213' | 'f146'
    playing: true,
    speed: 1,
    index: 0,
    timer: null,
    imgCache: new Map(),
  };

  function getImage(relPath) {
    if (!relPath) return Promise.resolve(null);
    const url = state.mediaBase + relPath;
    if (state.imgCache.has(url)) {
      const cached = state.imgCache.get(url);
      return cached instanceof Promise ? cached : Promise.resolve(cached);
    }
    const p = new Promise((resolve) => {
      const img = new Image();
      img.crossOrigin = 'anonymous';
      img.onload = () => {
        state.imgCache.set(url, img);
        resolve(img);
      };
      img.onerror = () => resolve(null);
      img.src = url;
    });
    state.imgCache.set(url, p);
    return p;
  }

  function currentSteps() {
    if (!state.manifest) return [];
    return state.cadenceMode === 'visits'
      ? (state.manifest.visits || [])
      : (state.manifest.exposures || []);
  }

  function formatElapsed(hours) {
    const totalMin = Math.round(Number(hours || 0) * 60);
    const h = Math.floor(totalMin / 60);
    const m = totalMin % 60;
    return `T + ${h}h ${String(m).padStart(2, '0')}m`;
  }

  function drawZoomedFrame(ctx, img, zoom, { showCrosshair = true, showVars = false, isDiff = false } = {}) {
    if (!ctx) return;
    const W = ctx.canvas.width;
    const H = ctx.canvas.height;
    ctx.fillStyle = '#04060c';
    ctx.fillRect(0, 0, W, H);
    if (!img) return;

    const iw = img.naturalWidth || 512;
    const ih = img.naturalHeight || 512;
    const sw = iw / zoom;
    const sh = ih / zoom;
    const sx = (iw - sw) * 0.5;
    const sy = (ih - sh) * 0.5;

    ctx.imageSmoothingEnabled = zoom <= 1.2;
    ctx.drawImage(img, sx, sy, sw, sh, 0, 0, W, H);

    // Optional live Nuclear Star Cluster variable star markers
    if (showVars && state.manifest && Array.isArray(state.manifest.variableSpots)) {
      const spots = state.manifest.variableSpots;
      ctx.save();
      for (let i = 0; i < Math.min(spots.length, 6); i++) {
        const sp = spots[i];
        const px = ((sp.x - sx) / sw) * W;
        const py = ((sp.y - sy) / sh) * H;
        if (px < 10 || px > W - 10 || py < 10 || py > H - 10) continue;
        ctx.strokeStyle = sp.peakDeltaPct >= 0 ? 'rgba(255, 165, 92, 0.85)' : 'rgba(92, 212, 255, 0.85)';
        ctx.lineWidth = 1.4;
        ctx.beginPath();
        ctx.arc(px, py, 8, 0, Math.PI * 2);
        ctx.stroke();
        ctx.fillStyle = 'rgba(245, 248, 255, 0.9)';
        ctx.font = '600 10px -apple-system, BlinkMacSystemFont, monospace';
        const sign = sp.peakDeltaPct >= 0 ? '+' : '';
        ctx.fillText(`V${i + 1} ${sign}${sp.peakDeltaPct.toFixed(0)}%`, px + 10, py + 3);
      }
      ctx.restore();
    }

    // Sagittarius A* exact J2000 crosshair reticle at dead center
    if (showCrosshair) {
      const cx = W * 0.5;
      const cy = H * 0.5;
      ctx.save();
      ctx.strokeStyle = isDiff ? 'rgba(255, 255, 255, 0.82)' : 'rgba(255, 178, 92, 0.92)';
      ctx.lineWidth = 1.3;
      const gap = 10;
      const arm = 24;
      ctx.beginPath();
      ctx.moveTo(cx - arm, cy); ctx.lineTo(cx - gap, cy);
      ctx.moveTo(cx + gap, cy); ctx.lineTo(cx + arm, cy);
      ctx.moveTo(cx, cy - arm); ctx.lineTo(cx, cy - gap);
      ctx.moveTo(cx, cy + gap); ctx.lineTo(cx, cy + arm);
      ctx.stroke();

      ctx.beginPath();
      ctx.setLineDash([3, 3]);
      ctx.arc(cx, cy, 13, 0, Math.PI * 2);
      ctx.stroke();
      ctx.setLineDash([]);

      ctx.fillStyle = isDiff ? 'rgba(255,255,255,0.88)' : '#ffc478';
      ctx.font = '700 11px -apple-system, BlinkMacSystemFont, sans-serif';
      ctx.fillText('Sgr A*', cx + 16, cy - 12);

      // At 8x ultra-zoom, show the exact ~0.22" (~2x2 native Roman pixel) S2 orbital zone & scale note!
      const pxPerArcsec = (W / (sw * (state.manifest?.pixscaleArcsec || 0.11)));
      if (zoom >= 7) {
        const s2BoxPx = Math.max(10, 0.22 * pxPerArcsec);
        ctx.strokeStyle = 'rgba(110, 220, 255, 0.9)';
        ctx.lineWidth = 1.6;
        ctx.strokeRect(cx - s2BoxPx * 0.5, cy - s2BoxPx * 0.5, s2BoxPx, s2BoxPx);
        ctx.fillStyle = 'rgba(4, 7, 15, 0.78)';
        ctx.fillRect(14, 14, 344, 40);
        ctx.fillStyle = '#9fdcff';
        ctx.font = '600 10.5px -apple-system, BlinkMacSystemFont, monospace';
        ctx.fillText('1 native Roman px = 0.11" = ~900 AU (22× Pluto orbit)', 22, 31);
        ctx.fillStyle = '#dce6fa';
        ctx.fillText('Cyan box = S2 entire 16-yr orbit (~2×2 px; 0.001 px / 5h)', 22, 46);
      }

      // Light-year scale bar (at 8.2 kpc = 26,670 ly, 1 ly = 7.73 arcsec = 70.3 native Roman pixels)
      const oneLyPx = 7.73 * pxPerArcsec;
      const barLy = zoom >= 7 ? 0.2 : (oneLyPx > W * 0.42 ? 0.5 : 1.0);
      const barPx = barLy * oneLyPx;
      const bx = 18;
      const by = H - 20;
      ctx.fillStyle = 'rgba(4, 7, 15, 0.65)';
      ctx.fillRect(bx - 6, by - 18, Math.max(barPx + 14, 118), 26);
      ctx.strokeStyle = '#f5f7fc';
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(bx, by);
      ctx.lineTo(bx + barPx, by);
      ctx.stroke();
      ctx.fillStyle = '#f5f7fc';
      ctx.font = '600 10.5px -apple-system, BlinkMacSystemFont, monospace';
      ctx.fillText(`${barLy} light-year (${(barLy * 7.73).toFixed(1)}")`, bx, by - 6);
      ctx.restore();
    }
  }

  function renderLightCurve(activeHours, activeRelFlux) {
    if (!lcSvg || !state.manifest) return;
    const exps = state.manifest.exposures || [];
    const visits = state.manifest.visits || [];
    if (exps.length === 0) return;

    const W = 680;
    const H = 120;
    const padL = 46;
    const padR = 16;
    const padT = 14;
    const padB = 24;
    const maxH = Math.max(0.2, Number(state.manifest.baselineHours || 5));

    const fluxes = exps.map((e) => Number(e.targetRelFlux || 1));
    const minF = Math.min(0.92, ...fluxes) - 0.015;
    const maxF = Math.max(1.08, ...fluxes) + 0.015;
    const xOf = (h) => padL + (h / maxH) * (W - padL - padR);
    const yOf = (f) => padT + ((maxF - f) / Math.max(1e-4, maxF - minF)) * (H - padT - padB);

    const parts = [];
    // Baseline 1.00 line
    const y1 = yOf(1.0);
    parts.push(`<line x1="${padL}" y1="${y1.toFixed(1)}" x2="${W - padR}" y2="${y1.toFixed(1)}" stroke="rgba(255,255,255,0.16)" stroke-dasharray="4 4" />`);
    parts.push(`<text x="${padL - 6}" y="${(y1 + 3).toFixed(1)}" fill="rgba(235,240,255,0.55)" font-size="9.5" text-anchor="end">1.00×</text>`);
    parts.push(`<text x="${padL - 6}" y="${(padT + 6).toFixed(1)}" fill="rgba(235,240,255,0.45)" font-size="9" text-anchor="end">${maxF.toFixed(2)}×</text>`);
    parts.push(`<text x="${padL - 6}" y="${(H - padB).toFixed(1)}" fill="rgba(235,240,255,0.45)" font-size="9" text-anchor="end">${minF.toFixed(2)}×</text>`);

    // Time axis ticks
    for (let h = 0; h <= Math.ceil(maxH); h++) {
      const tx = xOf(Math.min(h, maxH));
      parts.push(`<line x1="${tx.toFixed(1)}" y1="${H - padB}" x2="${tx.toFixed(1)}" y2="${H - padB + 4}" stroke="rgba(255,255,255,0.25)" />`);
      parts.push(`<text x="${tx.toFixed(1)}" y="${H - 6}" fill="rgba(235,240,255,0.52)" font-size="9.5" text-anchor="middle">T+${h}h</text>`);
    }

    // Individual 35 exposure dots (faint, scientifically transparent)
    for (const e of exps) {
      parts.push(`<circle cx="${xOf(e.hoursSinceStart).toFixed(1)}" cy="${yOf(e.targetRelFlux).toFixed(1)}" r="2.4" fill="rgba(160, 210, 255, 0.36)" />`);
    }

    // Visit-combined polyline
    if (visits.length >= 2) {
      const pts = visits.map((v) => `${xOf(v.midHours).toFixed(1)},${yOf(v.targetRelFlux).toFixed(1)}`).join(' ');
      parts.push(`<polyline points="${pts}" fill="none" stroke="#ffad5c" stroke-width="2.2" stroke-linejoin="round" />`);
    }
    for (const v of visits) {
      parts.push(`<circle cx="${xOf(v.midHours).toFixed(1)}" cy="${yOf(v.targetRelFlux).toFixed(1)}" r="3.8" fill="#ffad5c" stroke="#080b14" stroke-width="1.2" />`);
    }

    // Active cursor vertical beam + pulsing ring
    const ax = xOf(activeHours);
    const ay = yOf(activeRelFlux);
    parts.push(`<line x1="${ax.toFixed(1)}" y1="${padT}" x2="${ax.toFixed(1)}" y2="${H - padB}" stroke="rgba(255, 200, 110, 0.55)" stroke-width="1.3" />`);
    parts.push(`<circle cx="${ax.toFixed(1)}" cy="${ay.toFixed(1)}" r="6.5" fill="none" stroke="#ffffff" stroke-width="1.8" />`);
    parts.push(`<circle cx="${ax.toFixed(1)}" cy="${ay.toFixed(1)}" r="3.2" fill="#ffffff" />`);

    lcSvg.innerHTML = parts.join('');
  }

  async function renderCurrentStep() {
    const steps = currentSteps();
    if (!steps.length || !state.manifest) return;
    if (state.index >= steps.length) state.index = 0;
    const step = steps[state.index];
    if (scrubber) {
      scrubber.max = String(Math.max(0, steps.length - 1));
      scrubber.value = String(state.index);
    }

    const isVisit = state.cadenceMode === 'visits';
    const hrs = isVisit ? step.midHours : step.hoursSinceStart;
    const relF = Number(step.targetRelFlux || 1);
    const tsShort = String(step.startTime || '').replace('T', ' ').slice(0, 19) + ' UTC';

    if (stepCounterEl) {
      stepCounterEl.textContent = isVisit
        ? `Visit ${state.index + 1}/${steps.length} · ${step.ditherCount} dithers`
        : `Exposure ${state.index + 1}/${steps.length} (Visit ${step.visitIndex + 1})`;
    }
    if (clockBadgeEl) clockBadgeEl.textContent = `${formatElapsed(hrs)} · ${tsShort}`;
    if (rawLabelEl) {
      rawLabelEl.textContent = isVisit
        ? `ROMAN ${state.manifest.primaryFilter} · VISIT ${state.index + 1} (${step.ditherCount}× CO-ADD)`
        : `ROMAN ${state.manifest.primaryFilter} · SINGLE EXPOSURE #${state.index + 1}`;
    }
    if (fluxReadoutEl) {
      const dp = ((relF - 1) * 100);
      fluxReadoutEl.textContent = `Sgr A* Core: ${relF.toFixed(3)}× (${dp >= 0 ? '+' : ''}${dp.toFixed(1)}%)`;
    }
    if (obsIdEl) {
      obsIdEl.textContent = isVisit
        ? `${state.manifest.detector} · Visit ${state.index + 1}`
        : step.obsId;
    }
    if (telemetryGrid) {
      const firstExp = isVisit
        ? state.manifest.exposures[step.exposureIndices?.[0] || 0]
        : step;
      telemetryGrid.innerHTML = [
        ['UTC Time', tsShort],
        ['Detector Pixel', `(${firstExp?.detX ?? '—'}, ${firstExp?.detY ?? '—'})`],
        ['Scale / FOV', `${state.manifest.pixscaleArcsec}"/px · ${state.manifest.fovArcsec}"`],
        ['Dithers / Spread', isVisit ? `${step.ditherCount} frames · ±${(Number(step.targetDitherSpread || 0) * 50).toFixed(1)}%` : `shift (${step.regDx}, ${step.regDy}) px`],
      ]
        .map(([k, v]) => `<div class="sgra-t-item"><span>${k}</span><strong>${v}</strong></div>`)
        .join('');
    }

    renderLightCurve(hrs, relF);

    const [rawImg, diffImg] = await Promise.all([
      getImage(step.frameFile),
      getImage(step.diffFile),
    ]);
    drawZoomedFrame(rawCtx, rawImg, state.zoom, {
      showCrosshair: Boolean(chkCrosshair?.checked),
      showVars: Boolean(chkVars?.checked),
      isDiff: false,
    });
    drawZoomedFrame(diffCtx, diffImg, state.zoom, {
      showCrosshair: Boolean(chkCrosshair?.checked),
      showVars: Boolean(chkVars?.checked),
      isDiff: true,
    });
  }

  async function renderRgbView() {
    if (!state.manifest) return;
    let relPath = state.manifest.rgbFile || state.manifest.deepPrimaryFile;
    let cap = 'TRUE MULTI-BAND IR COMPOSITE · R=2.13µm (F213) · G=1.46µm (F146) · B=0.87µm (F087)';
    if (state.rgbBand === 'f213' && state.manifest.deepRedFile) {
      relPath = state.manifest.deepRedFile;
      cap = `2.13 µm K-BAND DEEP STACK (${state.manifest.redCount}× F213) · MAXIMUM DUST PENETRATION`;
    } else if (state.rgbBand === 'f146') {
      relPath = state.manifest.deepPrimaryFile;
      cap = `1.46 µm WIDE-IR DEEP STACK (${state.manifest.totalExposures}× F146 · ${(state.manifest.totalExposures * 66.4 / 60).toFixed(1)} MIN INTEGRATION)`;
    }
    if (rgbCaptionEl) rgbCaptionEl.textContent = cap;
    const img = await getImage(relPath);
    drawZoomedFrame(rgbCtx, img, state.rgbZoom, {
      showCrosshair: true,
      showVars: true,
      isDiff: false,
    });
  }

  function stopPlayback() {
    if (state.timer) {
      clearInterval(state.timer);
      state.timer = null;
    }
  }

  function startPlayback() {
    stopPlayback();
    if (!state.playing || !state.open || state.activeTab !== 'timelapse') return;
    const baseMs = state.cadenceMode === 'visits' ? 750 : 280;
    const interval = Math.max(90, Math.round(baseMs / state.speed));
    state.timer = setInterval(() => {
      const steps = currentSteps();
      if (!steps.length) return;
      state.index = (state.index + 1) % steps.length;
      renderCurrentStep();
    }, interval);
  }

  function setTab(tab) {
    state.activeTab = tab;
    tabTimelapse?.classList.toggle('active', tab === 'timelapse');
    tabRgb?.classList.toggle('active', tab === 'rgb');
    tabVideo?.classList.toggle('active', tab === 'video');
    tabAsteroid?.classList.toggle('active', tab === 'asteroid');
    if (panelTimelapse) panelTimelapse.hidden = tab !== 'timelapse';
    if (panelRgb) panelRgb.hidden = tab !== 'rgb';
    if (panelVideo) panelVideo.hidden = tab !== 'video';
    if (panelAsteroid) panelAsteroid.hidden = tab !== 'asteroid';

    if (tab !== 'video' && videoEl) videoEl.pause();
    if (tab !== 'asteroid' && asteroidEl) asteroidEl.pause();

    if (tab === 'timelapse') {
      renderCurrentStep();
      startPlayback();
    } else {
      stopPlayback();
      if (tab === 'rgb') renderRgbView();
      if (tab === 'video' && videoEl && state.videoUrl) {
        if (!videoEl.src) videoEl.src = state.videoUrl;
        videoEl.play().catch(() => {});
      }
      if (tab === 'asteroid' && asteroidEl && state.asteroidVideoUrl) {
        if (!asteroidEl.src) asteroidEl.src = state.asteroidVideoUrl;
        asteroidEl.play().catch(() => {});
      }
    }
  }

  async function ensureLoaded() {
    if (state.loaded) return true;
    if (loadingEl) loadingEl.hidden = false;
    if (errorEl) errorEl.hidden = true;
    try {
      const resp = await fetch('/api/sgra/manifest');
      const data = await resp.json();
      if (!resp.ok || !data.available || !data.manifest) {
        throw new Error(data.error || 'Sagittarius A* native dataset not found.');
      }
      state.manifest = data.manifest;
      state.mediaBase = data.mediaBase || '/api/sgra/media/';
      state.videoUrl = data.videoUrl || null;
      state.asteroidVideoUrl = data.asteroidVideoUrl || null;
      if (!state.videoUrl && state.activeTab === 'video') {
        state.activeTab = 'timelapse';
      }
      state.loaded = true;

      if (titleEl) titleEl.textContent = `${state.manifest.name} · Supermassive Black Hole`;
      if (subtitleEl) {
        subtitleEl.textContent = `${state.manifest.subtitle} · ${state.manifest.totalExposures} Roman ${state.manifest.primaryFilter} timestamps (${state.manifest.totalVisits} visits · ${state.manifest.baselineHours.toFixed(1)}h) + ${state.manifest.redCount}× F213 K-band`;
      }
      if (btnCadenceVisits) btnCadenceVisits.textContent = `${state.manifest.totalVisits} Visits (Stacked)`;
      if (btnCadenceAll) btnCadenceAll.textContent = `All ${state.manifest.totalExposures} Timestamps`;
      if (tabVideo) tabVideo.hidden = !state.videoUrl;
      if (tabAsteroid) tabAsteroid.hidden = !state.asteroidVideoUrl;
      if (videoDownloadEl && state.videoUrl) videoDownloadEl.href = state.videoUrl;
      if (asteroidDownloadEl && state.asteroidVideoUrl) asteroidDownloadEl.href = state.asteroidVideoUrl;
      if (varsSummaryEl && Array.isArray(state.manifest.variableSpots)) {
        const nVars = state.manifest.variableSpots.length;
        varsSummaryEl.textContent = nVars > 0
          ? `Detected ${nVars} live variable stars in the surrounding 56" Nuclear Star Cluster (marked V1–V${Math.min(6, nVars)} on the frames).`
          : 'All frames sub-pixel registered via Roman GWCS + Lanczos-3 resampling.';
      }
      // Preload Visit frames in background for instant scrubbing
      for (const v of state.manifest.visits || []) {
        getImage(v.frameFile);
        getImage(v.diffFile);
      }
      return true;
    } catch (e) {
      if (errorEl) {
        errorEl.textContent = String(e?.message || e);
        errorEl.hidden = false;
      }
      return false;
    } finally {
      if (loadingEl) loadingEl.hidden = true;
    }
  }

  async function open() {
    if (!overlay) return;
    state.open = true;
    overlay.hidden = false;
    const ok = await ensureLoaded();
    if (ok) {
      state.playing = true;
      if (playBtn) playBtn.textContent = 'Pause';
      setTab(state.activeTab);
    }
  }

  function close() {
    if (!overlay) return;
    state.open = false;
    stopPlayback();
    if (videoEl) videoEl.pause();
    if (asteroidEl) asteroidEl.pause();
    overlay.hidden = true;
    if (typeof onClose === 'function') onClose();
  }

  // Event bindings
  closeBtn?.addEventListener('click', close);
  overlay?.addEventListener('click', (e) => {
    if (e.target === overlay) close();
  });
  document.addEventListener('keydown', (e) => {
    if (!state.open) return;
    if (e.key === 'Escape') close();
    else if (e.key === ' ' && state.activeTab === 'timelapse') {
      e.preventDefault();
      playBtn?.click();
    } else if (e.key === 'ArrowRight' && state.activeTab === 'timelapse') {
      nextBtn?.click();
    } else if (e.key === 'ArrowLeft' && state.activeTab === 'timelapse') {
      prevBtn?.click();
    }
  });

  tabTimelapse?.addEventListener('click', () => setTab('timelapse'));
  tabRgb?.addEventListener('click', () => setTab('rgb'));
  tabVideo?.addEventListener('click', () => setTab('video'));
  tabAsteroid?.addEventListener('click', () => setTab('asteroid'));

  btnCadenceVisits?.addEventListener('click', () => {
    state.cadenceMode = 'visits';
    state.index = 0;
    btnCadenceVisits.classList.add('active');
    btnCadenceAll?.classList.remove('active');
    renderCurrentStep();
    startPlayback();
  });
  btnCadenceAll?.addEventListener('click', () => {
    state.cadenceMode = 'all';
    state.index = 0;
    btnCadenceAll.classList.add('active');
    btnCadenceVisits?.classList.remove('active');
    renderCurrentStep();
    startPlayback();
  });

  zoomBtns.forEach((b) => {
    b.addEventListener('click', () => {
      state.zoom = Number(b.dataset.zoom || 1);
      zoomBtns.forEach((x) => x.classList.toggle('active', x === b));
      renderCurrentStep();
    });
  });

  rgbZoomBtns.forEach((b) => {
    b.addEventListener('click', () => {
      state.rgbZoom = Number(b.dataset.zoom || 1);
      rgbZoomBtns.forEach((x) => x.classList.toggle('active', x === b));
      renderRgbView();
    });
  });

  speedBtns.forEach((b) => {
    b.addEventListener('click', () => {
      state.speed = Number(b.dataset.speed || 1);
      speedBtns.forEach((x) => x.classList.toggle('active', x === b));
      startPlayback();
    });
  });

  chkCrosshair?.addEventListener('change', renderCurrentStep);
  chkVars?.addEventListener('change', renderCurrentStep);

  playBtn?.addEventListener('click', () => {
    state.playing = !state.playing;
    playBtn.textContent = state.playing ? 'Pause' : 'Play';
    if (state.playing) startPlayback();
    else stopPlayback();
  });
  prevBtn?.addEventListener('click', () => {
    const steps = currentSteps();
    if (!steps.length) return;
    state.playing = false;
    if (playBtn) playBtn.textContent = 'Play';
    stopPlayback();
    state.index = (state.index - 1 + steps.length) % steps.length;
    renderCurrentStep();
  });
  nextBtn?.addEventListener('click', () => {
    const steps = currentSteps();
    if (!steps.length) return;
    state.playing = false;
    if (playBtn) playBtn.textContent = 'Play';
    stopPlayback();
    state.index = (state.index + 1) % steps.length;
    renderCurrentStep();
  });
  scrubber?.addEventListener('input', () => {
    state.playing = false;
    if (playBtn) playBtn.textContent = 'Play';
    stopPlayback();
    state.index = Number(scrubber.value || 0);
    renderCurrentStep();
  });

  bandRgbBtn?.addEventListener('click', () => {
    state.rgbBand = 'rgb';
    [bandRgbBtn, bandF213Btn, bandF146Btn].forEach((b) => b?.classList.toggle('active', b === bandRgbBtn));
    renderRgbView();
  });
  bandF213Btn?.addEventListener('click', () => {
    state.rgbBand = 'f213';
    [bandRgbBtn, bandF213Btn, bandF146Btn].forEach((b) => b?.classList.toggle('active', b === bandF213Btn));
    renderRgbView();
  });
  bandF146Btn?.addEventListener('click', () => {
    state.rgbBand = 'f146';
    [bandRgbBtn, bandF213Btn, bandF146Btn].forEach((b) => b?.classList.toggle('active', b === bandF146Btn));
    renderRgbView();
  });

  return { open, close };
}
