import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_CATALOG_PATH = path.resolve(__dirname, '..', 'inventory', 'discovery_catalog_ids.json');

export const GROUP_GLOBAL_PREFIX = {
  planet_or_lens: 'Planet',
  solar_system_mover: 'Asteroid',
  explosion_transient: 'Transient',
  stellar_flare: 'Flare',
  eclipsing_binary: 'Binary',
  pulsating_rotating_variable: 'Variable',
  unexplained_signal: 'Signal',
};

export function formatShortSectorTag(sectorId, detFallback = '') {
  const s = String(sectorId || '').trim();
  const gb = s.match(/^gbtds_f(\d+)_(wfi\d+)$/i);
  if (gb) return `F${gb[1]}/${gb[2].toUpperCase()}`;
  const lm = s.match(/^lmc_\d+_(wfi\d+)$/i);
  if (lm) return `LMC/${lm[1].toUpperCase()}`;
  if (detFallback) return String(detFallback).toUpperCase();
  return s || 'WFI';
}

export function createDiscoveryCatalogResolver(catalogPath = DEFAULT_CATALOG_PATH) {
  let raw = null;
  try {
    if (fs.existsSync(catalogPath)) {
      raw = JSON.parse(fs.readFileSync(catalogPath, 'utf8'));
    }
  } catch {
    raw = null;
  }

  const staticEntries = raw && typeof raw.entries === 'object' && raw.entries ? raw.entries : {};
  const nextByGroup = {
    planet_or_lens: 1,
    solar_system_mover: 1,
    explosion_transient: 1,
    stellar_flare: 1,
    eclipsing_binary: 1,
    pulsating_rotating_variable: 1,
    unexplained_signal: 1,
    ...(raw?.nextNumberByGroup || {}),
  };
  const dynamicAssigned = new Map();

  function resolve({
    id,
    group = 'unexplained_signal',
    sectorId = '',
    detLabel = '',
    officialId = null,
    officialSource = null,
    officialSepArcsec = null,
    discoveredAt = null,
  }) {
    const key = String(id || '').trim();
    const grp = group in GROUP_GLOBAL_PREFIX ? group : 'unexplained_signal';
    const prefix = GROUP_GLOBAL_PREFIX[grp] || 'Signal';

    let base = key ? staticEntries[key] : null;
    if (!base && key && dynamicAssigned.has(key)) {
      base = dynamicAssigned.get(key);
    }
    if (!base) {
      const num = Number(nextByGroup[grp] || 1);
      nextByGroup[grp] = num + 1;
      base = {
        group: grp,
        number: num,
        globalId: `${prefix} #${num}`,
        discoveredAt: discoveredAt || null,
      };
      if (key) dynamicAssigned.set(key, base);
    }

    const globalId = base.globalId || `${prefix} #${base.number}`;
    const effOfficialId = (typeof officialId === 'string' && officialId.trim())
      ? officialId.trim()
      : (typeof base.officialId === 'string' && base.officialId.trim() ? base.officialId.trim() : null);
    const effOfficialSource = effOfficialId
      ? (officialSource || base.officialSource || (effOfficialId.startsWith('Gaia ') ? 'Gaia DR3' : 'Official Catalog'))
      : null;
    const effSep = Number.isFinite(officialSepArcsec)
      ? officialSepArcsec
      : (Number.isFinite(base.officialSepArcsec) ? base.officialSepArcsec : null);

    const locTag = detLabel || formatShortSectorTag(sectorId);
    const displayName = effOfficialId
      ? `${globalId} · ${effOfficialId}`
      : `${globalId} (${locTag})`;

    let shortSkyName;
    if (effOfficialId) {
      shortSkyName = /^Gaia\s+DR\d/i.test(effOfficialId)
        ? `${globalId} · Gaia`
        : `${globalId} · ${effOfficialId.length > 16 ? `${effOfficialId.slice(0, 15)}…` : effOfficialId}`;
    } else {
      shortSkyName = `${globalId} (${locTag})`;
    }

    const catalogLabel = effOfficialId
      ? `${effOfficialSource ? `${effOfficialSource}: ` : ''}${effOfficialId}${Number.isFinite(effSep) ? ` (${effSep.toFixed(2)}")` : ''}`
      : null;

    return {
      globalId,
      globalNumber: Number(base.number || 0),
      discoveredAt: base.discoveredAt || discoveredAt || null,
      officialId: effOfficialId,
      officialSource: effOfficialSource,
      officialSepArcsec: effSep,
      displayName,
      shortSkyName,
      catalogLabel,
    };
  }

  return { resolve };
}
