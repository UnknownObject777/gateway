export function mergeLabels<T extends object>(defaults: T, overrides?: Partial<T>): T {
  const result = { ...defaults };
  if (!overrides) return result;
  for (const key of Object.keys(overrides) as Array<keyof T>) {
    const value = overrides[key];
    if (value !== undefined) {
      result[key] = value as T[keyof T];
    }
  }
  return result;
}
