import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
  discoverPlanetRegions,
  classifyForHobbyist,
  getRegionInfo,
  server,
} from './server.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');

test('discoverPlanetRegions discovers all committed contribution shards without local out/', () => {
  const regions = discoverPlanetRegions(REPO_ROOT);
  const byId = new Map(regions.map((r) => [r.id, getRegionInfo(r)]));
  const bulge = byId.get('milky-way-heart');
  const lmc = byId.get('lmc');

  assert.ok(bulge?.available, 'Galactic Bulge region should be available from contributions/');
  assert.ok(lmc?.available, 'LMC region should be available from contributions/');
  assert.ok(bulge.archiveCount >= 16, `Expected >=16 Bulge sectors, got ${bulge.archiveCount}`);
  assert.ok(lmc.archiveCount >= 9, `Expected >=9 LMC sectors, got ${lmc.archiveCount}`);
  assert.ok(bulge.totalStars >= 160000, `Expected >=160k Bulge stars, got ${bulge.totalStars}`);
  assert.ok(lmc.totalStars >= 90000, `Expected >=90k LMC stars, got ${lmc.totalStars}`);
});

test('classifyForHobbyist enforces scientific honesty vetoes', () => {
  const basePkt = {
    starId: 42,
    classification: 'transit_candidate',
    vettingStatus: 'PASS',
    maxDipSigma: 6.2,
    maxSpikeSigma: 1.1,
    amplitudeMag: 0.04,
    lightCurve: [
      { hours: 0, relFlux: 1.0, dqClean: true },
      { hours: 1, relFlux: 1.0, dqClean: true },
      { hours: 2, relFlux: 0.99, dqClean: true },
      { hours: 3, relFlux: 0.99, dqClean: true },
      { hours: 4, relFlux: 1.0, dqClean: true },
      { hours: 5, relFlux: 0.99, dqClean: true },
      { hours: 6, relFlux: 0.99, dqClean: true },
    ],
    planetAnalysis: {
      transit: {
        regime: 'sub_neptune',
        periodHr: 3.0,
        validInTransit: 4,
        blsSnr: 8.5,
        depth: 0.01,
      },
      microlensing: null,
    },
  };

  // 1. Clean vetted periodic transit -> planet candidate
  const ok = classifyForHobbyist(basePkt, null, 'contributions/gbtds_f1_wfi03/kkollsga');
  assert.equal(ok.isPlanetCandidate, true);
  assert.equal(ok.kind, 'transit');

  // 2. EPOCH_SYSTEMATIC / BLENDED_BINARY / CHECK_CENTROID -> never planet candidate
  for (const veto of ['EPOCH_SYSTEMATIC', 'BLENDED_BINARY', 'CHECK_CENTROID']) {
    const res = classifyForHobbyist({ ...basePkt, vettingStatus: veto }, null, 'x');
    assert.equal(res.isPlanetCandidate, false, `${veto} must not be promoted`);
  }

  // 3. Known Gaia DR3 VARIABLE -> known_system_redetected, never planet candidate
  const gaiaVar = classifyForHobbyist(
    basePkt,
    { gaiaDr3: { sourceId: '123456', sepArcsec: 0.1, photVariableFlag: 'VARIABLE' } },
    'x'
  );
  assert.equal(gaiaVar.isPlanetCandidate, false);
  assert.equal(gaiaVar.detectionTier, 'known_system_redetected');

  // 4. Smooth single-lens microlensing without anomaly -> never planet candidate
  const smoothLens = classifyForHobbyist(
    {
      ...basePkt,
      classification: 'microlensing_candidate',
      maxDipSigma: 0.8,
      maxSpikeSigma: 12.0,
      planetAnalysis: {
        transit: null,
        microlensing: { aMax: 1.5, deltaChi2: 120, outsideChi2Red: 0.9, anomalyDurationHr: null },
      },
    },
    null,
    'x'
  );
  assert.equal(smoothLens.isPlanetCandidate, false);
  assert.equal(smoothLens.kind, 'microlensing');
});

test('frontend and server source have zero broken symbols or hardcoded developer paths', () => {
  const appJs = fs.readFileSync(path.join(__dirname, 'public', 'app.js'), 'utf8');
  const theaterJs = fs.readFileSync(path.join(__dirname, 'public', 'theater.js'), 'utf8');
  const serverMjs = fs.readFileSync(path.join(__dirname, 'server.mjs'), 'utf8');

  assert.equal(appJs.includes('showSkyCaption'), false, 'app.js must not call undefined showSkyCaption');
  assert.equal(appJs.includes('|| 20000'), false, 'app.js must not fabricate 20,000 stars');
  assert.equal(theaterJs.includes('|| 20000'), false, 'theater.js must not fabricate 20,000 stars');
  assert.equal(
    serverMjs.includes('/Volumes/EksternalHome'),
    false,
    'server.mjs must not hardcode developer-specific paths'
  );
});

test('HTTP endpoints serve discovered regions and validate scan-tile input', async (t) => {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise((resolve) => server.close(resolve)));

  const addr = server.address();
  const baseUrl = `http://127.0.0.1:${addr.port}`;

  const cfgRes = await fetch(`${baseUrl}/api/config`);
  assert.equal(cfgRes.status, 200);
  const cfg = await cfgRes.json();
  assert.ok(Array.isArray(cfg.regions) && cfg.regions.length >= 2);
  assert.ok(Array.isArray(cfg.availableArchives) && cfg.availableArchives.length >= 25);

  const secRes = await fetch(`${baseUrl}/api/planets/sectors`);
  assert.equal(secRes.status, 200);
  const sec = await secRes.json();
  assert.ok(sec.regions.every((r) => r.available && r.totalStars > 0));

  const badTile = await fetch(`${baseUrl}/api/planets/scan-tile`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ gx: 99, gy: 99 }),
  });
  assert.equal(badTile.status, 400);

  const singleEpoch = await fetch(`${baseUrl}/api/planets/scan-tile`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ gx: 1, gy: 1, stars: 500 }),
  });
  assert.equal(singleEpoch.status, 200);
  const singleData = await singleEpoch.json();
  assert.equal(singleData.tile.status, 'checked_single_epoch');
  assert.equal(singleData.tile.candidatesFound, 0);
});
