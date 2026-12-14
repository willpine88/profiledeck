const assert = require('node:assert/strict');
const { execFileSync, execFile } = require('node:child_process');
const { mkdtemp, rm, readFile } = require('node:fs/promises');
const { createServer } = require('node:http');
const { tmpdir } = require('node:os');
const path = require('node:path');
const { setTimeout: delay } = require('node:timers/promises');
const { test } = require('node:test');
const { promisify } = require('node:util');
const { _electron } = require('playwright');
const electron = require('electron');

const fixture = '<!doctype html><meta charset="utf-8"><title>Isolation check</title>' +
  '<style>body{margin:0;background:#172131;color:#eaf1ff;font:16px system-ui}main{max-width:460px;margin:12vh auto;padding:30px}' +
  'h1{margin:5px 0}p{color:#bac9df}b{color:#7fe1bd}dl{background:#243247;border:1px solid #41536b;border-radius:12px;padding:18px}' +
  'dt{font-size:12px;color:#abbcd6}dd{margin:5px 0 12px;font-weight:700}small{color:#eeb17a;letter-spacing:.15em}button{padding:8px 12px;border-radius:7px;cursor:pointer}</style>' +
  '<main><small>LIVE PROFILE CHECK</small><h1>Same site, separate data</h1><p>This page reads the browser’s actual local storage and cookies.</p>' +
  '<dl><dt>LOCAL STORAGE</dt><dd id="storage"></dd><dt>COOKIE</dt><dd id="cookie"></dd></dl><button id="save">Write sample to this profile</button></main>' +
  '<script>function show(){document.getElementById("storage").textContent=localStorage.getItem("deckMarker")||"Not set";' +
  'document.getElementById("cookie").textContent=document.cookie.match(/(?:^|; )deckMarker=([^;]+)/)?.[1]?.replaceAll("-"," ")||"Not set";}' +
  'document.getElementById("save").onclick=()=>{localStorage.setItem("deckMarker","Profile One");document.cookie="deckMarker=Profile-One; Path=/; Max-Age=3600";show();};show();</script>';

const screenshotDir = process.env.PROFILEDECK_SCREENSHOTS;
function screenshot(name) {
  if (!screenshotDir) return;
  const id = execFileSync('xdotool', ['search', '--sync', '--onlyvisible', '--name', '^ProfileDeck'], { encoding: 'utf8', timeout: 5000 }).trim().split('\n').at(-1);
  execFileSync('import', ['-window', id, '-frame', path.join(screenshotDir, name + '.png')]);
}

async function getGuest(application, profile, url, expression, userGesture = false) {
  return application.evaluate(({ BrowserWindow }, { profile, url, expression, userGesture }) => {
    const deck = BrowserWindow.getAllWindows().find(win => win.webContents.getURL().endsWith('/src/index.html'));
    const page = deck?.contentView.children.map(view => view.webContents).find(wc =>
      wc?.getURL() === url && wc.session.storagePath?.endsWith('profile-' + profile) && !wc.isLoadingMainFrame());
    return page?.executeJavaScript(expression, userGesture);
  }, { profile, url, expression, userGesture });
}

async function waitForGuest(window, application, profile, url) {
  await window.waitForFunction(async ({ profile, url }) => {
    const state = await window.deck.get();
    const browser = state.browsers[profile];
    return browser?.tabs.some(tab => tab.id === browser.activeTab && tab.url === url && !tab.loading && !tab.error);
  }, { profile, url });
  const guestUrl = url === 'profiledeck://home/' ? url + '?profile=' + profile : url;
  for (let attempt = 0; attempt < 50; attempt++) {
    if (await getGuest(application, profile, guestUrl, 'document.readyState') === 'complete') return;
    await delay(50);
  }
  assert.fail('Profile ' + profile + ' did not attach a loaded view for ' + guestUrl);
}

async function inspectPopup(application, url, expression) {
  for (let attempt = 0; attempt < 50; attempt++) {
    const result = await application.evaluate(async ({ BrowserWindow }, { url, expression }) => {
      const popup = BrowserWindow.getAllWindows().find(win => win.webContents.getURL() === url && !win.webContents.isLoading());
      if (!popup) return null;
      try {
        const value = await popup.webContents.executeJavaScript(expression);
        return { value, title: popup.getTitle() };
      } finally {
        popup.close();
      }
    }, { url, expression });
    if (result !== null) return result;
    await delay(50);
  }
  assert.fail('No popup loaded ' + url);
}

async function findPage(application, url) {
  for (let attempt = 0; attempt < 50; attempt++) {
    const page = application.windows().find(page => page.url() === url);
    if (page) return page;
    await delay(50);
  }
  assert.fail('No Electron page loaded ' + url);
}

test('desktop layouts, tabs, navigation, profile isolation and settings persistence', { timeout: 90000 }, async t => {
  const data = await mkdtemp(path.join(tmpdir(), 'profiledeck-e2e-'));
  const server = createServer(async (request, response) => {
    if (request.url === '/post') {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      response.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' });
      response.end(request.method + ' ' + Buffer.concat(chunks).toString());
      return;
    }
    response.setHeader('Content-Type', 'text/html; charset=utf-8');
    if (request.url === '/second') response.end('<title>Second page</title><p>Second page</p>');
    else if (request.url === '/signin') response.end('<title>Sign in</title>' +
      '<a href="/popup-background" target="_blank">Open background tab</a> ' +
      '<a href="/popup-foreground" target="_blank">Open foreground tab</a>');
    else response.end(fixture);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  const origin = 'http://127.0.0.1:' + server.address().port;
  const url = origin + '/';
  let application;
  t.after(async () => {
    try { if (application) await application.close(); } finally {
      server.close();
      await rm(data, { recursive: true, force: true });
    }
  });

  async function launch() {
    application = await _electron.launch({
      args: ['.'], cwd: path.join(__dirname, '..'),
      env: { ...process.env, PROFILEDECK_DATA_DIR: data },
    });
    const isDeck = page => page.url().startsWith('file:') && page.url().endsWith('/src/index.html');
    return application.windows().find(isDeck) || application.waitForEvent('window', isDeck);
  }

  let window = await launch();
  const errors = [];
  window.on('pageerror', error => errors.push(error.message));
  const tool = name => window.getByRole('button', { name, exact: true });
  const pane = id => window.locator('.pane[data-profile="' + id + '"]');
  const address = id => pane(id).getByRole('textbox');
  const layout = count => tool('Layout: ' + count + (count === 1 ? ' pane' : ' panes')).click();
  async function countPanes(count) {
    await window.waitForFunction(count => document.querySelectorAll('.pane').length === count, count);
  }
  async function visit(id, target) {
    await address(id).fill(target);
    await address(id).press('Enter');
    await waitForGuest(window, application, id, target);
  }

  await countPanes(4);
  for (let id = 1; id <= 4; id++) await waitForGuest(window, application, id, 'profiledeck://home/');
  await application.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].minimize());
  await promisify(execFile)(electron, ['.'], {
    cwd: path.join(__dirname, '..'),
    env: { ...process.env, PROFILEDECK_DATA_DIR: data },
    timeout: 5000,
  });
  for (let attempt = 0; attempt < 50; attempt++) {
    if (await application.evaluate(({ BrowserWindow }) => !BrowserWindow.getAllWindows()[0].isMinimized())) break;
    await delay(50);
  }
  assert.deepEqual(await application.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows().map(win => win.isMinimized())), [false]);
  screenshot('four-panes');
  await tool('Add profile').click();
  await tool('Add profile').click();
  await layout(6);
  await countPanes(6);
  for (let id = 1; id <= 6; id++) await waitForGuest(window, application, id, 'profiledeck://home/');
  await tool('Profile 2').click();
  await window.locator('.pane[data-profile="2"].active').waitFor();
  screenshot('six-panes');
  assert.equal(await application.evaluate(({ BrowserWindow }) => BrowserWindow.getAllWindows()[0].getTitle()), 'ProfileDeck (6/6) - 2');
  await layout(1);
  await countPanes(1);
  await tool('Profile 5').click();
  await pane(5).waitFor();
  await layout(2);
  await countPanes(2);
  await pane(6).waitFor();
  await tool('Profile 1').click();
  await pane(1).waitFor();
  await pane(2).waitFor();

  await visit(1, url);
  assert.match(await getGuest(application, 1, url, 'navigator.userAgent'), / Edg\/\d+/);
  await getGuest(application, 1, url, 'document.getElementById("save").click()');
  await visit(2, url);
  const stores = '[localStorage.getItem("deckMarker"), document.cookie]';
  assert.deepEqual(await getGuest(application, 1, url, stores), ['Profile One', 'deckMarker=Profile-One']);
  assert.deepEqual(await getGuest(application, 2, url, stores), [null, '']);
  screenshot('session-isolation');

  await getGuest(application, 1, url, 'void window.open("/signin", "signin", "width=450,height=350")', true);
  assert.deepEqual(await inspectPopup(application, origin + '/signin', '[!!window.opener, ...' + stores + ']'),
    { value: [true, 'Profile One', 'deckMarker=Profile-One'], title: origin + ' — Sign in' });
  await getGuest(application, 1, url, `(() => {
    const form = document.createElement('form');
    form.action = '/post';
    form.method = 'post';
    form.target = '_blank';
    const input = document.createElement('input');
    input.name = 'proof';
    input.value = 'profile one';
    form.append(input);
    document.body.append(form);
    form.submit();
  })()`, true);
  assert.equal((await inspectPopup(application, origin + '/post', 'document.body.innerText')).value, 'POST proof=profile+one');

  await getGuest(application, 1, url, 'void window.open("/signin", "signin", "width=450,height=350")', true);
  const links = await findPage(application, origin + '/signin');
  await links.getByRole('link', { name: 'Open background tab' }).click({
    modifiers: [process.platform === 'darwin' ? 'Meta' : 'Control'],
  });
  await window.waitForFunction(({ url, target }) => window.deck.get().then(({ browsers }) => {
    const { tabs, activeTab } = browsers[1];
    return tabs.some(tab => tab.url === target && tab.id !== activeTab) && tabs.some(tab => tab.url === url && tab.id === activeTab);
  }), { url, target: origin + '/popup-background' });
  await links.getByRole('link', { name: 'Open foreground tab' }).click();
  await waitForGuest(window, application, 1, origin + '/popup-foreground');
  await links.close();
  await pane(1).getByRole('button', { name: 'Close tab', exact: true }).last().click();
  await pane(1).getByRole('button', { name: 'Close tab', exact: true }).last().click();
  await waitForGuest(window, application, 1, url);

  await visit(1, origin + '/second');
  await pane(1).getByRole('button', { name: 'Back', exact: true }).click();
  await waitForGuest(window, application, 1, url);
  await pane(1).getByRole('button', { name: 'Forward', exact: true }).click();
  await waitForGuest(window, application, 1, origin + '/second');
  await tool('Settings').click();
  await window.getByLabel('Name · 1', { exact: true }).fill('Work');
  await window.getByLabel('Home page · 1', { exact: true }).fill(url);
  await tool('Save settings').click();
  await pane(1).getByText('Work', { exact: true }).waitFor();
  await pane(1).getByRole('button', { name: 'New tab', exact: true }).click();
  await waitForGuest(window, application, 1, url);
  assert.equal(await pane(1).getByRole('tab').count(), 2);
  assert.deepEqual(await getGuest(application, 1, url, stores), ['Profile One', 'deckMarker=Profile-One']);
  await pane(1).getByRole('button', { name: 'Close tab', exact: true }).last().click();
  await waitForGuest(window, application, 1, origin + '/second');
  const saved = JSON.parse(await readFile(path.join(data, 'profiles.json'), 'utf8'));
  assert.deepEqual(saved.profiles[0], { id: 1, name: 'Work', home: url });
  assert.deepEqual(errors, []);

  const source = application.windows().find(page => page.url() === origin + '/second');
  await source.evaluate(() => {
    const link = document.createElement('a');
    link.href = '/signin';
    link.textContent = 'Open in new window';
    document.body.append(link);
  });
  await source.getByRole('link', { name: 'Open in new window' }).click({ modifiers: ['Shift'] });
  const detached = await findPage(application, origin + '/signin');
  await pane(1).getByRole('button', { name: 'Close tab', exact: true }).click();
  await waitForGuest(window, application, 1, url);
  assert.equal(detached.isClosed(), false, 'Shift-click window should survive closing its source tab');
  await detached.close();

  await application.close();
  application = null;
  window = await launch();
  await pane(1).getByText('Work', { exact: true }).waitFor();
  await waitForGuest(window, application, 1, url);
  assert.deepEqual(await getGuest(application, 1, url, stores), ['Profile One', 'deckMarker=Profile-One']);
  await visit(2, url);
  assert.deepEqual(await getGuest(application, 2, url, stores), [null, '']);
});
