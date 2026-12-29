import type { en } from './en.js';

export type ConsoleLocale = 'en' | 'zh-CN';

export const LOCALE_STORAGE_KEY = 'gw-console-locale';

export type WidenStrings<T> = {
  [K in keyof T]: T[K] extends string ? string : WidenStrings<T[K]>;
};

export type TranslationCatalog = WidenStrings<typeof en>;
