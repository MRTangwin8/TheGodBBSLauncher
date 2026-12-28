import { ref } from "vue";

// 启动器自己的输入框和提示框（由 App.vue 里的 TextDialog 显示）。
// 不用浏览器的 prompt()：macOS 的 WebView 不支持它，点了没有任何反应。二次确认用 utils.ts 的 ask()。
export interface TextDialogState {
  message: string;
  /** null：只有「好的」的提示框；否则是输入框的初始内容 */
  initial: string | null;
  resolve: (value: string | null) => void;
}

export const textDialog = ref<TextDialogState | null>(null);

function show(message: string, initial: string | null): Promise<string | null> {
  // 同一时间只有一个：后来的顶掉前一个，前一个算取消
  textDialog.value?.resolve(null);
  return new Promise((resolve) => {
    textDialog.value = {
      message,
      initial,
      resolve: (value) => {
        textDialog.value = null;
        resolve(value);
      },
    };
  });
}

/** 让用户输入一行文字；取消返回 null */
export const askText = (message: string, initial = "") => show(message, initial);
/** 弹一条提示 */
export const notice = async (message: string) => void (await show(message, null));
