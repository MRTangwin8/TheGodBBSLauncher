import type { InstanceSettings, Settings } from "./api/types";

// 表单里的值和保存后的值写法不同（数字框清空后是空字符串，保存后是 null），
// 保存和「有没有改动」都用这里的写法，免得没改也提示没保存。

/** 空字符串 / 0 / 非数字都视为「自动」 */
function optNumber(v: unknown): number | null {
  const n = Number(v);
  return Number.isFinite(n) && n > 0 ? Math.round(n) : null;
}

export function normalizeSettings(v: Settings): Settings {
  return {
    ...v,
    concurrency: Math.min(256, Math.max(1, Number(v.concurrency) || 8)),
    javaPath: v.javaPath || null,
    memoryMb: optNumber(v.memoryMb),
    windowWidth: optNumber(v.windowWidth),
    windowHeight: optNumber(v.windowHeight),
  };
}

export function normalizeInstance(v: InstanceSettings): InstanceSettings {
  return { ...v, javaPath: v.javaPath || null, memoryMb: optNumber(v.memoryMb) };
}

/** 两份表单保存出来一样不一样 */
export function sameForm<T extends object>(a: T, b: T, normalize: (v: T) => T): boolean {
  const [x, y] = [normalize(a), normalize(b)];
  return (Object.keys({ ...x, ...y }) as (keyof T)[]).every((k) => JSON.stringify(x[k]) === JSON.stringify(y[k]));
}
