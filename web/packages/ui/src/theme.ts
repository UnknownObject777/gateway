export type ThemePreference = 'light' | 'dark' | 'oled-dark' | 'high-contrast' | 'system';
export type ResolvedTheme = 'light' | 'dark' | 'oled-dark';

export interface ThemeConfig {
  preference: ThemePreference;
  highContrast?: boolean;
  textScale?: number;
  appBg?: string;
  appFg?: string;
}

export const THEME_STORAGE_KEY = 'gw-console-theme';
export const HIGH_CONTRAST_STORAGE_KEY = 'gw-console-high-contrast';
export const TEXT_SCALE_STORAGE_KEY = 'gw-console-text-scale';

export function resolveTheme(preference: ThemePreference, prefersDark = false): ResolvedTheme {
  if (preference === 'system') {
    return prefersDark ? 'dark' : 'light';
  }
  if (preference === 'high-contrast') {
    return prefersDark ? 'dark' : 'light';
  }
  return preference;
}

export function applyTheme(
  root: HTMLElement | null | undefined,
  config: ThemeConfig,
  prefersDark = false
): ResolvedTheme {
  if (!root) return resolveTheme(config.preference, prefersDark);

  const highContrast =
    config.highContrast ?? config.preference === 'high-contrast';
  const resolved = resolveTheme(config.preference, prefersDark);
  const isDark = resolved === 'dark' || resolved === 'oled-dark';

  root.classList.toggle('light', !isDark);
  root.classList.toggle('dark', isDark);
  root.classList.toggle('oled-dark', resolved === 'oled-dark');
  root.classList.toggle('high-contrast', highContrast);

  if (typeof config.textScale === 'number' && Number.isFinite(config.textScale)) {
    const clamped = Math.min(1.25, Math.max(0.85, config.textScale));
    root.style.setProperty('--app-text-scale', String(clamped));
  }

  if (config.appBg && config.appFg) {
    root.classList.add('seeded');
    root.style.setProperty('--app-bg', config.appBg);
    root.style.setProperty('--app-fg', config.appFg);
  } else {
    root.classList.remove('seeded');
    root.style.removeProperty('--app-bg');
    root.style.removeProperty('--app-fg');
  }

  return resolved;
}

export const NO_FOUC_THEME_INIT_SCRIPT = `(function(){try{var root=document.documentElement;var pref=localStorage.getItem('${THEME_STORAGE_KEY}')||'light';var hc=localStorage.getItem('${HIGH_CONTRAST_STORAGE_KEY}')==='true'||pref==='high-contrast';var prefersDark=window.matchMedia&&window.matchMedia('(prefers-color-scheme: dark)').matches;var isOled=pref==='oled-dark';var isDark=isOled||pref==='dark'||(pref==='system'&&prefersDark)||(pref==='high-contrast'&&prefersDark);root.classList.toggle('light',!isDark);root.classList.toggle('dark',isDark);root.classList.toggle('oled-dark',isOled);root.classList.toggle('high-contrast',hc);var scale=parseFloat(localStorage.getItem('${TEXT_SCALE_STORAGE_KEY}')||'1');if(!isNaN(scale)){root.style.setProperty('--app-text-scale',String(Math.min(1.25,Math.max(0.85,scale))));}}catch(_e){}})();`;
