import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdir, mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

async function availablePort() {
  const listener = createServer().listen(0, '127.0.0.1');
  await once(listener, 'listening');
  const { port } = listener.address();
  listener.close();
  await once(listener, 'close');
  return port;
}

test('the preview serves JavaScript modules with the same MIME for GET and HEAD', { timeout: 10000 }, async (t) => {
  const scratch = await mkdtemp(join(tmpdir(), 'liblivephoto-preview-'));
  const dist = join(scratch, 'dist');
  const entry = join(scratch, 'server.mjs');
  await mkdir(dist);
  await copyFile(new URL('../server.mjs', import.meta.url), entry);
  const body = 'export const sample = 1;\n';
  const extensions = ['js', 'mjs'];
  for (const extension of extensions) {
    await writeFile(join(dist, `sample.${extension}`), body);
  }

  const port = await availablePort();
  const child = spawn(process.execPath, [entry], {
    env: { ...process.env, PORT: String(port) },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const closed = once(child, 'close');
  t.after(async () => {
    child.kill();
    await closed;
    await rm(scratch, { force: true, recursive: true });
  });
  await Promise.race([
    once(child.stdout, 'data'),
    closed.then(([code]) => { throw new Error(`preview exited before listening (${code})`); }),
  ]);

  for (const extension of extensions) {
    for (const method of ['GET', 'HEAD']) {
      const response = await fetch(`http://127.0.0.1:${port}/sample.${extension}`, { method });
      const context = `${method} .${extension}`;
      assert.equal(response.status, 200, context);
      assert.equal(response.headers.get('content-type'), 'text/javascript; charset=utf-8', context);
      assert.equal(response.headers.get('content-length'), String(Buffer.byteLength(body)), context);
      assert.equal(await response.text(), method === 'GET' ? body : '', context);
    }
  }
});
