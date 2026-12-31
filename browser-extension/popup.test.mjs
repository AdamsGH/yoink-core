import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const script = readFileSync(new URL('./popup.js', import.meta.url), 'utf8');
const fixtureToken = 'fixture-token';
const fixtureCookie = { domain: 'provider.test', path: '/', name: 'fixture', value: 'sample' };

class Element {
  constructor(tagName) {
    this.tagName = tagName;
    this.children = [];
    this.events = {};
    this.attributes = {};
    this.value = '';
  }

  addEventListener(name, callback) { this.events[name] = callback; }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.children = nodes; }
  setAttribute(name, value) { this.attributes[name] = value; }
  focus() { this.focused = true; }
}

async function openPopup({
  botUrl = 'https://bot.test',
  domains = ['provider.test'],
  tabUrl,
  read = async () => [fixtureCookie],
  post = async () => ({ status: 204 }),
} = {}) {
  const elements = new Map();
  const reads = [];
  const writes = [];
  const requests = [];
  const get = id => {
    if (!elements.has(id)) elements.set(id, new Element());
    return elements.get(id);
  };
  const context = vm.createContext({
    URL,
    document: { getElementById: get, createElement: tag => new Element(tag) },
    chrome: {
      storage: { sync: {
        get: async () => ({ botUrl, domains }),
        set: async fields => writes.push(JSON.parse(JSON.stringify(fields))),
      } },
      tabs: { query: async () => [{ url: tabUrl }] },
      cookies: { getAll: async ({ domain }) => { reads.push(domain); return read(domain); } },
    },
    fetch: async (...args) => { requests.push(args); return post(...args); },
  });
  vm.runInContext(script, context);
  await new Promise(resolve => setImmediate(resolve));
  const send = get('btn-sync');
  const enterToken = () => {
    get('token').value = fixtureToken;
    get('token').events.input();
  };
  return { get, send, enterToken, reads, writes, requests };
}

test('rejects invalid destinations before reading cookies or sending requests', async () => {
  const popup = await openPopup({ botUrl: 'http://bot.test' });
  assert.equal(popup.get('bot-url').value, '');
  assert.equal(popup.send.disabled, true);
  popup.enterToken();
  for (const value of [
    '', 'http://bot.test', 'https:///bot.test', 'https:bot.test', 'https://bot.test:bad',
    'https://user:pass@bot.test', 'https://@bot.test', 'https://bot.test/path',
    'https://bot.test/a/..', 'https://bot.test/?', 'https://bot.test/#', 'https://bot.test\\',
  ]) {
    popup.get('bot-url').value = value;
    popup.get('bot-url').events.change();
    await popup.send.events.click();
    assert.equal(popup.get('bot-url').attributes['aria-invalid'], 'true', value);
    assert.match(popup.get('status').textContent, /Enter an HTTPS Bot URL/);
  }
  assert.deepEqual(popup.writes, [{ botUrl: '' }]);
  assert.deepEqual(popup.reads, []);
  assert.deepEqual(popup.requests, []);
});

test('one explicit send posts the existing JSON contract with redirects and ambient credentials disabled', async () => {
  const popup = await openPopup({
    botUrl: 'HTTPS://BOT.TEST:8443/',
    domains: ['provider.test', 'empty.test'],
    read: async domain => domain === 'provider.test' ? [fixtureCookie] : [],
  });
  assert.equal(popup.get('bot-url').value, 'https://bot.test:8443');
  popup.enterToken();
  assert.deepEqual(popup.reads, []);

  const submit = popup.send.events.click();
  assert.equal(popup.send.disabled, true);
  await popup.send.events.click();
  await submit;

  assert.deepEqual(popup.reads, ['provider.test', 'empty.test']);
  assert.equal(popup.requests.length, 1);
  const [url, options] = popup.requests[0];
  assert.equal(url, 'https://bot.test:8443/api/v1/dl/cookies/submit');
  assert.equal(options.method, 'POST');
  assert.equal(options.credentials, 'omit');
  assert.equal(options.redirect, 'error');
  assert.equal(options.headers['Content-Type'], 'application/json');
  assert.deepEqual(JSON.parse(options.body), {
    token: fixtureToken,
    cookies: { 'provider.test': [fixtureCookie] },
  });
  assert.equal(popup.get('token').value, '');
  assert.equal(popup.send.disabled, true);
  assert.match(popup.get('status').textContent, /Sent: provider\.test \(1\)\nSkipped \(no cookies\): empty\.test/);
});

test('invalid saved domains never become cookie scopes and adding the current site preserves its hostname', async () => {
  const popup = await openPopup({
    domains: ['<b>provider.test</b>', 'https://provider.test', '.provider.test', null],
    tabUrl: 'https://www.provider.test/path',
  });
  popup.enterToken();
  assert.equal(popup.send.disabled, true);
  assert.deepEqual(popup.get('domains-list').children, []);
  popup.get('new-domain').value = 'https://provider.test/path';
  popup.get('btn-add-domain').events.click();
  assert.equal(popup.get('new-domain').attributes['aria-invalid'], 'true');
  assert.equal(popup.send.disabled, true);

  popup.get('btn-add-current').events.click();
  const [chip] = popup.get('domains-list').children;
  assert.equal(chip.children[0].textContent, 'www.provider.test');
  assert.equal(chip.children[1].tagName, 'button');
  assert.equal(chip.children[1].attributes['aria-label'], 'Remove www.provider.test');
  assert.deepEqual(popup.writes, [{ domains: ['www.provider.test'] }]);
  assert.deepEqual(popup.reads, []);
});

test('non-HTTP tabs do not contribute a domain', async () => {
  const popup = await openPopup({ domains: [], tabUrl: 'chrome://settings/privacy' });
  popup.get('btn-add-current').events.click();
  assert.deepEqual(popup.get('domains-list').children, []);
  assert.deepEqual(popup.writes, []);
});

test('cookie read failure and empty results never send a partial or empty submission', async () => {
  for (const read of [
    async domain => {
      if (domain === 'empty.test') throw new Error('fixture error');
      return [fixtureCookie];
    },
    async () => [],
  ]) {
    const popup = await openPopup({ domains: ['provider.test', 'empty.test'], read });
    popup.enterToken();
    await popup.send.events.click();
    assert.match(popup.get('status').textContent, /Nothing was sent|No cookies found/);
    assert.deepEqual(popup.requests, []);
    assert.equal(popup.send.disabled, false);
    assert.equal(popup.get('token').value, fixtureToken);
  }
});

test('only the documented success or token rejection clears the submitted token', async () => {
  for (const status of [200, 307, 401, 422, null]) {
    const popup = await openPopup({ post: async () => {
      if (status === null) throw new TypeError('fixture connection error');
      return { status };
    } });
    popup.enterToken();
    await popup.send.events.click();
    assert.equal(popup.requests.length, 1);
    assert.match(popup.get('status').className, /error/);
    assert.equal(popup.get('token').value, status === 401 ? '' : fixtureToken);
    assert.equal(popup.send.disabled, status === 401);
  }
});
