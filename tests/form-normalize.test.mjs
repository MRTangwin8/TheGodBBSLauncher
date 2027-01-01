import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import ts from "typescript";

async function load(name) {
  const source = await readFile(new URL(`../src/${name}.ts`, import.meta.url), "utf8");
  const js = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 } }).outputText;
  return import(`data:text/javascript;base64,${Buffer.from(js).toString("base64")}`);
}
const { normalizeInstance, normalizeSettings, sameForm } = await load("form-normalize");
const { isChineseModQuery } = await load("mod-query");

const saved = { concurrency: 32, javaPath: null, memoryMb: null, windowWidth: null, windowHeight: null, jvmArgs: "", buttons: { quick: [] } };

test("清空数字框、清空 Java 路径不算改动", () => {
  const form = { buttons: { quick: [] }, ...saved, memoryMb: "", windowWidth: "", windowHeight: 0, javaPath: "" };
  assert.equal(sameForm(form, saved, normalizeSettings), true);
  assert.deepEqual(normalizeSettings(form), saved);
  const inst = { isolated: false, javaPath: null, memoryMb: null, jvmArgs: "", gameArgs: "" };
  assert.equal(sameForm({ ...inst, memoryMb: "", javaPath: "" }, inst, normalizeInstance), true);
});

test("真的改了就算改动", () => {
  for (const patch of [{ memoryMb: 6144 }, { memoryMb: "6144" }, { windowWidth: 1280 }, { javaPath: "C:/java.exe" }, { jvmArgs: "-Xss4m" }, { concurrency: 8 }])
    assert.equal(sameForm({ ...saved, ...patch }, saved, normalizeSettings), false, JSON.stringify(patch));
  assert.equal(normalizeSettings({ ...saved, concurrency: 9999 }).concurrency, 256);
  assert.equal(normalizeSettings({ ...saved, concurrency: "" }).concurrency, 8);
});

test("日文界面输入的汉字不当成中文模组名", () => {
  assert.equal(isChineseModQuery("工業", "ja"), false);
  assert.equal(isChineseModQuery("工业", "zh-CN"), true);
  assert.equal(isChineseModQuery("工业", "en"), true, "英文界面下输入汉字的多半是中文玩家");
  assert.equal(isChineseModQuery("sodium", "zh-CN"), false);
});
