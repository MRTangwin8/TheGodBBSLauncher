import { useGameStore } from "../stores/game";
import { t } from "../i18n";
import { ask } from "../utils";

/** 强制结束游戏前先问一声：没存的进度会丢 */
export async function confirmKill(runId: string) {
  if (await ask(t("launch.killConfirm"))) await useGameStore().kill(runId);
}
