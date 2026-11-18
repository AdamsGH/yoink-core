import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

export function pinnedActions(workflow) {
  return [...new Set([...workflow.matchAll(/^\s*-?\s*uses:\s*([\w-]+\/[\w.-]+(?:\/[\w./-]+)?@[a-f0-9]{40})(?:\s|$)/gm)].map(match => match[1]))];
}

export function cacheAction(cacheRoot, uses, remote) {
  assert(/^[\w-]+\/[\w.-]+(?:\/[\w./-]+)?@[a-f0-9]{40}$/.test(uses), 'Expected a pinned GitHub action.');
  const [action, revision] = uses.split('@');
  const repository = action.split('/').slice(0, 2).join('/');
  const directory = path.join(cacheRoot, uses.replaceAll('/', '-'));
  mkdirSync(directory, { recursive: true });
  const git = args => {
    const result = spawnSync('git', ['-c', 'http.version=HTTP/1.1', ...args], { cwd: directory, encoding: 'utf8', timeout: 120000 });
    assert(!result.error && result.status === 0, `Action fetch failed for ${uses}: ${result.error?.message ?? result.stderr}`);
    return result.stdout.trim();
  };
  git(['init', '--quiet']);
  git(['remote', 'add', 'origin', remote ?? `https://github.com/${repository}`]);
  // act fetches advertised refs only. Force-updated action branches can orphan valid pins.
  git(['fetch', '--quiet', 'origin', revision]);
  git(['checkout', '--quiet', '--detach', 'FETCH_HEAD']);
  assert.equal(git(['rev-parse', 'HEAD']), revision, 'Action checkout differs from its workflow pin.');
  return directory;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  for (const uses of pinnedActions(readFileSync(process.argv[2], 'utf8'))) cacheAction(process.argv[3], uses);
}
