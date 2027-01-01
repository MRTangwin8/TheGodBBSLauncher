<script setup lang="ts">
import { onMounted, ref } from "vue";
import { open } from "@tauri-apps/plugin-dialog";
import { api, inTauri } from "../api";
import type { Account, SkinPreview } from "../api/types";
import { errText, t } from "../i18n";
import { useAccountsStore } from "../stores/accounts";
import { ask } from "../utils";
import AccountAvatar from "./AccountAvatar.vue";
import SkinView from "./SkinView.vue";

const props = defineProps<{ account: Account }>();
const emit = defineEmits<{ close: [] }>();
const store = useAccountsStore();
const dialog = ref<HTMLDialogElement>();
const file = ref<(SkinPreview & { path: string }) | null>(null);
const slim = ref(false);
const busy = ref<"choose" | "upload" | "reset" | null>(null);
const error = ref("");
const success = ref(false);
onMounted(() => dialog.value?.showModal());

function close() {
  if (!busy.value) emit("close");
}

async function detectSlim(preview: SkinPreview) {
  if (preview.height === 32) return false;
  const img = new Image();
  img.src = preview.dataUrl;
  try {
    await img.decode();
  } catch {
    throw new Error(t("err.skin.invalid"));
  }
  const ctx = document.createElement("canvas").getContext("2d")!;
  ctx.drawImage(img, 54, 20, 1, 1, 0, 0, 1, 1);
  return ctx.getImageData(0, 0, 1, 1).data[3] === 0;
}

async function choose() {
  if (busy.value) return;
  busy.value = "choose";
  try {
    const path = inTauri ? await open({ filters: [{ name: t("theme.image"), extensions: ["png"] }] }) : "skin.png";
    if (!path) return;
    file.value = null;
    slim.value = false;
    success.value = false;
    error.value = "";
    const preview = await api.skinFilePreview(path);
    slim.value = await detectSlim(preview);
    file.value = { ...preview, path };
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = null;
  }
}

async function apply(action: "upload" | "reset") {
  if (busy.value) return;
  busy.value = action;
  try {
    const { id, name } = props.account;
    if (action === "reset" && !(await ask(t("skin.confirmReset", { name })))) return;
    success.value = false;
    error.value = "";
    if (action === "reset") store.skins[id] = await api.accountSkinReset(id);
    else if (file.value) store.skins[id] = await api.accountSkinUpload(id, file.value.path, slim.value, file.value.sha1);
    else return;
    file.value = null;
    slim.value = false;
    success.value = true;
  } catch (e) {
    error.value = errText(e);
  } finally {
    busy.value = null;
  }
}
</script>

<template>
  <dialog ref="dialog" class="box dialog" aria-labelledby="skin-title" @cancel.prevent="close">
    <div id="skin-title" class="box-title">{{ $t("skin.change") }} · {{ account.name }}</div>
    <div class="box-body">
      <div class="compare">
        <div>
          <b>{{ $t("skin.current") }}</b>
          <div class="model"><AccountAvatar :account="account" mode="body" :size="160" /></div>
        </div>
        <div>
          <b>{{ $t("skin.preview") }}</b>
          <div class="model">
            <SkinView v-if="file" :src="file.dataUrl" :slim="slim" mode="body" :size="160" />
            <span v-else class="muted">{{ $t("skin.format") }}</span>
          </div>
        </div>
      </div>
      <div class="options">
        <button class="btn" :disabled="!!busy" @click="choose">{{ $t("skin.choose") }}</button>
        <label><input v-model="slim" type="radio" name="arms" :value="false" :disabled="!!busy || !file" /> {{ $t("skin.classic") }}</label>
        <label><input v-model="slim" type="radio" name="arms" :value="true" :disabled="!!busy || file?.height !== 64" /> {{ $t("skin.slim") }}</label>
      </div>
      <p v-if="file?.height === 32" class="muted">{{ $t("err.skin.legacy") }}</p>
      <p>{{ $t("skin.hint") }}</p>
      <p v-if="error" class="error-text" role="alert">{{ error }}</p>
      <p v-else-if="success" class="ok" role="status">{{ $t("skin.done") }}</p>
      <div class="actions">
        <button class="btn reset" :disabled="!!busy" @click="apply('reset')">{{ $t(busy === 'reset' ? 'skin.resetting' : 'skin.reset') }}</button>
        <button class="btn primary" :disabled="!!busy || !file" @click="apply('upload')">{{ $t(busy === 'upload' ? 'skin.uploading' : 'skin.upload') }}</button>
        <button class="btn" :disabled="!!busy" @click="close">{{ $t("common.close") }}</button>
      </div>
    </div>
  </dialog>
</template>

<style scoped>
.dialog.box[open] { margin: auto; padding: 0; width: min(510px, 94vw); max-height: 92vh; overflow: auto; color: var(--text); background: var(--bg-box-solid); overflow-wrap: anywhere; }
.dialog::backdrop { background: color-mix(in srgb, var(--brown-dark) 45%, transparent); backdrop-filter: var(--soft-blur, blur(2px)); }
.compare { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; text-align: center; }
.model { display: grid; place-items: center; min-height: 184px; margin-top: 6px; padding: 10px; border: 1px solid var(--border); border-radius: var(--radius); background: var(--bg-box-alt); }
.options, .actions { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; margin-top: 12px; }
.options { justify-content: center; }
.reset { margin-right: auto; }
.ok { color: var(--grass); }
</style>
