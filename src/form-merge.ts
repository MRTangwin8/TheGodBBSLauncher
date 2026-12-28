/**
 * 设置在别处变了（比如切语言、点开关立刻保存），把新值合进正在填的表单：
 * 用户改过、还没保存的字段保持不动，其余跟着更新。
 */
export function mergeForm<T extends object>(form: T, base: T, next: T): T {
  const out = { ...next };
  for (const key of Object.keys(form) as (keyof T)[]) {
    if (JSON.stringify(form[key]) !== JSON.stringify(base[key])) out[key] = form[key];
  }
  return out;
}
