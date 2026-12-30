// Claude oturum kayıtları: eski mesajlar bellekte tutulmaz, toplamlar değişmez
import test from 'node:test'; import assert from 'node:assert'; import fs from 'node:fs'; import os from 'node:os'; import path from 'node:path';
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'masa-bellek-')); process.env.HOME = process.env.USERPROFILE = home;
const dir = path.join(home, '.claude/projects/p'); fs.mkdirSync(dir, { recursive: true });
const line = (id, t, n) => JSON.stringify({ type: 'assistant', cwd: '/x', timestamp: new Date(t).toISOString(), message: { id, stop_reason: 'end_turn', usage: { input_tokens: n, output_tokens: 1 } } }) + '\n';
test('toplamlar ve bağlam', async () => {
  const now = Date.now(), N = +(process.env.N || 2000); let s = '';
  for (let i = 0; i < N; i++) s += line('old' + i, now - 48 * 36e5, 100);
  s += line('a', now, 10) + line('a', now, 20) + line('b', now, 5);
  fs.writeFileSync(path.join(dir, 's.jsonl'), s);
  const { L } = await import('../server/local.js');
  global.gc?.(); const h0 = process.memoryUsage().heapUsed;
  const r = await L.ai.run(); global.gc?.();
  if (process.env.N) console.log('tutulan heap MB', ((process.memoryUsage().heapUsed - h0) / 1048576).toFixed(1));
  assert.equal(r.use.claude.day, 27); assert.equal(r.use.claude.h5, 27); assert.equal(r.ses[0].ctx, 5);
  fs.rmSync(path.join(dir, 's.jsonl')); assert.equal((await L.ai.run()).ses.length, 0);
});
