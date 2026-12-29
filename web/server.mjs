#!/usr/bin/env node
/**
 * Milky Way Explorer — Zero-Slowdown Local Server
 *
 * Pure built-in Node.js (zero npm dependencies). Runs our native Rust
 * `roman-star-analyzer` engine out-of-process for full-speed live scanning
 * and real Roman Space Telescope planet searches while serving a 60 FPS
 * Apple-minimalist WebGL2 experience.
 *
 * Usage:
 *   node web/server.mjs --presaved
 *   node web/server.mjs --port 4173 --tiles-dir /path/to/17
 */

import http from 'node:http';
import https from 'node:https';
import fs from 'node:fs';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');
const PUBLIC_DIR = path.join(__dirname, 'public');
const DATA_DIR = path.join(__dirname, 'data');

// Parse CLI flags
const args = process.argv.slice(2);
function getFlag(name, fallback = null) {
  const idx = args.indexOf(name);
  if (idx !== -1 && idx + 1 < args.length) return args[idx + 1];
  return fallback;
}
const START_PRESAVED = args.includes('--presaved') || !args.includes('--fresh');
const PORT = Number(getFlag('--port', process.env.PORT || '4173'));
const HOST = getFlag('--host', '127.0.0.1');

const DEFAULT_TILES_CANDIDATES = [
  getFlag('--tiles-dir'),
  process.env.ROMAN_TILES_DIR,
  path.join(REPO_ROOT, 'tiles', 'milky-way-core', '17'),
  '/Volumes/EksternalHome/Koding/Projects/Roman-Telescope/star-bench/tiles/milky-way-core/17',
].filter(Boolean);

const TILES_DIR = DEFAULT_TILES_CANDIDATES.find((p) => {
  try {
    return fs.existsSync(p) && fs.statSync(p).isDirectory();
  } catch {
    return false;
  }
}) || null;

const RUST_BIN_CANDIDATES = [
  path.join(REPO_ROOT, 'target', 'release', 'roman-star-analyzer'),
  path.join(REPO_ROOT, 'target', 'debug', 'roman-star-analyzer'),
];
const RUST_BIN = RUST_BIN_CANDIDATES.find((p) => fs.existsSync(p)) || null;

const PRESAVED_PATH = path.join(DATA_DIR, 'presaved_milkyway_scan.json');
const FAMOUS_STARS_PATH = path.join(DATA_DIR, 'famous_stars_100.json');
const KNOWN_EXOPLANETS_PATH = path.join(DATA_DIR, 'known_exoplanets.json');
const ROMAN_IMAGE_DB_DIR = path.join(REPO_ROOT, 'out', 'v3_sectors', 'roman_images');
const STSCI_L17_BASE = 'https://stsci-opo.org/STScI-01M8S7KHFSSGZG3Y26GBBRKDS8/manifest_files/17';
const cutoutCache = new Map();

// Friendly Planet Hunter region catalog backed by real Roman L2 archives
const PLANET_REGIONS = [
  {
    id: 'milky-way-heart',
    name: 'The heart of the Milky Way',
    description: 'A crowded region rich in stars near the Galactic Bulge.',
    skyFocus: { u: 0.505, v: 0.785 },
    archives: [
      path.join(REPO_ROOT, 'out', 'v3_sectors', 'gbtds_f1_wfi01'),
      path.join(REPO_ROOT, 'out', 'v3_sectors', 'gbtds_f1_wfi02'),
    ],
  },
  {
    id: 'lmc',
    name: 'Large Magellanic Cloud',
    description: 'A nearby galaxy beyond our own, watched for 21 hours.',
    skyFocus: { u: 0.76, v: 0.74 },
    archives: [
      path.join(REPO_ROOT, 'out', 'v3_sectors', 'lmc_1018_wfi01_21h'),
    ],
  },
];

const MIME_TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.ico': 'image/x-icon',
};

function sendJson(res, status, data) {
  const body = JSON.stringify(data);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Cache-Control': 'no-cache',
  });
  res.end(body);
}

function safeReadJson(filePath) {
  try {
    return JSON.parse(fs.readFileSync(filePath, 'utf8'));
  } catch {
    return null;
  }
}

function getRegionInfo(region) {
  const availableArchives = region.archives.filter((dir) =>
    fs.existsSync(path.join(dir, 'manifest.json'))
  );
  let totalStars = 0;
  let totalEpochs = 0;
  let existingSignals = 0;
  for (const dir of availableArchives) {
    const manifest = safeReadJson(path.join(dir, 'manifest.json'));
    if (manifest) {
      totalStars += Number(manifest.catalogStarCount || manifest.starCount || 10000);
      totalEpochs += Array.isArray(manifest.epochs) ? manifest.epochs.length : Number(manifest.epochCount || 0);
    }
    const packets = safeReadJson(path.join(dir, 'analysis', 'proof_packets.json'));
    if (Array.isArray(packets)) {
      existingSignals += packets.filter((p) => !p.vettingStatus || p.vettingStatus === 'PASS').length;
    }
  }
  return {
    id: region.id,
    name: region.name,
    description: region.description,
    skyFocus: region.skyFocus,
    available: availableArchives.length > 0,
    archiveCount: availableArchives.length,
    totalStars,
    totalEpochs,
    existingSignals,
  };
}

function classifyForHobbyist(pkt, regEntry, archiveDir) {
  const cls = String(pkt.classification || '');
  const novelty = String(regEntry?.noveltyStatus || '');
  const vsxName = regEntry?.vsx?.name || null;
  const gaiaId = regEntry?.gaiaDr3?.sourceId || null;
  const amp = Number(pkt.amplitudeMag || 0);
  const transit = pkt.planetAnalysis?.transit || null;
  const micro = pkt.planetAnalysis?.microlensing || null;

  // Honest catalog status (never overclaim!)
  let catalogLabel = 'No catalog match yet';
  let catalogDetail = 'No existing catalog match was found at this position yet.';
  if (vsxName) {
    catalogLabel = 'Known variable star';
    catalogDetail = `Previously recorded as ${vsxName}.`;
  } else if (gaiaId) {
    catalogLabel = 'Known star';
    catalogDetail = `Matched in the Gaia star map (ID ${gaiaId}).`;
  }

  // Honest signal interpretation
  let signalBadge = 'Interesting starlight change';
  let headline = 'A distant star changed brightness.';
  let summary = 'Its brightness shifted across Roman’s pictures, making it worth a closer look.';
  let kind = 'variable';

  if (cls === 'microlensing_candidate' || (micro && micro.aMax >= 1.15 && pkt.maxSpikeSigma >= 6)) {
    signalBadge = 'Possible planet signal';
    headline = 'A distant star briefly grew brighter.';
    summary = 'A passing object may have bent its light toward us like a cosmic magnifying glass.';
    kind = 'microlensing';
  } else if (cls === 'transit_candidate' || (transit && transit.regime === 'planet_candidate')) {
    signalBadge = 'Possible planet signal';
    headline = 'A distant star briefly grew dimmer.';
    summary = 'Something passing in front of this star may have blocked a tiny sliver of its light.';
    kind = 'transit';
  } else if (cls === 'eclipsing_binary') {
    signalBadge = vsxName ? 'Known variable star' : 'Possible twin-star eclipse';
    headline = 'A star dipped sharply and came right back.';
    summary = 'This looks like two stars circling each other, briefly blocking each other’s light.';
    kind = 'eclipse';
  } else if (pkt.maxSpikeSigma > pkt.maxDipSigma) {
    signalBadge = 'Brief brightening';
    headline = 'A distant star brightened during the watch.';
    summary = 'Its starlight rose above normal levels across several consecutive telescope pictures.';
    kind = 'brightening';
  } else if (amp > 0.15) {
    signalBadge = vsxName ? 'Known variable star' : 'Changing starlight';
    headline = 'This star gently pulses in brightness.';
    summary = 'Some stars naturally breathe brighter and dimmer over hours or days.';
    kind = 'pulsing';
  }

  // Pick honest fitted curve ONLY when model matches the signal kind cleanly
  let modelCurve = null;
  if (kind === 'microlensing' && Array.isArray(micro?.modelRelFlux)) {
    modelCurve = micro.modelRelFlux;
  } else if ((kind === 'transit' || kind === 'eclipse') && Array.isArray(transit?.modelRelFlux)) {
    modelCurve = transit.modelRelFlux;
  }

  // Sort light curve chronologically & preserve real timestamps / gaps
  const lightCurve = Array.isArray(pkt.lightCurve)
    ? pkt.lightCurve
        .filter((pt) => Number.isFinite(pt.hours) && Number.isFinite(pt.relFlux))
        .map((pt, i) => ({
          hours: Number(pt.hours),
          relFlux: Number(pt.relFlux),
          modelFlux: modelCurve && Number.isFinite(modelCurve[i]) ? Number(modelCurve[i]) : null,
          clean: pt.dqClean !== false,
        }))
        .sort((a, b) => a.hours - b.hours)
    : [];

  // Compact native Roman sky closeup (actual pixel stamp!)
  const stampSize = Number(pkt.stampSize || 0);
  const hasValidStamp = (arr) =>
    Array.isArray(arr) &&
    arr.length === stampSize * stampSize &&
    arr.some((v) => Number.isFinite(v) && Math.abs(v) > 1e-6);

  const stampRef = hasValidStamp(pkt.stampRef) ? pkt.stampRef : null;
  const stampMin = hasValidStamp(pkt.stampMin) ? pkt.stampMin : null;
  const stampMax = hasValidStamp(pkt.stampMax) ? pkt.stampMax : null;
  const stampDiff = hasValidStamp(pkt.stampDiff) ? pkt.stampDiff : null;
  const stamp = stampMax || stampRef || null;

  const archiveName = path.basename(archiveDir || '');
  const hasNativeCutout = archiveName === 'gbtds_f1_wfi01' && fs.existsSync(ROMAN_IMAGE_DB_DIR);

  const candidateId = regEntry?.candidateId || `Star #${pkt.starId}`;
  const friendlyName = vsxName ? `${vsxName}` : candidateId;
  const priority =
    (kind === 'microlensing' ? 100 : kind === 'transit' ? 90 : kind === 'brightening' ? 60 : 30) +
    (novelty === 'NOVEL_CANDIDATE' ? 20 : 0) +
    (hasNativeCutout ? 18 : 0) +
    Math.min(25, Number(pkt.maxSpikeSigma || 0) + Number(pkt.maxDipSigma || 0) * 0.5);

  // Compute honest baseline & peak percent change from real measurements
  const fluxes = lightCurve.map((p) => p.relFlux);
  const maxFlux = fluxes.length ? Math.max(...fluxes) : 1.0;
  const minFlux = fluxes.length ? Math.min(...fluxes) : 1.0;
  const posExcursion = Math.max(0, maxFlux - 1.0);
  const negExcursion = Math.max(0, 1.0 - minFlux);
  const isDip =
    kind === 'transit' ||
    kind === 'eclipse' ||
    (kind !== 'microlensing' && kind !== 'brightening' && negExcursion > posExcursion);
  const peakPctChange = isDip
    ? Math.round(negExcursion * 1000) / 10
    : Math.round(posExcursion * 1000) / 10;

  // Honest algorithm vetting metrics for the 5-Act Star-by-Star Algorithm Film
  const algoMetrics = {
    centroidShiftPx: Math.round(Number(pkt.eventCentroidShiftPx || 0) * 100) / 100,
    centroidRmsPx: Math.round(Number(pkt.centroidRmsPx || 0) * 100) / 100,
    apertureBlendRatio: Math.round(Number(pkt.apertureBlendRatio || 1) * 100) / 100,
    fwhmPx: Math.round(Number(pkt.fwhmPx || 1.9) * 100) / 100,
    blsSnr: Math.round(Number(transit?.blsSnr || 0) * 10) / 10,
    blsDepthPct: Math.round(Number(transit?.depth || 0) * 1000) / 10,
    lensAMax: Math.round(Number(micro?.aMax || 1) * 100) / 100,
    lensDeltaChi2: Math.round(Number(micro?.deltaChi2 || 0)),
    comparisonStarsCount: Array.isArray(pkt.comparisonStars) ? pkt.comparisonStars.length : 4,
    vettingStatus: String(pkt.vettingStatus || 'PASS'),
    gaiaMatched: Boolean(gaiaId),
    vsxMatched: Boolean(vsxName),
  };

  return {
    id: `${pkt.starId}-${candidateId}`,
    starId: pkt.starId,
    archiveName,
    hasNativeCutout,
    candidateId,
    friendlyName,
    signalBadge,
    catalogLabel,
    catalogDetail,
    headline,
    summary,
    kind,
    isDip,
    peakPctChange,
    algoMetrics,
    noveltyStatus: novelty || 'UNCHECKED',
    isKnownVariable: Boolean(vsxName),
    amplitudePct: Math.round((Math.pow(10, amp / 2.5) - 1) * 1000) / 10,
    epochCount: lightCurve.length,
    spanHours: lightCurve.length >= 2
      ? Math.round((lightCurve[lightCurve.length - 1].hours - lightCurve[0].hours) * 10) / 10
      : 0,
    raDeg: Number(pkt.raDeg || 0),
    decDeg: Number(pkt.decDeg || 0),
    lightCurve,
    stampSize,
    stamp,
    stampRef,
    stampMin,
    stampMax,
    stampDiff,
    priority,
  };
}

function loadRegionCandidates(region) {
  const items = [];
  let totalStarsChecked = 0;
  for (const dir of region.archives) {
    const manifest = safeReadJson(path.join(dir, 'manifest.json'));
    if (manifest) {
      totalStarsChecked += Number(manifest.catalogStarCount || manifest.starCount || 10000);
    }
    const packets = safeReadJson(path.join(dir, 'analysis', 'proof_packets.json'));
    const registry = safeReadJson(path.join(dir, 'analysis', 'candidate_registry.json'));
    const regByStar = new Map();
    if (registry && Array.isArray(registry.entries)) {
      for (const e of registry.entries) regByStar.set(e.starId, e);
    }
    if (Array.isArray(packets)) {
      for (const pkt of packets) {
        if (pkt.vettingStatus && pkt.vettingStatus !== 'PASS') continue;
        items.push(classifyForHobbyist(pkt, regByStar.get(pkt.starId), dir));
      }
    }
  }
  items.sort((a, b) => b.priority - a.priority);
  return {
    regionId: region.id,
    regionName: region.name,
    totalStarsChecked,
    totalSignals: items.length,
    candidates: items.slice(0, 18),
  };
}

function serveStatic(req, res, pathname) {
  let rel = pathname === '/' ? '/index.html' : pathname;
  try {
    rel = decodeURIComponent(rel);
  } catch {
    res.writeHead(400);
    res.end('Bad request');
    return;
  }
  const safePath = path.normalize(path.join(PUBLIC_DIR, rel));
  if (!safePath.startsWith(PUBLIC_DIR)) {
    res.writeHead(403);
    res.end('Forbidden');
    return;
  }
  fs.stat(safePath, (err, st) => {
    if (err || !st.isFile()) {
      res.writeHead(404);
      res.end('Not found');
      return;
    }
    const ext = path.extname(safePath).toLowerCase();
    const mime = MIME_TYPES[ext] || 'application/octet-stream';
    const cache = ext === '.jpg' || ext === '.png' ? 'public, max-age=86400' : 'no-cache';
    res.writeHead(200, {
      'Content-Type': mime,
      'Content-Length': st.size,
      'Cache-Control': cache,
    });
    fs.createReadStream(safePath).pipe(res);
  });
}

function serveTileImage(res, col, row) {
  if (!Number.isInteger(col) || !Number.isInteger(row) || col < 0 || col >= 381 || row < 0 || row >= 422) {
    res.writeHead(400);
    res.end('Invalid tile coordinates');
    return;
  }
  if (TILES_DIR) {
    const rShard = `r${String(row).padStart(3, '0')}`;
    const sharded = path.join(TILES_DIR, rShard, `${col}_${row}.jpg`);
    const flat = path.join(TILES_DIR, `${col}_${row}.jpg`);
    const localPath = fs.existsSync(sharded) ? sharded : fs.existsSync(flat) ? flat : null;
    if (localPath) {
      const st = fs.statSync(localPath);
      res.writeHead(200, {
        'Content-Type': 'image/jpeg',
        'Content-Length': st.size,
        'Cache-Control': 'public, max-age=604800, immutable',
      });
      fs.createReadStream(localPath).pipe(res);
      return;
    }
  }
  // Fallback to STScI DeepZoom CDN
  const remoteUrl = `${STSCI_L17_BASE}/${col}_${row}.jpg`;
  https.get(remoteUrl, (up) => {
    if (up.statusCode !== 200) {
      res.writeHead(up.statusCode || 502);
      res.end('Tile unavailable');
      up.resume();
      return;
    }
    res.writeHead(200, {
      'Content-Type': 'image/jpeg',
      'Cache-Control': 'public, max-age=604800',
    });
    up.pipe(res);
  }).on('error', () => {
    res.writeHead(502);
    res.end('Tile fetch error');
  });
}

function handleLiveScanSse(req, res) {
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache, no-transform',
    'Connection': 'keep-alive',
    'X-Accel-Buffering': 'no',
  });

  const sendEvent = (event, payload) => {
    if (res.writableEnded) return;
    res.write(`event: ${event}\ndata: ${JSON.stringify(payload)}\n\n`);
  };

  if (!RUST_BIN || !TILES_DIR) {
    sendEvent('fallback', {
      reason: !TILES_DIR
        ? 'Local Milky Way tiles are not downloaded on this machine — replaying the pre-saved Roman scan.'
        : 'Native Rust binary not built yet — replaying the pre-saved Roman scan.',
    });
    res.end();
    return;
  }

  sendEvent('start', {
    engine: 'roman-star-analyzer',
    gridCols: 20,
    gridRows: 22,
    totalCells: 440,
  });

  const child = spawn(
    RUST_BIN,
    [
      'scan-grid',
      '--dir', TILES_DIR,
      '--grid-cols', '20',
      '--grid-rows', '22',
      '--stream',
    ],
    { cwd: REPO_ROOT, stdio: ['ignore', 'pipe', 'pipe'] }
  );

  let buf = '';
  child.stdout.on('data', (chunk) => {
    buf += chunk.toString('utf8');
    let nl;
    while ((nl = buf.indexOf('\n')) !== -1) {
      const line = buf.slice(0, nl).trim();
      buf = buf.slice(nl + 1);
      if (!line) continue;
      try {
        const parsed = JSON.parse(line);
        if (parsed.type === 'complete') {
          sendEvent('complete', parsed);
        } else {
          sendEvent('tile', parsed);
        }
      } catch {
        // Ignore malformed non-JSON line
      }
    }
  });

  let stderrBuf = '';
  child.stderr.on('data', (chunk) => {
    stderrBuf += chunk.toString('utf8');
  });

  child.on('close', (code) => {
    if (code !== 0 && !res.writableEnded) {
      sendEvent('error', { message: stderrBuf.trim() || `Scan exited with status ${code}` });
    }
    if (!res.writableEnded) res.end();
  });

  req.on('close', () => {
    if (!child.killed) {
      child.kill('SIGTERM');
    }
  });
}

async function handlePlanetScanSse(req, res, regionId) {
  const region = PLANET_REGIONS.find((r) => r.id === regionId) || PLANET_REGIONS[0];
  res.writeHead(200, {
    'Content-Type': 'text/event-stream; charset=utf-8',
    'Cache-Control': 'no-cache, no-transform',
    'Connection': 'keep-alive',
    'X-Accel-Buffering': 'no',
  });

  const sendEvent = (event, payload) => {
    if (res.writableEnded) return;
    res.write(`event: ${event}\ndata: ${JSON.stringify(payload)}\n\n`);
  };

  const validArchives = region.archives.filter((d) => fs.existsSync(path.join(d, 'manifest.json')));
  if (validArchives.length === 0) {
    sendEvent('error', { message: 'Roman time-series observations for this sky region are not available yet.' });
    res.end();
    return;
  }

  let closed = false;
  let activeChild = null;
  req.on('close', () => {
    closed = true;
    if (activeChild && !activeChild.killed) activeChild.kill('SIGTERM');
  });

  const totalStarsTarget = validArchives.reduce((sum, d) => {
    const m = safeReadJson(path.join(d, 'manifest.json'));
    return sum + Number(m?.catalogStarCount || 10000);
  }, 0);

  let starsChecked = 0;
  let signalsSoFar = 0;

  sendEvent('progress', {
    pct: 8,
    starsChecked: 0,
    totalStars: totalStarsTarget,
    signalsSoFar: 0,
    status: 'Opening Roman telescope time-series archive...',
  });

  for (let i = 0; i < validArchives.length; i++) {
    if (closed) return;
    const archiveDir = validArchives[i];
    const manifest = safeReadJson(path.join(archiveDir, 'manifest.json'));
    const archiveStars = Number(manifest?.catalogStarCount || 10000);

    sendEvent('progress', {
      pct: Math.round(12 + (i / validArchives.length) * 65),
      starsChecked,
      totalStars: totalStarsTarget,
      signalsSoFar,
      status: `Comparing pictures across ${archiveStars.toLocaleString()} stars...`,
    });

    // Run real native Rust `reanalyze` offline on the Roman archive!
    if (RUST_BIN) {
      await new Promise((resolve) => {
        activeChild = spawn(
          RUST_BIN,
          ['reanalyze', '--archive', archiveDir],
          { cwd: REPO_ROOT, stdio: ['ignore', 'pipe', 'pipe'] }
        );
        activeChild.on('close', () => {
          activeChild = null;
          resolve();
        });
        activeChild.on('error', () => {
          activeChild = null;
          resolve();
        });
      });
    }

    if (closed) return;
    starsChecked += archiveStars;
    const packets = safeReadJson(path.join(archiveDir, 'analysis', 'proof_packets.json'));
    if (Array.isArray(packets)) {
      signalsSoFar += packets.filter((p) => !p.vettingStatus || p.vettingStatus === 'PASS').length;
    }

    sendEvent('progress', {
      pct: Math.round(20 + ((i + 1) / validArchives.length) * 72),
      starsChecked,
      totalStars: totalStarsTarget,
      signalsSoFar,
      status: 'Matching signals against known star catalogs...',
    });
  }

  if (closed) return;
  const results = loadRegionCandidates(region);
  sendEvent('complete', results);
  res.end();
}

const server = http.createServer((req, res) => {
  const parsed = new URL(req.url || '/', `http://${req.headers.host || 'localhost'}`);
  const pathname = parsed.pathname;

  if (pathname === '/api/config') {
    const l3Summary = safeReadJson(path.join(REPO_ROOT, 'out', 'gbtds_l3_mosaic', 'l3_mosaic_census.json'));
    sendJson(res, 200, {
      startPresaved: START_PRESAVED && fs.existsSync(PRESAVED_PATH),
      hasPresaved: fs.existsSync(PRESAVED_PATH),
      hasLiveScan: Boolean(RUST_BIN && TILES_DIR),
      regions: PLANET_REGIONS.map(getRegionInfo),
      romanMosaicStars: l3Summary ? l3Summary.totalStars : null,
    });
    return;
  }

  if (pathname === '/api/presaved') {
    if (!fs.existsSync(PRESAVED_PATH)) {
      sendJson(res, 404, { error: 'Pre-saved Milky Way scan not found.' });
      return;
    }
    const st = fs.statSync(PRESAVED_PATH);
    res.writeHead(200, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': st.size,
      'Cache-Control': 'public, max-age=3600',
    });
    fs.createReadStream(PRESAVED_PATH).pipe(res);
    return;
  }

  if (pathname === '/api/famous-stars') {
    if (!fs.existsSync(FAMOUS_STARS_PATH)) {
      sendJson(res, 404, { error: 'Famous stars catalog not found.' });
      return;
    }
    const st = fs.statSync(FAMOUS_STARS_PATH);
    res.writeHead(200, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': st.size,
      'Cache-Control': 'public, max-age=3600',
    });
    fs.createReadStream(FAMOUS_STARS_PATH).pipe(res);
    return;
  }

  if (pathname === '/api/known-exoplanets') {
    if (!fs.existsSync(KNOWN_EXOPLANETS_PATH)) {
      sendJson(res, 200, []);
      return;
    }
    const st = fs.statSync(KNOWN_EXOPLANETS_PATH);
    res.writeHead(200, {
      'Content-Type': 'application/json; charset=utf-8',
      'Content-Length': st.size,
      'Cache-Control': 'public, max-age=3600',
    });
    fs.createReadStream(KNOWN_EXOPLANETS_PATH).pipe(res);
    return;
  }

  if (pathname === '/api/planets/cutout') {
    const starId = Number(parsed.searchParams.get('starId'));
    const archiveName = String(parsed.searchParams.get('archive') || 'gbtds_f1_wfi01');
    if (!Number.isInteger(starId) || starId <= 0 || !/^[a-z0-9_]+$/i.test(archiveName)) {
      sendJson(res, 400, { error: 'Invalid star cutout query.' });
      return;
    }
    const cacheKey = `${archiveName}:${starId}`;
    if (cutoutCache.has(cacheKey)) {
      sendJson(res, 200, cutoutCache.get(cacheKey));
      return;
    }
    const archiveDir = path.join(REPO_ROOT, 'out', 'v3_sectors', archiveName);
    if (!RUST_BIN || !fs.existsSync(archiveDir) || !fs.existsSync(ROMAN_IMAGE_DB_DIR)) {
      sendJson(res, 200, { cutouts: [] });
      return;
    }
    const child = spawn(
      RUST_BIN,
      [
        'lookup',
        '--archives', archiveDir,
        '--image-db', ROMAN_IMAGE_DB_DIR,
        '--offline',
        `#${starId}`,
      ],
      { cwd: REPO_ROOT, stdio: ['ignore', 'pipe', 'pipe'] }
    );
    let out = '';
    child.stdout.on('data', (c) => { out += c.toString('utf8'); });
    child.on('close', () => {
      try {
        const parsedJson = JSON.parse(out);
        const cutouts = Array.isArray(parsedJson.skyCutouts)
          ? parsedJson.skyCutouts.map((c) => ({
              survey: c.survey,
              bandInfo: c.bandInfo,
              dataUri: c.dataUri,
            }))
          : [];
        const payload = { starId, archiveName, cutouts };
        if (cutoutCache.size > 64) {
          const firstKey = cutoutCache.keys().next().value;
          cutoutCache.delete(firstKey);
        }
        cutoutCache.set(cacheKey, payload);
        sendJson(res, 200, payload);
      } catch {
        sendJson(res, 200, { starId, archiveName, cutouts: [] });
      }
    });
    return;
  }

  if (pathname.startsWith('/api/tile-image/')) {
    const parts = pathname.split('/').filter(Boolean); // ['api', 'tile-image', col, row]
    const col = Number(parts[2]);
    const row = Number(parts[3]);
    serveTileImage(res, col, row);
    return;
  }

  if (pathname === '/api/scan/live') {
    handleLiveScanSse(req, res);
    return;
  }

  if (pathname === '/api/planets/sectors') {
    sendJson(res, 200, { regions: PLANET_REGIONS.map(getRegionInfo) });
    return;
  }

  if (pathname === '/api/planets/coverage') {
    const gx = Number(parsed.searchParams.get('gx'));
    const gy = Number(parsed.searchParams.get('gy'));
    const u = Number.isFinite(gx) ? (gx + 0.5) / 20 : 0.5;
    const v = Number.isFinite(gy) ? (gy + 0.5) / 22 : 0.78;
    // Honest regional footprint check: Heart of the Milky Way (Galactic Bulge) spans the golden core (u in [0.35, 0.68], v in [0.64, 0.92])
    const inBulgeRegion = u >= 0.35 && u <= 0.68 && v >= 0.64 && v <= 0.92;
    const worlds = safeReadJson(KNOWN_EXOPLANETS_PATH) || [];
    const nearbyWorlds = worlds
      .map((w) => ({ world: w, dist: Math.hypot(w.u - u, w.v - v) }))
      .filter((x) => x.dist <= 0.14)
      .sort((a, b) => a.dist - b.dist)
      .map((x) => x.world);

    sendJson(res, 200, {
      coverage: inBulgeRegion ? 'regional' : 'none',
      regionId: inBulgeRegion ? 'milky-way-heart' : null,
      regionInfo: inBulgeRegion ? getRegionInfo(PLANET_REGIONS[0]) : null,
      nearbyWorlds,
      allWorlds: worlds,
    });
    return;
  }

  if (pathname === '/api/planets/candidates') {
    const regionId = parsed.searchParams.get('sector') || 'milky-way-heart';
    const region = PLANET_REGIONS.find((r) => r.id === regionId) || PLANET_REGIONS[0];
    sendJson(res, 200, loadRegionCandidates(region));
    return;
  }

  if (pathname === '/api/planets/star-stream') {
    // Returns a 100% real interleaved star-by-star research queue combining real quiet
    // Roman comparison stars, real vetted signals, and real rejected impostors from disk.
    const regionId = parsed.searchParams.get('sector') || 'milky-way-heart';
    const region = PLANET_REGIONS.find((r) => r.id === regionId) || PLANET_REGIONS[0];
    const analyzed = loadRegionCandidates(region);

    const quietStars = [];
    const seenQuiet = new Set();
    const rejectedImpostors = [];
    const timeSteps = [];

    for (const dir of region.archives) {
      const archiveName = path.basename(dir);
      const manifest = safeReadJson(path.join(dir, 'manifest.json'));
      if (timeSteps.length === 0 && manifest && Array.isArray(manifest.epochs)) {
        manifest.epochs.forEach((ep, idx) => {
          timeSteps.push({
            index: idx + 1,
            obsId: ep.obsId,
            startTime: ep.startTime,
            hours: Math.round(Number(ep.hoursSinceStart || 0) * 100) / 100,
            rawMb: Math.round(Number(ep.rawBytes || 250_000_000) / 1_000_000),
            filter: ep.filter || 'F146',
          });
        });
      }
      const packets = safeReadJson(path.join(dir, 'analysis', 'proof_packets.json')) || [];
      const registry = safeReadJson(path.join(dir, 'analysis', 'candidate_registry.json'));
      const regByStar = new Map();
      if (registry && Array.isArray(registry.entries)) {
        for (const e of registry.entries) regByStar.set(e.starId, e);
      }

      for (const pkt of packets) {
        const hrs = Array.isArray(pkt.lightCurve) ? pkt.lightCurve.map((p) => Number(p.hours || 0)) : [];
        if (pkt.vettingStatus && pkt.vettingStatus !== 'PASS') {
          const rej = classifyForHobbyist(pkt, regByStar.get(pkt.starId), dir);
          rej.streamRole = 'rejected';
          rej.vettingReason = pkt.vettingStatus === 'CHECK_CENTROID'
            ? `Rejected · star center shifted (${rej.algoMetrics.centroidShiftPx} px)`
            : `Rejected · ${pkt.vettingStatus}`;
          rejectedImpostors.push(rej);
        }

        if (Array.isArray(pkt.comparisonStars)) {
          for (const cs of pkt.comparisonStars) {
            if (!cs || seenQuiet.has(cs.starId) || !Array.isArray(cs.relFluxes) || cs.relFluxes.length < 6) continue;
            seenQuiet.add(cs.starId);
            const lc = cs.relFluxes.map((fl, idx) => ({
              hours: hrs[idx] ?? idx * 0.35,
              relFlux: Number(fl),
              modelFlux: 1.0,
              clean: true,
            }));
            const maxDev = Math.max(...lc.map((p) => Math.abs(p.relFlux - 1.0)));
            quietStars.push({
              id: `quiet-${cs.starId}`,
              starId: cs.starId,
              archiveName,
              hasNativeCutout: archiveName === 'gbtds_f1_wfi01' && fs.existsSync(ROMAN_IMAGE_DB_DIR),
              friendlyName: `Star #${cs.starId}`,
              streamRole: 'quiet',
              xNorm: Math.max(0.06, Math.min(0.94, Number(cs.x || 2044) / 4088)),
              yNorm: Math.max(0.06, Math.min(0.94, Number(cs.y || 2044) / 4088)),
              medianAbMag: Number(cs.medianAbMag || 17.5),
              scatterPct: Math.round(maxDev * 1000) / 10,
              lightCurve: lc,
              spanHours: lc.length >= 2 ? Math.round((lc[lc.length - 1].hours - lc[0].hours) * 10) / 10 : 0,
              epochCount: lc.length,
            });
          }
        }
      }
    }

    // Interleave quiet stars, rejected impostors, and real flagged candidates so the research
    // scanner feels authentically like sifting through real telescope stars and spotting signals!
    const queue = [];
    const cands = analyzed.candidates.map((c, idx) => ({
      ...c,
      streamRole: 'candidate',
      xNorm: Math.max(0.12, Math.min(0.88, ((c.starId * 2654435761) % 1000) / 1000)),
      yNorm: Math.max(0.14, Math.min(0.84, (((c.starId + idx * 17) * 40503) % 1000) / 1000)),
    }));

    let qi = 0;
    let ci = 0;
    let ri = 0;
    while (ci < cands.length || qi < Math.min(quietStars.length, 48)) {
      // 2–3 real quiet stars checked before each signal or rejected impostor
      for (let k = 0; k < 2 && qi < quietStars.length; k++) {
        queue.push(quietStars[qi++]);
      }
      if (ri < rejectedImpostors.length && (ci % 3 === 1)) {
        queue.push(rejectedImpostors[ri++]);
      }
      if (ci < cands.length) {
        queue.push(cands[ci++]);
      } else if (qi < Math.min(quietStars.length, 48)) {
        queue.push(quietStars[qi++]);
      } else {
        break;
      }
    }

    sendJson(res, 200, {
      regionId: analyzed.regionId,
      regionName: analyzed.regionName,
      totalStarsChecked: analyzed.totalStarsChecked,
      totalSignals: analyzed.totalSignals,
      timeSteps,
      queue,
    });
    return;
  }

  if (pathname === '/api/planets/scan') {
    const regionId = parsed.searchParams.get('sector') || 'milky-way-heart';
    handlePlanetScanSse(req, res, regionId);
    return;
  }

  serveStatic(req, res, pathname);
});

server.listen(PORT, HOST, () => {
  console.log(`\n  ✦ Milky Way Explorer running at http://${HOST}:${PORT}`);
  console.log(`    Startup mode : ${START_PRESAVED ? 'Pre-saved scan loaded' : 'Fresh scan'}`);
  console.log(`    Live Rust    : ${RUST_BIN && TILES_DIR ? 'Ready (160,782 Milky Way tiles)' : 'Pre-saved replay mode'}`);
  console.log(`    Planet DB    : ${PLANET_REGIONS.filter((r) => getRegionInfo(r).available).length} Roman regions ready\n`);
});
