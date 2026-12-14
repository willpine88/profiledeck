const assert = require('node:assert/strict');
const { test } = require('node:test');
const { HOME, defaultConfig, defaultProfile, restoreConfig, visibleProfiles, addressURL, homeURL } = require('../src/model');

test('all layouts keep the active profile visible and return ordered groups', () => {
  const config = defaultConfig();
  config.profiles.push(defaultProfile(5), defaultProfile(6));
  config.active = 5;
  const expected = { 1: [5], 2: [5, 6], 4: [5, 6], 6: [1, 2, 3, 4, 5, 6] };
  for (const [layout, ids] of Object.entries(expected)) {
    assert.deepEqual(visibleProfiles({ ...config, layout: Number(layout) }).map(profile => profile.id), ids);
  }
});

test('settings restore normalizes and validates profiles and layout', () => {
  const config = restoreConfig({
    layout: 7,
    active: 6,
    profiles: [{ id: 3, name: ' Work ', home: 'https://example.com' }, null, { id: 2, name: '', home: 'file:///etc/passwd' }, { id: 3 }, { id: 8 }],
  });
  assert.deepEqual(config, {
    profiles: [defaultProfile(2), { id: 3, name: 'Work', home: 'https://example.com/' }],
    active: 2, layout: 4,
  });
  assert.deepEqual(restoreConfig({ profiles: [] }), defaultConfig());
});

test('address bar accepts URLs and search text but not privileged schemes', () => {
  assert.equal(addressURL(HOME), HOME);
  assert.equal(addressURL('example.com/test'), 'https://example.com/test');
  assert.equal(addressURL('localhost:8080'), 'http://localhost:8080/');
  assert.equal(addressURL('look this up'), 'https://www.bing.com/search?q=look+this+up');
  for (const value of ['file:///etc/passwd', 'javascript:alert(1)', 'https://secret@example.com/', 'profiledeck://elsewhere/']) {
    assert.equal(addressURL(value), null);
    assert.equal(homeURL(value), null);
  }
});

test('bare internationalized domains navigate without changing search or localhost handling', () => {
  assert.equal(addressURL('bücher.de'), 'https://xn--bcher-kva.de/');
  assert.equal(addressURL('١٢.٣'), 'https://www.bing.com/search?q=%D9%A1%D9%A2.%D9%A3');
  assert.equal(addressURL('hello world'), 'https://www.bing.com/search?q=hello+world');
  assert.equal(addressURL('localhost:3000'), 'http://localhost:3000/');
});
