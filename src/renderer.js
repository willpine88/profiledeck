const $ = id => document.getElementById(id);
const colors = ['#f5a764', '#72b3fa', '#6ed8b3', '#b99bfc', '#f188a5', '#e5cd76'];
const icons = {
  plus: '<path d="M12 5v14M5 12h14"/>',
  search: '<circle cx="10.8" cy="10.8" r="5.8"/><path d="m15 15 4.5 4.5"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="M19.3 13.5l1.2 1-.9 2.2-1.6-.1-1.4 1.4.1 1.6-2.2.9-1-1.2h-3l-1 1.2-2.2-.9.1-1.6L6 16.6l-1.6.1-.9-2.2 1.2-1v-3l-1.2-1 .9-2.2 1.6.1L7.4 6l-.1-1.6 2.2-.9 1 1.2h3l1-1.2 2.2.9-.1 1.6L18 7.4l1.6-.1.9 2.2-1.2 1z"/>',
  back: '<path d="m12 6-6 6 6 6M6 12h13"/>',
  forward: '<path d="m12 6 6 6-6 6M18 12H5"/>',
  reload: '<path d="M20 10a8 8 0 1 0-1 7M20 4v6h-6"/>',
  globe: '<circle cx="12" cy="12" r="8"/><path d="M4 12h16m-8-8a12 12 0 0 0 0 16m0-16a12 12 0 0 1 0 16"/>',
  close: '<path d="m7 7 10 10M17 7 7 17"/>',
};
let state;
let boundsFrame;
const panes = new Map();

function icon(name) {
  return '<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">' + icons[name] + '</svg>';
}

function button(label, content, click, className = '') {
  const item = document.createElement('button');
  item.type = 'button';
  item.title = label;
  item.setAttribute('aria-label', label);
  item.className = className;
  item.innerHTML = content;
  item.addEventListener('click', click);
  return item;
}

function act(type, id, value, tabId) {
  return window.deck.action({ type, id, value, tabId });
}

function queueBounds() {
  if (boundsFrame) return;
  boundsFrame = requestAnimationFrame(() => {
    boundsFrame = null;
    const bounds = {};
    if (!document.querySelector('dialog[open]')) {
      for (const [id, pane] of panes) {
        const box = pane.viewport.getBoundingClientRect();
        const x = Math.ceil(box.left);
        const y = Math.ceil(box.top);
        bounds[id] = { x, y, width: Math.floor(box.right) - x, height: Math.floor(box.bottom) - y };
      }
    }
    window.deck.bounds(bounds);
  });
}

const layoutButtons = [1, 2, 4, 6].map(count => {
  const cols = count === 1 ? 1 : count === 6 ? 3 : 2;
  const miniGrid = '<span class="mini-grid" style="--columns:' + cols + '">' + '<i></i>'.repeat(count) + '</span>';
  const item = button('Layout: ' + count + (count === 1 ? ' pane' : ' panes'), miniGrid, () => act('layout', null, count));
  $('layouts').append(item);
  return [count, item];
});

const profiles = Array.from({ length: 6 }, (_, index) => {
  const id = index + 1;
  const item = button('Profile ' + id, String(id), () => act('profile', id), 'pill');
  item.style.setProperty('--profile-color', colors[index]);
  $('profiles').append(item);
  return item;
});

const add = button('Add profile', icon('plus'), () => act('add'));
const search = button('Search', icon('search'), () => openDialog($('search-dialog')));
const settings = button('Settings', icon('settings'), openSettings);
$('tools').append(add, search, settings);

function makePane(id) {
  const pane = document.createElement('section');
  pane.className = 'pane';
  pane.dataset.profile = id;
  pane.style.setProperty('--profile-color', colors[id - 1]);
  const tabbar = document.createElement('div');
  tabbar.className = 'tabbar';
  const tabs = document.createElement('div');
  tabs.className = 'tabs';
  tabs.setAttribute('role', 'tablist');
  tabbar.append(tabs, button('New tab', icon('plus'), () => act('new-tab', id), 'tab-add'));
  const form = document.createElement('form');
  form.className = 'navigation';
  const back = button('Back', icon('back'), () => act('back', id));
  const forward = button('Forward', icon('forward'), () => act('forward', id));
  const reload = button('Reload', icon('reload'), () => act('reload', id));
  const address = document.createElement('label');
  address.className = 'address';
  address.innerHTML = icon('globe');
  const input = document.createElement('input');
  input.type = 'text';
  input.spellcheck = false;
  input.autocomplete = 'off';
  input.placeholder = 'Search or enter address';
  input.setAttribute('aria-label', 'Address for profile ' + id);
  address.append(input);
  const badge = document.createElement('span');
  badge.className = 'badge';
  const viewport = document.createElement('div');
  viewport.className = 'viewport';
  const fallback = document.createElement('div');
  fallback.className = 'fallback';
  fallback.hidden = true;
  const heading = document.createElement('strong');
  heading.textContent = 'This page couldn’t be loaded';
  const error = document.createElement('span');
  fallback.append(heading, error, button('Retry', 'Try again', () => act('reload', id), 'primary'));
  viewport.append(fallback);
  form.append(back, forward, reload, address, badge);
  pane.append(tabbar, form, viewport);
  form.addEventListener('submit', async event => {
    event.preventDefault();
    if (!await act('navigate', id, input.value)) {
      input.setCustomValidity('Enter an HTTP(S) address or a search term.');
      input.reportValidity();
    } else input.blur();
  });
  input.addEventListener('input', () => input.setCustomValidity(''));
  input.addEventListener('focus', () => { if (state.active !== id) act('profile', id); });
  input.addEventListener('blur', () => {
    input.setCustomValidity('');
    const browser = state.browsers[id];
    const tab = browser.tabs.find(item => item.id === browser.activeTab);
    if (tab) input.value = tab.url;
  });
  return { pane, viewport, tabs, input, badge, fallback, error, back, forward, reload, tabElements: new Map() };
}

function updateTabs(pane, browser, id) {
  const current = new Set(browser.tabs.map(tab => tab.id));
  for (const [tabId, item] of pane.tabElements) {
    if (current.has(tabId)) continue;
    item.wrapper.remove();
    pane.tabElements.delete(tabId);
  }
  for (const tab of browser.tabs) {
    if (!pane.tabElements.has(tab.id)) {
      const wrapper = document.createElement('div');
      wrapper.className = 'tab';
      const select = button('Select tab', icon('globe') + '<span></span>', () => act('select-tab', id, null, tab.id), 'tab-select');
      select.setAttribute('role', 'tab');
      wrapper.append(select, button('Close tab', icon('close'), () => act('close-tab', id, null, tab.id), 'tab-close'));
      pane.tabs.append(wrapper);
      pane.tabElements.set(tab.id, { wrapper, select, title: select.querySelector('span') });
    }
    const item = pane.tabElements.get(tab.id);
    const selected = tab.id === browser.activeTab;
    item.wrapper.classList.toggle('selected', selected);
    item.select.setAttribute('aria-selected', selected);
    item.select.setAttribute('aria-label', tab.title);
    item.select.title = tab.title;
    item.title.textContent = tab.title;
  }
}

function render(next) {
  if (!next) return;
  state = next;
  $('count').textContent = next.profiles.length + '/6';
  for (const [index, item] of profiles.entries()) {
    const profile = next.profiles.find(profile => profile.id === index + 1);
    item.disabled = !profile;
    item.setAttribute('aria-pressed', next.active === index + 1);
    item.title = profile?.name || 'Unused profile slot ' + (index + 1);
  }
  for (const [count, item] of layoutButtons) item.setAttribute('aria-pressed', next.layout === count);
  add.disabled = next.profiles.length === 6;
  $('status').textContent = 'PROFILE ' + String(next.active).padStart(2, '0') + ' ACTIVE';
  const grid = $('grid');
  grid.dataset.layout = next.layout;
  for (const empty of grid.querySelectorAll('.empty')) empty.remove();
  for (const [id, pane] of panes) {
    if (next.visible.includes(id)) continue;
    pane.pane.remove();
    panes.delete(id);
  }
  for (const id of next.visible) {
    if (!panes.has(id)) {
      const pane = makePane(id);
      panes.set(id, pane);
      const successor = [...grid.children].find(child => Number(child.dataset.profile) > id);
      grid.insertBefore(pane.pane, successor || null);
    }
    const pane = panes.get(id);
    const profile = next.profiles.find(item => item.id === id);
    const browser = next.browsers[id];
    const tab = browser.tabs.find(item => item.id === browser.activeTab);
    pane.pane.classList.toggle('active', id === next.active);
    pane.pane.setAttribute('aria-label', profile.name);
    pane.badge.textContent = profile.name;
    pane.badge.title = profile.name;
    updateTabs(pane, browser, id);
    if (document.activeElement !== pane.input) pane.input.value = tab.url;
    pane.back.disabled = !tab.back;
    pane.forward.disabled = !tab.forward;
    pane.reload.classList.toggle('loading', tab.loading);
    pane.fallback.hidden = !tab.error;
    pane.error.textContent = tab.error;
  }
  for (let index = next.visible.length; index < next.layout; index++) {
    const empty = document.createElement('div');
    empty.className = 'empty';
    if (next.profiles.length < 6) empty.append(button('Add another profile', icon('plus') + ' Add profile', () => act('add')));
    else empty.textContent = 'Select another profile to change groups';
    grid.append(empty);
  }
  queueBounds();
}

function openDialog(dialog) {
  window.deck.bounds({});
  dialog.showModal();
}

function openSettings() {
  $('settings-fields').replaceChildren();
  $('settings-error').hidden = true;
  for (const profile of state.profiles) {
    const row = document.createElement('div');
    row.className = 'settings-row';
    row.dataset.profile = profile.id;
    for (const [key, caption] of [['name', 'Name'], ['home', 'Home page']]) {
      const label = document.createElement('label');
      label.textContent = caption + ' · ' + profile.id;
      const input = document.createElement('input');
      input.name = key;
      input.required = true;
      if (key === 'name') input.maxLength = 32;
      input.value = profile[key];
      label.append(input);
      row.append(label);
    }
    $('settings-fields').append(row);
  }
  openDialog($('settings-dialog'));
}

for (const dialog of document.querySelectorAll('dialog')) {
  dialog.querySelector('.cancel').addEventListener('click', () => dialog.close());
  dialog.addEventListener('close', queueBounds);
}
$('search-form').addEventListener('submit', event => {
  event.preventDefault();
  const query = $('query').value.trim();
  if (!query) return;
  act('search', null, query);
  $('query').value = '';
  $('search-dialog').close();
});
$('settings-form').addEventListener('submit', async event => {
  event.preventDefault();
  const value = [...$('settings-fields').children].map(row => ({
    id: Number(row.dataset.profile),
    name: row.querySelector('[name=name]').value,
    home: row.querySelector('[name=home]').value,
  }));
  if (await act('settings', null, value)) $('settings-dialog').close();
  else $('settings-error').hidden = false;
});
new ResizeObserver(queueBounds).observe($('grid'));
window.deck.subscribe(render);
window.deck.get().then(render);
