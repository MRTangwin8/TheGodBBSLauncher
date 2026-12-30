import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { api } from "../api";
import type { Account, AccountKind, Skin } from "../api/types";
import { t } from "../i18n";

export const kindLabel = (kind: AccountKind) => t(`accountKind.${kind}`);

export const useAccountsStore = defineStore("accounts", () => {
  const accounts = ref<Account[]>([]);
  const selectedId = ref<string | null>(null);
  const selected = computed(() => accounts.value.find((a) => a.id === selectedId.value) ?? null);
  /** 账号 id → 皮肤（null 表示没有皮肤或读取失败） */
  const skins = ref<Record<string, Skin | null>>({});
  const loading = new Set<string>();

  async function loadSkin(a: Account) {
    if (a.kind === "offline" || a.id in skins.value || loading.has(a.id)) return;
    loading.add(a.id);
    try {
      const skin = await api.accountSkin(a.id).catch(() => null);
      // 等待期间换肤或恢复默认的结果优先，包括显式写入的 null。
      if (!(a.id in skins.value)) skins.value[a.id] = skin;
    } finally {
      loading.delete(a.id);
    }
  }

  async function load() {
    const list = await api.listAccounts();
    accounts.value = list.accounts;
    selectedId.value = list.selected;
  }

  async function select(id: string) {
    await api.selectAccount(id);
    selectedId.value = id;
  }

  async function remove(id: string) {
    await api.removeAccount(id);
    await load();
  }

  async function rename(id: string, name: string) {
    await api.renameOfflineAccount(id, name);
    await load();
  }

  /** 新增账号的命令都会把它设为当前账号，完成后统一刷新 */
  async function added(_: Account) {
    await load();
  }

  return { accounts, selectedId, selected, skins, load, loadSkin, select, remove, rename, added };
});
