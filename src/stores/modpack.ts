import { defineStore } from "pinia";
import { ref } from "vue";
import type { ModpackReport, PackPlatform } from "../api/types";

/** 等待导入的整合包文件（按钮选择或拖进窗口） */
export const useModpackStore = defineStore("modpack", () => {
  const importPath = ref<string | null>(null);
  const downloaded = ref<{ path: string; origin: PackPlatform }>();
  const reports = ref<ModpackReport[]>([]);
  const updating = ref<string[]>([]);
  const revision = ref(new Map<string, number>());
  return { importPath, downloaded, reports, updating, revision };
});
