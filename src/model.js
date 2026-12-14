const MAX_PROFILES = 6;
const LAYOUTS = [1, 2, 4, 6];
const HOME = 'profiledeck://home/';

function defaultProfile(id) {
  return { id, name: 'Profile ' + id, home: HOME };
}

function defaultConfig() {
  return { profiles: Array.from({ length: 4 }, (_, index) => defaultProfile(index + 1)), active: 1, layout: 4 };
}

function webURL(value) {
  try {
    const url = new URL(value);
    if (['http:', 'https:'].includes(url.protocol) && !url.username && !url.password) return url.href;
  } catch {}
  return null;
}

function homeURL(value) {
  return value === HOME ? HOME : webURL(value);
}

function searchURL(text) {
  return 'https://www.bing.com/search?' + new URLSearchParams({ q: text.trim() });
}

function addressURL(input) {
  const value = input.trim();
  if (!value) return null;
  if (value === HOME) return HOME;
  const url = webURL(value);
  if (url) return url;
  if (/^(?:localhost|(?:[\p{L}\p{N}\p{M}-]+\.)+[\p{L}\p{N}\p{M}-]+)(?::\d+)?(?:[/?#]\S*)?$/iu.test(value)) {
    const inferred = webURL((/^localhost(?=[:/?#]|$)/i.test(value) ? 'http://' : 'https://') + value);
    return inferred || searchURL(value);
  }
  if (/^[a-z][a-z0-9+.-]*:/i.test(value)) return null;
  return searchURL(value);
}

function restoreConfig(value) {
  if (!Array.isArray(value?.profiles)) return defaultConfig();
  const profiles = [];
  for (const { id, name, home } of value.profiles.slice(0, MAX_PROFILES).filter(item => item && typeof item === 'object')) {
    if (!Number.isInteger(id) || id < 1 || id > MAX_PROFILES || profiles.some(profile => profile.id === id)) continue;
    profiles.push({ id, name: typeof name === 'string' && name.trim() ? name.trim().slice(0, 32) : defaultProfile(id).name, home: homeURL(home) || HOME });
  }
  if (!profiles.length) return defaultConfig();
  profiles.sort((a, b) => a.id - b.id);
  return { profiles, active: profiles.some(profile => profile.id === value.active) ? value.active : profiles[0].id, layout: LAYOUTS.includes(value.layout) ? value.layout : 4 };
}

function visibleProfiles(config) {
  const index = config.profiles.findIndex(profile => profile.id === config.active);
  const start = Math.floor(Math.max(index, 0) / config.layout) * config.layout;
  return config.profiles.slice(start, start + config.layout);
}

module.exports = { MAX_PROFILES, LAYOUTS, HOME, defaultProfile, defaultConfig, restoreConfig, visibleProfiles, addressURL, homeURL, webURL, searchURL };
