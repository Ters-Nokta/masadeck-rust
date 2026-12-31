// Ayarlar (config.json), durum (state.json) ve şifreli anahtarlar (secrets.json, Windows DPAPI).
import fs from 'node:fs'; import path from 'node:path'; import { fileURLToPath } from 'node:url';
import { call } from './bridge.js';
export const ROOT = path.resolve(fileURLToPath(new URL('..', import.meta.url)));
export const DATA = process.env.MASADECK_DATA || path.join(ROOT, 'data');
fs.mkdirSync(DATA, { recursive: true });
const file = n => path.join(DATA, n);
function read(n, d) {
  for (const f of [file(n), file(n + '.bak')]) try { return { ...d, ...JSON.parse(fs.readFileSync(f, 'utf8')) }; } catch (e) { if (e.code !== 'ENOENT') console.error(`${f} okunamadı, yedeğe bakılıyor: ${e.message}`); }
  return structuredClone(d);
}
function write(n, o) { const f = file(n), t = f + '.tmp'; fs.writeFileSync(t, JSON.stringify(o, null, 1), { mode: 0o600 }); if (fs.existsSync(f)) fs.copyFileSync(f, f + '.bak'); fs.renameSync(t, f); }
const k = (type, x, y, w, h, o) => ({ id: type.replace(/\W/g, '') + x + y, type, x, y, w, h, ...(o ? { o } : {}) });
const START = [
  { id: 'ana', name: 'Ana', widgets: [k('clock', 0, 0, 4, 2), k('weather', 4, 0, 3, 2), k('media', 7, 0, 5, 2), k('shortcuts', 0, 2, 6, 3), k('gauge', 6, 2, 2, 2, { m: 'cpu' }), k('gauge', 8, 2, 2, 2, { m: 'gpu' }), k('volume', 11, 2, 1, 4), k('stat', 10, 2, 1, 2, { m: 'mem' }), k('spectrum', 6, 4, 5, 2), k('pagebuttons', 0, 5, 6, 1)] },
  { id: 'sis', name: 'Sistem', widgets: [k('chart', 0, 0, 5, 2, { m: 'cpu', m2: 'gpu' }), k('gpu', 5, 0, 4, 3), k('meters', 9, 0, 3, 4), k('chart', 0, 2, 5, 2, { m: 'down', m2: 'up' }), k('topprocs', 5, 3, 4, 3), k('cores', 0, 4, 5, 2), k('stat', 9, 4, 3, 2, { m: 'ping' })] },
  { id: 'ses', name: 'Ses', widgets: [k('audio-mixer', 0, 0, 5, 6), k('audio-outputs', 5, 0, 4, 3), k('microphone', 9, 0, 3, 2), k('panic-mute', 9, 2, 3, 2), k('spectrum', 5, 3, 4, 3), k('audio-meter', 9, 4, 3, 2)] },
  { id: 'kod', name: 'Kod', widgets: [k('sessions', 0, 0, 6, 4), k('quotas', 6, 0, 3, 2), k('pomodoro', 9, 0, 3, 2), k('github-stars', 6, 2, 3, 2), k('checklist', 9, 2, 3, 4), k('script-pad', 0, 4, 6, 2), k('hackernews', 6, 4, 3, 2)] },
];
export const config = read('config.json', { port: 8787, lanPort: 8788, lan: false, place: { name: 'İstanbul', lat: 41.01, lon: 28.95 }, theme: 'gece', accent: '#9b7bff', shift: true, ping: '1.1.1.1', lhm: '', ignore: '', pages: START, devices: [], rules: [], scenes: [], integ: {} });
export const state = read('state.json', { kv: {}, push: {}, inbox: [], focus: {}, ctime: {}, aprof: [], alias: {}, play: {}, notes: {}, scripts: {}, drops: {} });
const enc = read('secrets.json', {}), plain = {};
let tc, ts, syncQueue = Promise.resolve(), stateDirty = false;
let fallbackStateTimer, fallbackConfigTimer, fallbackState, fallbackConfig;
let rustSyncWarned = false;

const rustPort = Number(process.env.MASADECK_RUST_PORT || 8789);
const rustToken = process.env.MASADECK_RUST_INTERNAL_TOKEN || '';

function fallbackSnapshot(snapshot) {
  if (Object.hasOwn(snapshot, 'state')) {
    fallbackState = snapshot.state;

    if (snapshot.flush) {
      clearTimeout(fallbackStateTimer);
      fallbackStateTimer = null;
      write('state.json', fallbackState);
      fallbackState = null;
    } else if (!fallbackStateTimer) {
      fallbackStateTimer = setTimeout(() => {
        fallbackStateTimer = null;
        const value = fallbackState;
        fallbackState = null;
        if (value) write('state.json', value);
      }, 1500);
    }
  }

  if (Object.hasOwn(snapshot, 'config')) {
    fallbackConfig = snapshot.config;
    clearTimeout(fallbackConfigTimer);

    if (snapshot.flush) {
      fallbackConfigTimer = null;
      write('config.json', fallbackConfig);
      fallbackConfig = null;
    } else {
      fallbackConfigTimer = setTimeout(() => {
        fallbackConfigTimer = null;
        const value = fallbackConfig;
        fallbackConfig = null;
        if (value) write('config.json', value);
      }, 250);
    }
  }
}

function jsonUnicodeSafe(value) {
  if (typeof value === 'string') {
    let output = '';
    for (let i = 0; i < value.length; i++) {
      const code = value.charCodeAt(i);
      if (code >= 0xD800 && code <= 0xDBFF) {
        const next = value.charCodeAt(i + 1);
        if (next >= 0xDC00 && next <= 0xDFFF) {
          output += value[i] + value[++i];
        } else {
          output += '\uFFFD';
        }
      } else if (code >= 0xDC00 && code <= 0xDFFF) {
        output += '\uFFFD';
      } else {
        output += value[i];
      }
    }
    return output;
  }

  if (Array.isArray(value)) {
    return value.map(jsonUnicodeSafe);
  }

  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [
        jsonUnicodeSafe(key),
        jsonUnicodeSafe(item)
      ])
    );
  }

  return value;
}
function sendSnapshot(snapshot) {
  if (!rustToken || !Number.isInteger(rustPort) || rustPort < 1 || rustPort > 65535) {
    fallbackSnapshot(snapshot);
    return Promise.resolve();
  }

  syncQueue = syncQueue.then(async () => {
    const response = await fetch(
      `http://127.0.0.1:${rustPort}/api/rust/state/snapshot`,
      {
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          origin: `http://127.0.0.1:${rustPort}`,
          'x-masadeck-internal': rustToken
        },
        body: JSON.stringify(jsonUnicodeSafe(snapshot)),
        signal: AbortSignal.timeout(4000)
      }
    );

    const message = await response.text();

    if (!response.ok) {
      throw new Error(`Rust snapshot HTTP ${response.status}: ${message}`);
    }
  }).then(() => {
    if (Object.hasOwn(snapshot, 'state')) {
      clearTimeout(fallbackStateTimer);
      fallbackStateTimer = null;
      fallbackState = null;
    }

    if (Object.hasOwn(snapshot, 'config')) {
      clearTimeout(fallbackConfigTimer);
      fallbackConfigTimer = null;
      fallbackConfig = null;
    }

    rustSyncWarned = false;
  }).catch(error => {
    try {
      fallbackSnapshot(snapshot);
    } catch (fallbackError) {
      console.error('Yerel snapshot yedeği yazılamadı:', fallbackError.message);
    }

    if (!rustSyncWarned) {
      console.error('Rust snapshot yazıcısına ulaşılamadı:', error.message);
      rustSyncWarned = true;
    }
  });

  return syncQueue;
}

export const saveConfig = () => {
  clearTimeout(tc);
  tc = setTimeout(() => {
    tc = null;
    void sendSnapshot({
      config: structuredClone(config),
      flush: true
    });
  }, 250);
};

export const saveState = () => {
  stateDirty = true;
  ts ??= setTimeout(() => {
    ts = null;
    void sendSnapshot({
      state: structuredClone(state),
      flush: true
    });
  }, 1500);
};

export async function flush() {
  if (ts) {
    clearTimeout(ts);
    ts = null;
  }

  clearTimeout(tc);
  tc = null;

  const snapshot = {
    config: structuredClone(config),
    flush: true
  };

  if (stateDirty) {
    snapshot.state = structuredClone(state);
  }

  await sendSnapshot(snapshot);
  stateDirty = false;
}
export async function secret(name) { if (name in plain) return plain[name]; if (!enc[name]) return ''; return plain[name] = await call('unprotect', { s: enc[name] }); }
export async function setSecret(name, v) { if (!v) { delete enc[name]; delete plain[name]; } else { enc[name] = await call('protect', { s: v }); plain[name] = v; } write('secrets.json', enc); fs.rmSync(file('secrets.json.bak'), { force: true }); }
export const hasSecret = n => !!enc[n];
