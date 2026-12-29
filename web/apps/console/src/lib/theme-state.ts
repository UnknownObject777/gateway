import {
  applyTheme,
  HIGH_CONTRAST_STORAGE_KEY,
  THEME_STORAGE_KEY,
  type ThemePreference
} from '@gateway/ui';

export interface ConsoleThemeState {
  preference: ThemePreference;
  highContrast: boolean;
}

export function syncThemeToDom(preference: ThemePreference, highContrast: boolean): void {
  const prefersDark =
    typeof window !== 'undefined' &&
    Boolean(window.matchMedia?.('(prefers-color-scheme: dark)').matches);
  applyTheme(
    typeof document !== 'undefined' ? document.documentElement : null,
    { preference, highContrast },
    prefersDark
  );
  try {
    localStorage.setItem(THEME_STORAGE_KEY, preference);
    localStorage.setItem(HIGH_CONTRAST_STORAGE_KEY, String(highContrast));
  } catch {
    // ignore storage errors in restricted contexts
  }
}

export function loadSavedThemeState(): ConsoleThemeState {
  let preference: ThemePreference = 'light';
  let highContrast = false;
  try {
    const savedPref = localStorage.getItem(THEME_STORAGE_KEY) as ThemePreference | null;
    const savedHc = localStorage.getItem(HIGH_CONTRAST_STORAGE_KEY) === 'true';
    if (savedPref) preference = savedPref;
    highContrast = savedHc || savedPref === 'high-contrast';
    syncThemeToDom(preference, highContrast);
  } catch {
    // ignore
  }
  return { preference, highContrast };
}

export function selectThemePreference(next: string): ConsoleThemeState {
  const preference = next as ThemePreference;
  const highContrast = preference === 'high-contrast';
  syncThemeToDom(preference, highContrast);
  return { preference, highContrast };
}

export function toggleHighContrast(
  currentPreference: ThemePreference,
  next: boolean
): ConsoleThemeState {
  const preference = !next && currentPreference === 'high-contrast' ? 'light' : currentPreference;
  syncThemeToDom(preference, next);
  return { preference, highContrast: next };
}
