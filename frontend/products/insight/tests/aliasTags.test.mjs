import assert from 'node:assert/strict'
import test from 'node:test'
import { aliasTags } from '../src/pages/settings/aliasTags.ts'

test('save includes the last alias and domain without Enter or a trailing comma', () => {
  assert.deepEqual(aliasTags('bro'), ['bro'])
  assert.deepEqual(aliasTags('first, Bro'), ['first', 'bro'])
  assert.deepEqual(aliasTags('example.org, *.Example.com'), ['example.org', '*.example.com'])
})

test('editing or pasting tags preserves order and normalizes pending conflicts', () => {
  assert.deepEqual(aliasTags('one, two,ONE, max '), ['one', 'two', 'max'])
  assert.deepEqual(aliasTags('one,two,'), ['one', 'two'])
  assert.deepEqual(aliasTags(' ,  ,'), [])
})
