import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const names = JSON.parse(await readFile(new URL("../src/mod-names.json", import.meta.url), "utf8"));
const source = await readFile(new URL("../src/mod-search.ts", import.meta.url), "utf8");
const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 } }).outputText;
// data: 模块没有相对路径，把同一张表嵌进去。
const moduleText = js.replace('import names from "./mod-names.json";', () => `const names = ${JSON.stringify(names)};`);
const { matchModName, displayName } = await import(`data:text/javascript;base64,${Buffer.from(moduleText).toString("base64")}`);
const match = (s) => matchModName(s).map((x) => x.en);

test("中文名唯一，英文名、别名和小写 slug 齐全", () => {
  assert.equal(new Set(names.map((x) => x.zh)).size, names.length);
  for (const { en, zh, alias, slugs } of names) {
    assert.ok(en.trim() && zh.trim() && Array.isArray(alias) && alias.every((s) => s.trim()));
    assert.ok(Array.isArray(slugs) && slugs.every((s) => s.trim() && s === s.toLowerCase()), zh);
  }
  assert.equal(displayName("ferrite-core"), "铁氧体磁芯");
  assert.equal(displayName("ferritecore"), "铁氧体磁芯");
});

test("精确、别名、全角空格和标点优先于部分命中", () => {
  assert.deepEqual(match("机械动力"), ["Create"]);
  assert.deepEqual(match("铁氧体核心"), ["FerriteCore"]);
  assert.deepEqual(match("ＩＲｉｓ　· 光影"), ["Iris Shaders"]);
});

test("部分匹配短名优先、最多八个；没有候选时取查询中最长的中文名", () => {
  assert.deepEqual(match("剔除").slice(0, 2), ["Entity Culling", "More Culling"]);
  assert.equal(match("机械").length, 8);
  assert.deepEqual(match("机械动力 附属"), ["Create"]);
  assert.deepEqual(match("机械动力：大炮 教程"), ["Create: Big Cannons"]);
});

test("单字只精确匹配，纯英文、空白和未收录词不改写", () => {
  for (const [q, en] of [["钠", "Sodium"], ["锂", "Lithium"], ["玉", "Jade"]]) assert.deepEqual(match(q), [en]);
  for (const q of ["机", "钠模组", "Sodium", "Create", "　", "未收录的名字"]) assert.deepEqual(match(q), []);
});
