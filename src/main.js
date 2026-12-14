const { app, BrowserWindow, WebContentsView, ipcMain, protocol, session } = require('electron');
const fs = require('node:fs');
const path = require('node:path');
const { MAX_PROFILES, LAYOUTS, HOME, defaultProfile, defaultConfig, restoreConfig, visibleProfiles, addressURL, homeURL, webURL, searchURL } = require('./model');

protocol.registerSchemesAsPrivileged([{ scheme: 'profiledeck', privileges: { standard: true, secure: true } }]);
if (process.env.PROFILEDECK_DATA_DIR) app.setPath('userData', path.resolve(process.env.PROFILEDECK_DATA_DIR));

let win;
let config;
let configPath;
let tabSequence = 0;
const browsers = new Map();
const attached = new Set();
const partitions = new Map();

function saveConfig() {
  const temp = configPath + '.tmp';
  fs.writeFileSync(temp, JSON.stringify(config, null, 2) + '\n');
  fs.renameSync(temp, configPath);
}

function profileSession(id) {
  if (partitions.has(id)) return partitions.get(id);
  const partition = session.fromPartition('persist:profile-' + id);
  const ua = partition.getUserAgent().replace(/\s(?:Electron|ProfileDeck)\/[\w.]+/gi, '');
  partition.setUserAgent(ua + ' Edg/' + process.versions.chrome);
  partition.setPermissionRequestHandler((_contents, _permission, callback) => callback(false));
  partition.setPermissionCheckHandler(() => false);
  partition.protocol.handle('profiledeck', request => {
    const url = new URL(request.url);
    if (url.hostname !== 'home') return new Response('Not found', { status: 404 });
    if (url.pathname === '/home.css' || url.pathname === '/home.js') {
      const type = url.pathname.endsWith('.css') ? 'text/css' : 'text/javascript';
      return new Response(fs.readFileSync(path.join(__dirname, url.pathname.slice(1))), { headers: { 'Content-Type': type } });
    }
    if (url.pathname !== '/') return new Response('Not found', { status: 404 });
    return new Response(fs.readFileSync(path.join(__dirname, 'home.html')), {
      headers: {
        'Content-Type': 'text/html; charset=utf-8',
        'Content-Security-Policy': "default-src 'none'; style-src 'self' 'unsafe-inline'; script-src 'self'; form-action https://www.bing.com; base-uri 'none'",
      },
    });
  });
  partitions.set(id, partition);
  return partition;
}

function displayURL(url) {
  return url.startsWith(HOME) ? HOME : url;
}

function allowedNavigation(url) {
  return url === HOME || Boolean(webURL(url));
}

function restrictNavigation(contents, allows) {
  for (const event of ['will-navigate', 'will-redirect']) {
    contents.on(event, navigation => {
      if (!allows(navigation.url)) navigation.preventDefault();
    });
  }
}

function popupTitle(url, pageTitle = '') {
  const origin = webURL(url) ? new URL(url).origin : 'about:blank';
  const title = pageTitle.replace(/[\p{Cc}\p{Bidi_Control}]/gu, '').trim();
  return title ? origin + ' — ' + title : origin;
}

function openProfileTab(profileId, url, disposition) {
  const profile = config.profiles.find(item => item.id === profileId);
  makeTab(profile, url, disposition !== 'background-tab');
}

function navigate(tab, url) {
  tab.url = url;
  tab.error = '';
  tab.loading = true;
  tab.view.webContents.loadURL(url === HOME ? HOME + '?profile=' + tab.profileId : url).catch(() => {});
  publish();
}

function makeTab(profile, url = profile.home, select = true) {
  const browser = browsers.get(profile.id);
  const webPreferences = { session: profileSession(profile.id), sandbox: true, contextIsolation: true, nodeIntegration: false };
  const view = new WebContentsView({ webPreferences });
  const wc = view.webContents;
  const tab = { id: ++tabSequence, profileId: profile.id, view, url, loading: false, error: '' };
  browser.tabs.push(tab);
  if (select) browser.activeTab = tab.id;
  for (const event of ['did-navigate', 'did-navigate-in-page']) {
    wc.on(event, (_event, target, isMainFrame) => {
      if (event === 'did-navigate-in-page' && !isMainFrame) return;
      tab.url = displayURL(target);
      tab.error = '';
      publish();
    });
  }
  wc.on('page-title-updated', publish);
  wc.on('did-start-loading', () => { tab.loading = true; publish(); });
  wc.on('did-stop-loading', () => { tab.loading = false; publish(); });
  wc.on('did-fail-load', (_event, code, description, target, mainFrame) => {
    if (!mainFrame || code === -3) return;
    tab.url = displayURL(target);
    tab.loading = false;
    tab.error = description;
    publish();
  });
  wc.on('render-process-gone', () => { tab.error = 'The page closed unexpectedly.'; tab.loading = false; publish(); });
  restrictNavigation(wc, url => allowedNavigation(url) || url.startsWith(HOME + '?profile='));
  wc.setWindowOpenHandler(({ url, disposition, features, postBody }) => {
    const target = webURL(url);
    if (postBody || disposition === 'new-window') {
      if (target || url === 'about:blank') {
        const detached = disposition === 'new-window' && !features && !postBody;
        return {
          action: 'allow',
          outlivesOpener: detached,
          overrideBrowserWindowOptions: {
            parent: detached ? undefined : win,
            autoHideMenuBar: true,
            title: popupTitle(url),
            webPreferences,
          },
        };
      }
    } else if (target) {
      openProfileTab(profile.id, target, disposition);
    }
    return { action: 'deny' };
  });
  wc.on('did-create-window', popup => {
    const contents = popup.webContents;
    restrictNavigation(contents, url => url === 'about:blank' || Boolean(webURL(url)));
    contents.setWindowOpenHandler(({ url, disposition, postBody }) => {
      const target = webURL(url);
      if (!postBody && target && ['foreground-tab', 'background-tab'].includes(disposition)) {
        if (disposition === 'foreground-tab' || !win) {
          config.active = profile.id;
          saveConfig();
          if (!win) createWindow();
          else {
            ensureVisible();
            if (win.isMinimized()) win.restore();
            win.focus();
          }
        }
        openProfileTab(profile.id, target, disposition);
      }
      return { action: 'deny' };
    });
    contents.on('did-navigate', (_event, url) => popup.setTitle(popupTitle(url, contents.getTitle())));
    popup.on('page-title-updated', (event, title) => {
      event.preventDefault();
      popup.setTitle(popupTitle(contents.getURL(), title));
    });
  });
  wc.on('focus', () => {
    if (!attached.has(view) || config.active === profile.id) return;
    config.active = profile.id;
    saveConfig();
    publish();
  });
  navigate(tab, url);
  return tab;
}

function ensureVisible() {
  for (const profile of visibleProfiles(config)) {
    if (browsers.has(profile.id)) continue;
    browsers.set(profile.id, { tabs: [], activeTab: null });
    makeTab(profile);
  }
}

function state() {
  return {
    ...config,
    visible: visibleProfiles(config).map(profile => profile.id),
    browsers: Object.fromEntries(Array.from(browsers, ([id, browser]) => [id, {
      activeTab: browser.activeTab,
      tabs: browser.tabs.map(tab => {
        const wc = tab.view.webContents;
        return {
          id: tab.id, url: tab.url, title: wc.getTitle() || (tab.url === HOME ? 'New tab' : tab.url),
          back: wc.navigationHistory.canGoBack(), forward: wc.navigationHistory.canGoForward(),
          loading: tab.loading, error: tab.error,
        };
      }),
    }])),
  };
}

function publish() {
  if (!win || win.isDestroyed() || win.webContents.isDestroyed()) return;
  if (visibleProfiles(config).some(profile => !browsers.has(profile.id))) return;
  win.setTitle('ProfileDeck (' + config.profiles.length + '/6) - ' + config.active);
  win.webContents.send('deck:state', state());
}

function applyBounds(rectangles) {
  const desired = new Set();
  const [width, height] = win.getContentSize();
  for (const { id } of visibleProfiles(config)) {
    const browser = browsers.get(id);
    const tab = browser?.tabs.find(item => item.id === browser.activeTab);
    const bounds = rectangles?.[id];
    if (!tab || tab.error || !bounds || !['x', 'y', 'width', 'height'].every(key => Number.isInteger(bounds[key]))) continue;
    if (bounds.x < 0 || bounds.y < 0 || bounds.width < 1 || bounds.height < 1 || bounds.x + bounds.width > width || bounds.y + bounds.height > height) continue;
    desired.add(tab.view);
    tab.view.setBounds(bounds);
  }
  for (const view of attached) {
    if (desired.has(view)) continue;
    win.contentView.removeChildView(view);
    attached.delete(view);
  }
  for (const view of desired) {
    if (attached.has(view)) continue;
    win.contentView.addChildView(view);
    attached.add(view);
  }
}

function closeTab(profile, browser, tab) {
  const index = browser.tabs.indexOf(tab);
  browser.tabs.splice(index, 1);
  if (attached.delete(tab.view)) win.contentView.removeChildView(tab.view);
  tab.view.webContents.close();
  if (!browser.tabs.length) makeTab(profile);
  else if (browser.activeTab === tab.id) browser.activeTab = browser.tabs[Math.max(0, index - 1)].id;
}

function action(data) {
  const { type, id, tabId, value } = data;
  const profile = config.profiles.find(item => item.id === (id ?? config.active));
  const browser = browsers.get(profile?.id);
  const tab = browser?.tabs.find(item => item.id === browser.activeTab);
  switch (type) {
    case 'profile':
      if (profile) config.active = profile.id;
      break;
    case 'layout':
      if (LAYOUTS.includes(value)) config.layout = value;
      break;
    case 'add': {
      const next = Array.from({ length: MAX_PROFILES }, (_, index) => index + 1).find(number => !config.profiles.some(item => item.id === number));
      if (next) {
        config.profiles.push(defaultProfile(next));
        config.profiles.sort((a, b) => a.id - b.id);
        config.active = next;
      }
      break;
    }
    case 'settings': {
      if (!Array.isArray(value) || value.length !== config.profiles.length) return false;
      const updates = config.profiles.map(({ id }) => value.find(item => item?.id === id));
      if (!updates.every(item => typeof item?.name === 'string' && item.name.trim() && typeof item?.home === 'string' && homeURL(item.home.trim()))) return false;
      config.profiles = updates.map(item => ({ id: item.id, name: item.name.trim().slice(0, 32), home: homeURL(item.home.trim()) }));
      break;
    }
    default: {
      if (!tab) return false;
      const match = browser.tabs.find(item => item.id === tabId);
      const wc = tab.view.webContents;
      switch (type) {
        case 'new-tab': makeTab(profile); break;
        case 'select-tab': if (match) browser.activeTab = match.id; break;
        case 'close-tab': if (match) closeTab(profile, browser, match); break;
        case 'navigate': {
          const url = typeof value === 'string' && addressURL(value);
          if (!url) return false;
          navigate(tab, url);
          break;
        }
        case 'search': if (typeof value === 'string' && value.trim()) navigate(tab, searchURL(value)); break;
        case 'back': if (wc.navigationHistory.canGoBack()) wc.navigationHistory.goBack(); break;
        case 'forward': if (wc.navigationHistory.canGoForward()) wc.navigationHistory.goForward(); break;
        case 'reload': if (tab.error) navigate(tab, tab.url); else wc.reload(); break;
        default: return false;
      }
      if (config.active !== profile.id) {
        config.active = profile.id;
        saveConfig();
      }
      publish();
      return true;
    }
  }
  saveConfig();
  ensureVisible();
  publish();
  return true;
}

function createWindow() {
  win = new BrowserWindow({
    width: 1420, height: 930, minWidth: 780, minHeight: 580, backgroundColor: '#101319', show: false,
    title: 'ProfileDeck',
    webPreferences: { preload: path.join(__dirname, 'preload.js'), sandbox: true, contextIsolation: true, nodeIntegration: false },
  });
  win.removeMenu();
  win.webContents.on('will-navigate', event => event.preventDefault());
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.on('page-title-updated', event => event.preventDefault());
  win.on('closed', () => {
    win = null;
    attached.clear();
    const closing = [...browsers.values()];
    browsers.clear();
    for (const browser of closing) {
      for (const tab of browser.tabs) if (!tab.view.webContents.isDestroyed()) tab.view.webContents.close();
    }
  });
  ensureVisible();
  win.loadFile(path.join(__dirname, 'index.html'));
  win.once('ready-to-show', () => win.show());
}

function trusted(event) {
  return win && event.sender === win.webContents && event.senderFrame === win.webContents.mainFrame;
}

if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on('second-instance', () => {
    if (!win) {
      if (app.isReady() && config) createWindow();
      return;
    }
    if (win.isMinimized()) win.restore();
    win.show();
    win.focus();
  });

  app.whenReady().then(() => {
    configPath = path.join(app.getPath('userData'), 'profiles.json');
    fs.mkdirSync(path.dirname(configPath), { recursive: true });
    try {
      config = restoreConfig(JSON.parse(fs.readFileSync(configPath, 'utf8')));
    } catch {
      config = defaultConfig();
    }
    ipcMain.handle('deck:get', event => trusted(event) ? state() : null);
    ipcMain.handle('deck:action', (event, data) => Boolean(trusted(event) && data && action(data)));
    ipcMain.on('deck:bounds', (event, rectangles) => { if (trusted(event)) applyBounds(rectangles); });
    createWindow();
    app.on('activate', () => { if (!win) createWindow(); });
  });

  app.on('window-all-closed', () => { if (process.platform !== 'darwin') app.quit(); });
}
