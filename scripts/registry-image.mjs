import { appendFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

async function lookup({ image, tag, revision, user, token }, request) {
  if (!/^ghcr\.io\/[a-z0-9_.-]+\/[a-z0-9_./-]+$/.test(image) || !/^[a-zA-Z0-9_.-]+$/.test(tag) || !/^[a-f0-9]{40}$/.test(revision)) {
    throw new Error('Invalid immutable image reference.');
  }
  const repository = image.slice('ghcr.io/'.length);
  const auth = await request(`https://ghcr.io/token?service=ghcr.io&scope=repository:${repository}:pull`, {
    headers: { Authorization: `Basic ${Buffer.from(`${user}:${token}`).toString('base64')}` }, signal: AbortSignal.timeout(30000),
  });
  if (!auth.ok) throw new Error(`GHCR authorization failed (${auth.status}).`);
  const access = (await auth.json()).token;
  if (!access) throw new Error('GHCR did not return a read token.');
  const headers = { Authorization: `Bearer ${access}`, Accept: 'application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json' };
  const get = resource => request(`https://ghcr.io/v2/${repository}/${resource}`, { headers, signal: AbortSignal.timeout(30000) });
  let manifest = await get(`manifests/${tag}`);
  if (manifest.status === 404) return null;
  if (!manifest.ok) throw new Error(`GHCR manifest check failed (${manifest.status}).`);
  let data = await manifest.json();
  if (data.manifests) {
    const platform = data.manifests.find(entry => entry.platform?.os === 'linux' && entry.platform?.architecture === 'amd64');
    if (!platform || !/^sha256:[a-f0-9]{64}$/.test(platform.digest)) throw new Error('Published tag has no linux/amd64 image.');
    manifest = await get(`manifests/${platform.digest}`);
    if (!manifest.ok) throw new Error(`GHCR platform check failed (${manifest.status}).`);
    data = await manifest.json();
  }
  if (!/^sha256:[a-f0-9]{64}$/.test(data.config?.digest)) throw new Error('Invalid published image configuration.');
  const config = await get(`blobs/${data.config.digest}`);
  if (!config.ok) throw new Error(`GHCR image configuration check failed (${config.status}).`);
  return { digest: manifest.headers.get('docker-content-digest'), labels: (await config.json()).config?.Labels };
}

export async function publishedImage(options, request = fetch) {
  const found = await lookup(options, request);
  if (!found) return false;
  if (found.labels?.['org.opencontainers.image.revision'] !== options.revision) {
    throw new Error('Published tag belongs to another commit. Immutable tags cannot be replaced.');
  }
  return true;
}

export async function publicationPlan(options, request = fetch) {
  if (await publishedImage(options, request)) return { exists: true, reuse: '' };
  const { tag, version, revision, runtimeHash, youtubeHash } = options;
  const other = tag === version ? `sha-${revision}` : version;
  const candidate = await lookup({ ...options, tag: other }, request);
  const labels = candidate?.labels;
  if (labels?.['org.opencontainers.image.revision'] !== revision ||
      labels['org.opencontainers.image.version'] !== version ||
      labels['io.yoink.input-sha256'] !== runtimeHash ||
      labels['io.yoink.youtube-input-sha256'] !== youtubeHash) return { exists: false, reuse: '' };
  if (!/^sha256:[a-f0-9]{64}$/.test(candidate.digest)) throw new Error('Invalid source manifest digest.');
  return { exists: false, reuse: candidate.digest };
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const { exists, reuse } = await publicationPlan({
    image: process.env.GHCR_IMAGE, tag: process.env.GHCR_TAG, revision: process.env.GITHUB_SHA,
    user: process.env.GHCR_USER, token: process.env.GHCR_TOKEN, version: process.env.VERSION,
    runtimeHash: process.env.RUNTIME_HASH, youtubeHash: process.env.YOUTUBE_HASH,
  });
  appendFileSync(process.env.GITHUB_OUTPUT, `exists=${exists}\nreuse=${reuse}\n`);
  console.log(exists ? 'Matching immutable image already published.' : reuse ? 'Reusing verified image by digest.' : 'Building new image.');
}
