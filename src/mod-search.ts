import names from "./mod-names.json";

export type ModName = (typeof names)[number];

const normalize = (s: string) => s.normalize("NFKC").toLowerCase().replace(/[\s\p{P}\p{S}]/gu, "");
const hanCount = (s: string) => s.match(/\p{Script=Han}/gu)?.length ?? 0;
const index = names.map((entry) => ({ entry, zh: normalize(entry.zh), keys: [entry.zh, ...entry.alias].map(normalize) }));
const bySlug = new Map(names.flatMap(({ zh, slugs }) => slugs.map((slug) => [slug, zh] as const)));

export function displayName(slug: string) {
  return bySlug.get(slug.toLowerCase());
}

/** 同一层内保持表中的顺序；单字名不参与模糊匹配，避免把「玉米」识别为 Jade。 */
export function matchModName(query: string): ModName[] {
  const q = normalize(query);
  const count = hanCount(q);
  if (!count) return [];
  const exact = index.find(({ keys }) => keys.includes(q));
  if (exact) return [exact.entry];
  if (count < 2) return [];
  const partial = index.filter(({ keys }) => keys.some((key) => key.includes(q)));
  if (partial.length) return partial.sort((a, b) => a.zh.length - b.zh.length).slice(0, 8).map(({ entry }) => entry);
  const contained = index.filter(({ zh }) => q.includes(zh) && hanCount(zh) >= 2);
  return contained.sort((a, b) => b.zh.length - a.zh.length).slice(0, 1).map(({ entry }) => entry);
}
