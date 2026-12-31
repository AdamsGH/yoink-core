import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { stripTypeScriptTypes } from 'node:module'
import test from 'node:test'

const transport = {}
globalThis.__statsTransport = transport
globalThis.location = { origin: 'https://app.example' }
const source = readFileSync(new URL('../src/api/import.ts', import.meta.url), 'utf8')
  .replace("import { apiClient } from '@core/lib/api-client'", 'const apiClient = globalThis.__statsTransport')
const { importApi } = await import('data:text/javascript;base64,' + Buffer.from(stripTypeScriptTypes(source)).toString('base64'))

const limits = { max_bytes: 10, max_messages: 100, chunk_bytes: 4, lan_origin: 'https://direct.example' }
const file = new File(['0123456789'], 'result.json')
const job = { job_id: '1', status: 'running' }
const signal = new AbortController().signal

test('LAN loss retries only the unconfirmed part over the original API', async () => {
  const calls = []
  const progress = []
  transport.get = async (url, config) => {
    assert.equal(url, '/stats/import/limits')
    assert.equal(config.baseURL, 'https://direct.example/api/v1')
    return { data: limits }
  }
  transport.put = async (url, body, config) => {
    calls.push([url, config.baseURL, config.params.offset, await body.text()])
    if (calls.length === 2) throw new Error('lost acknowledgement')
    const received = config.params.offset + body.size
    return { data: { received, job: received === file.size ? job : null } }
  }
  assert.equal(await importApi.startFromFile(file, -100, limits, signal, p => progress.push(p)), job)
  assert.equal(new Set(calls.map(c => c[0])).size, 1)
  assert.deepEqual(calls.map(c => c.slice(1)), [
    ['https://direct.example/api/v1', 0, '0123'],
    ['https://direct.example/api/v1', 4, '4567'],
    [undefined, 4, '4567'],
    [undefined, 8, '89'],
  ])
  assert.deepEqual(progress.map(p => [p.received, p.attempt]), [[0, 1], [4, 1], [4, 2], [8, 1]])
})

test('insecure, mismatched and unavailable LAN routes never receive the file', async () => {
  let probes = 0
  transport.get = async () => {
    if (++probes === 1) throw new Error('offline')
    return { data: { ...limits, max_bytes: 1 } }
  }
  transport.put = async (_url, body, config) => {
    assert.equal(config.baseURL, undefined)
    const received = config.params.offset + body.size
    return { data: { received, job: received === file.size ? job : null } }
  }
  for (const lan_origin of [null, 'http://direct.example', 'https://user@direct.example', limits.lan_origin, limits.lan_origin]) {
    await importApi.startFromFile(file, -100, { ...limits, lan_origin }, signal, () => {})
  }
  assert.equal(probes, 2)
})

test('oversize fails locally, malformed acknowledgements and cancellation release the session', async () => {
  let parts = 0
  let discarded = 0
  const local = { ...limits, lan_origin: null }
  transport.delete = async () => { discarded++ }
  transport.put = async () => { parts++; return { data: { received: 3 } } }
  await assert.rejects(importApi.startFromFile(file, -100, { ...local, max_bytes: 9 }, signal, () => {}))
  assert.equal(parts, 0)
  await assert.rejects(importApi.startFromFile(file, -100, local, signal, () => {}), /receipt/)
  const controller = new AbortController()
  await assert.rejects(importApi.startFromFile(file, -100, local, controller.signal, () => controller.abort()))
  assert.equal(parts, 1)
  assert.equal(discarded, 2)
})

test('status polling retries a transient failure and stops on completion', async () => {
  let calls = 0
  transport.get = async () => {
    if (++calls === 1) throw { response: { status: 503 } }
    return { data: { ...job, status: 'done' } }
  }
  const seen = []
  await importApi.follow(job, signal, status => seen.push(status.status))
  assert.deepEqual(seen, ['done'])
  assert.equal(calls, 2)
})
