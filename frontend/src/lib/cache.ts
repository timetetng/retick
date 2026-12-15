/** 极简内存缓存：页面切走再切回来直接显示上次数据，后台再刷新 */
const store = new Map<string, unknown>()

export function cacheGet<T>(key: string): T | undefined {
  return store.get(key) as T | undefined
}

export function cacheSet(key: string, value: unknown) {
  store.set(key, value)
}

export function cacheClear(prefix?: string) {
  if (!prefix) { store.clear(); return }
  for (const k of [...store.keys()]) if (k.startsWith(prefix)) store.delete(k)
}
