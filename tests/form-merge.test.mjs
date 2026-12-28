import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

const source = await readFile(new URL("../src/form-merge.ts", import.meta.url), "utf8");
const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 } }).outputText;
const { mergeForm } = await import(`data:text/javascript;base64,${Buffer.from(js).toString("base64")}`);

test("别处保存设置时，没保存的改动留着，其余字段跟着更新", () => {
  const base = { concurrency: 8, language: "auto", buttons: { quick: [] }, gameDir: "A" };
  const form = { ...base, concurrency: 33 };
  const next = { ...base, language: "en", gameDir: "B" };
  assert.deepEqual(mergeForm(form, base, next), { concurrency: 33, language: "en", buttons: { quick: [] }, gameDir: "B" });
});

test("没改过就完全等于新设置", () => {
  const base = { a: 1, b: null };
  assert.deepEqual(mergeForm({ ...base }, base, { a: 2, b: "x" }), { a: 2, b: "x" });
});
