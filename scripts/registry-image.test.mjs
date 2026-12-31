import assert from 'node:assert/strict';
import { test } from 'node:test';
import { publicationPlan, publishedImage } from './registry-image.mjs';

const revision = 'a'.repeat(40);
const args = { image: 'ghcr.io/adamsgh/yoink-core/backend', tag: '0.1.4', revision, user: 'fixture', token: 'fixture' };
const response = (data, status = 200) => new Response(JSON.stringify(data), { status });

test('registry refuses authentication errors rather than treating them as missing images', async () => {
  await assert.rejects(publishedImage(args, async () => response({}, 403)), /authorization failed/);
  await assert.rejects(publishedImage({ ...args, image: 'elsewhere.invalid/owner/image' }), /Invalid immutable/);
});

test('only manifest 404 permits publication of a new immutable tag', async () => {
  for (const status of [404, 401, 429, 500]) {
    let calls = 0;
    const result = publishedImage(args, async () => ++calls === 1 ? response({ token: 'fixture' }) : response({}, status));
    if (status === 404) assert.equal(await result, false);
    else await assert.rejects(result, /manifest check failed/);
  }
});

test('paired branch and release pushes reuse only matching linux/amd64 inputs by digest', async () => {
  const digest = `sha256:${'1'.repeat(64)}`;
  const options = { ...args, version: args.tag, runtimeHash: 'runtime', youtubeHash: 'youtube' };
  const labels = {
    'org.opencontainers.image.revision': revision, 'org.opencontainers.image.version': args.tag,
    'io.yoink.input-sha256': 'runtime', 'io.yoink.youtube-input-sha256': 'youtube',
  };
  async function plan(tag, source, changes = {}, header = digest) {
    const request = async url => {
      if (url.includes('/token?')) return response({ token: 'fixture' });
      if (url.endsWith('/manifests/' + tag)) return response({}, 404);
      if (url.endsWith('/blobs/' + digest)) return response({ config: { Labels: { ...labels, ...changes } } });
      assert(url.endsWith('/manifests/' + source));
      const manifest = response({ config: { digest } });
      manifest.headers.set('docker-content-digest', header);
      return manifest;
    };
    return publicationPlan({ ...options, tag }, request);
  }
  const sha = `sha-${revision}`;
  for (const [tag, source] of [[sha, args.tag], [args.tag, sha]]) {
    assert.deepEqual(await plan(tag, source), { exists: false, reuse: digest });
    for (const key of Object.keys(labels)) assert.equal((await plan(tag, source, { [key]: 'other' })).reuse, '');
    await assert.rejects(plan(tag, source, {}, 'invalid'), /manifest digest/);
  }
  const missing = async url => url.includes('/token?') ? response({ token: 'fixture' }) : response({}, 404);
  assert.deepEqual(await publicationPlan(options, missing), { exists: false, reuse: '' });
});

test('existing OCI image indexes are reusable only for the exact source commit', async () => {
  for (const source of [revision, 'b'.repeat(40)]) {
    const replies = [
      { token: 'fixture' },
      { manifests: [{ digest: `sha256:${'1'.repeat(64)}`, platform: { os: 'linux', architecture: 'amd64' } }] },
      { config: { digest: `sha256:${'2'.repeat(64)}` } },
      { config: { Labels: { 'org.opencontainers.image.revision': source } } },
    ];
    const result = publishedImage(args, async () => response(replies.shift()));
    if (source === revision) assert.equal(await result, true);
    else await assert.rejects(result, /another commit/);
  }
});
