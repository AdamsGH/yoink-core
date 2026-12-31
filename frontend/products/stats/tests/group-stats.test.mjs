import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { stripTypeScriptTypes } from 'node:module'
import test from 'node:test'

const transport = {}
globalThis.__groupTransport = transport
const source = readFileSync(new URL('../src/api/stats.ts', import.meta.url), 'utf8')
  .replace("import { apiClient } from '@core/lib/api-client'", 'const apiClient = globalThis.__groupTransport')
const { loadPeriod } = await import('data:text/javascript;base64,' + Buffer.from(stripTypeScriptTypes(source)).toString('base64'))

test('period queries limit parallel work and keep filters and admin scope', async () => {
  for (const admin of [false, true]) {
    const { signal } = new AbortController()
    const calls = []
    let active = 0
    transport.get = async (url, config) => {
      assert.equal(config.signal, signal)
      assert.equal(config.params.chat_id, -100)
      assert.equal(config.params.days, admin ? 30 : undefined)
      calls.push(url)
      assert.ok(++active <= 3)
      await Promise.resolve()
      active--
      return { data: url }
    }
    const result = await loadPeriod(-100, admin ? 30 : 0, admin, signal)
    assert.equal(new Set(calls).size, admin ? 13 : 12)
    assert.equal(result.charts.topReactions, admin ? '/stats/top-reactions' : null)
    assert.equal(result.charts.responseTime, '/stats/response-time')
    assert.equal(result.daily, '/stats/daily-activity')
    assert.equal(result.memberEvents, '/stats/member-events')
  }
})

test('leaving Stats stops pending batches even if a transport ignores cancellation', async () => {
  const controller = new AbortController()
  let calls = 0
  transport.get = async () => { calls++; return { data: [] } }
  const pending = loadPeriod(-100, 30, true, controller.signal)
  controller.abort()
  await assert.rejects(pending, { name: 'AbortError' })
  assert.equal(calls, 3)
})
