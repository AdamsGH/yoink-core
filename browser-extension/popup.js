'use strict';

const DEFAULT_DOMAINS = ['youtube.com', 'tiktok.com', 'instagram.com', 'x.com'];

let domains = [];
let currentDomain;
let sending = false;

function parseBotOrigin(value) {
  const input = value.trim();
  // Reject ambiguous forms before URL parsing can normalize them to an origin.
  if (!/^https:\/\/[^\s/@?#\\%]+\/?$/i.test(input)) return null;
  try {
    const url = new URL(input);
    return url.protocol === 'https:' ? url.origin : null;
  } catch {
    return null;
  }
}

function isDomain(value) {
  return typeof value === 'string' && value.length <= 253 && value.split('.').every(
    label => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(label),
  );
}

async function load() {
  try {
    const data = await chrome.storage.sync.get(['botUrl', 'domains']);
    const origin = typeof data.botUrl === 'string' ? parseBotOrigin(data.botUrl) : null;
    document.getElementById('bot-url').value = origin ?? '';
    if (data.domains === undefined) {
      domains = [...DEFAULT_DOMAINS];
    } else if (Array.isArray(data.domains)) {
      domains = [...new Set(data.domains.filter(isDomain).map(domain => domain.toLowerCase()))];
    }
    if (data.botUrl && !origin) showStatus('Enter a trusted HTTPS Bot URL to replace the saved URL.', 'error');
  } catch {
    showStatus('Could not load saved settings.', 'error');
  }
  renderDomains();
  updateCurrentSite();
}

async function saveSettings(settings) {
  try {
    await chrome.storage.sync.set(settings);
  } catch {
    showStatus('Could not save your settings.', 'error');
  }
}

function showStatus(msg, type = 'info') {
  const el = document.getElementById('status');
  el.className = 'status ' + type;
  el.textContent = msg;
}

function hideStatus() {
  document.getElementById('status').textContent = '';
}

function getToken() {
  return document.getElementById('token').value.trim();
}

function renderDomains() {
  const list = document.getElementById('domains-list');
  list.replaceChildren();
  for (const domain of domains) {
    const chip = document.createElement('li');
    chip.className = 'domain-chip';
    const label = document.createElement('span');
    label.textContent = domain;
    const remove = document.createElement('button');
    remove.type = 'button';
    remove.className = 'remove';
    remove.setAttribute('aria-label', `Remove ${domain}`);
    const glyph = document.createElement('span');
    glyph.setAttribute('aria-hidden', 'true');
    glyph.textContent = '×';
    remove.append(glyph);
    remove.addEventListener('click', () => {
      domains = domains.filter(value => value !== domain);
      const next = chip.nextElementSibling ?? chip.previousElementSibling;
      chip.remove();
      (next?.querySelector('button') ?? document.getElementById('new-domain')).focus();
      updateSyncButton();
      void saveSettings({ domains });
    });
    chip.append(label, remove);
    list.append(chip);
  }
  updateSyncButton();
}

function updateSyncButton() {
  document.getElementById('btn-sync').disabled = sending || !getToken() || domains.length === 0;
  document.getElementById('domains-empty').hidden = domains.length > 0;
}

async function updateCurrentSite() {
  try {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab?.url) return;
    const url = new URL(tab.url);
    if (!['http:', 'https:'].includes(url.protocol) || !isDomain(url.hostname)) return;
    currentDomain = url.hostname;
    document.getElementById('current-site').textContent = currentDomain;
    document.getElementById('current-site-row').hidden = false;
    document.getElementById('btn-add-current').hidden = false;
  } catch {
    // The active tab is optional and its URL may be inaccessible.
  }
}

async function syncCookies() {
  if (sending || domains.length === 0) return;
  const token = getToken();
  if (!token) return;

  const botUrl = document.getElementById('bot-url');
  const origin = parseBotOrigin(botUrl.value);
  if (!origin) {
    showStatus('Enter an HTTPS Bot URL without a path, query, fragment, or credentials.', 'error');
    botUrl.setAttribute('aria-invalid', 'true');
    botUrl.focus();
    return;
  }

  const selectedDomains = domains;
  sending = true;
  updateSyncButton();
  showStatus('Reading cookies for the selected domains.');

  const allCookies = Object.create(null);
  const skipped = [];
  try {
    for (const domain of selectedDomains) {
      const cookieList = await chrome.cookies.getAll({ domain });
      if (cookieList.length === 0) {
        skipped.push(domain);
      } else {
        allCookies[domain] = cookieList;
      }
    }
  } catch {
    showStatus('Could not read cookies. Nothing was sent.', 'error');
    sending = false;
    updateSyncButton();
    return;
  }

  try {
    const collected = Object.entries(allCookies);
    if (collected.length === 0) {
      showStatus('No cookies found. Check that you are signed in to the selected sites.');
      return;
    }

    showStatus('Sending cookies.');
    const res = await fetch(`${origin}/api/v1/dl/cookies/submit`, {
      method: 'POST',
      credentials: 'omit',
      redirect: 'error',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ token, cookies: allCookies }),
    });

    if (res.status === 401 || res.status === 204) {
      if (getToken() === token) document.getElementById('token').value = '';
    }
    if (res.status === 401) {
      showStatus('The bot rejected the token. Get a new one with /cookie token.', 'error');
      return;
    }

    if (res.status !== 204) {
      showStatus(`The bot did not confirm the submission (HTTP ${res.status}).`, 'error');
      return;
    }

    const sent = collected.map(([domain, cookies]) => `${domain} (${cookies.length})`).join(', ');
    const skipNote = skipped.length ? `\nSkipped (no cookies): ${skipped.join(', ')}` : '';
    showStatus(`Sent: ${sent}${skipNote}`, 'success');
  } catch {
    showStatus('Could not confirm submission. Check the Bot URL. The endpoint must not redirect.', 'error');
  } finally {
    sending = false;
    updateSyncButton();
  }
}

function addDomain(domain) {
  if (domains.includes(domain)) {
    showStatus('That domain is already listed.');
    return;
  }
  domains = [...domains, domain];
  renderDomains();
  hideStatus();
  void saveSettings({ domains });
}

document.getElementById('btn-sync').addEventListener('click', syncCookies);

const botUrlInput = document.getElementById('bot-url');
botUrlInput.addEventListener('input', () => botUrlInput.removeAttribute('aria-invalid'));
botUrlInput.addEventListener('change', () => {
  const value = botUrlInput.value.trim();
  const origin = value ? parseBotOrigin(value) : '';
  if (origin === null) return;
  botUrlInput.value = origin;
  void saveSettings({ botUrl: origin });
});

document.getElementById('token').addEventListener('input', updateSyncButton);

document.getElementById('btn-clear-token').addEventListener('click', () => {
  const token = document.getElementById('token');
  token.value = '';
  token.focus();
  updateSyncButton();
  hideStatus();
});

const domainInput = document.getElementById('new-domain');
domainInput.addEventListener('input', () => domainInput.removeAttribute('aria-invalid'));
document.getElementById('btn-add-domain').addEventListener('click', () => {
  const domain = domainInput.value.trim().toLowerCase();
  if (!isDomain(domain)) {
    showStatus('Enter a domain such as example.com, without a scheme, port, or path.', 'error');
    domainInput.setAttribute('aria-invalid', 'true');
    domainInput.focus();
    return;
  }
  addDomain(domain);
  domainInput.value = '';
  domainInput.focus();
});

domainInput.addEventListener('keydown', e => {
  if (e.key === 'Enter' && !e.isComposing) document.getElementById('btn-add-domain').click();
});

document.getElementById('btn-add-current').addEventListener('click', () => {
  if (currentDomain) addDomain(currentDomain);
});

void load();
