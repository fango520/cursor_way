import { reactive } from "vue";

export const modalState = reactive({
  visible: false,
  title: "提示",
  content: "",
  tone: "default",
  confirmText: "确定",
  cancelText: "取消",
  showCancel: true,
  confirmDisabled: false,
  bodyActionText: "",
  bodyActionDisabled: false,
  bodyActionHandler: null,
  _resolve: null,
});

function extractPlainText(value, depth = 0) {
  if (depth > 5 || value == null) {
    return "";
  }
  if (typeof value === "object") {
    for (const key of ["message", "msg", "error", "detail", "cause"]) {
      const nested = extractPlainText(value[key], depth + 1);
      if (nested) {
        return nested;
      }
    }
    return "";
  }
  const text = String(value).trim();
  if (!text) {
    return "";
  }

  const candidates = [text];
  const withoutPrefix = text.replace(/^(?:runtimeerror|error|exception)\s*:\s*/i, "").trim();
  if (withoutPrefix !== text) {
    candidates.push(withoutPrefix);
  }
  const objectStart = text.indexOf("{");
  const objectEnd = text.lastIndexOf("}");
  if (objectStart >= 0 && objectEnd > objectStart) {
    candidates.push(text.slice(objectStart, objectEnd + 1));
  }

  for (const candidate of candidates) {
    try {
      const parsed = JSON.parse(candidate);
      const nested = extractPlainText(parsed, depth + 1);
      if (nested && nested !== candidate) {
        return nested;
      }
    } catch (_error) {
      // The candidate is ordinary user-facing text.
    }
  }
  return withoutPrefix || text;
}

/**
 * 显示确认弹窗，返回 Promise<boolean>
 * @param {Object} options - { title, content }
 * @returns {Promise<boolean>} - true=确定, false=取消
 */
export function showModal(options = {}) {
  return new Promise((resolve) => {
    modalState.visible = true;
    modalState.title = extractPlainText(options.title) || "提示";
    modalState.content = extractPlainText(options.content);
    modalState.tone = ["error", "success"].includes(options.tone) ? options.tone : "default";
    modalState.confirmText = options.confirmText ?? "确定";
    modalState.cancelText = options.cancelText ?? "取消";
    modalState.showCancel = options.showCancel ?? true;
    modalState.confirmDisabled = options.confirmDisabled ?? false;
    modalState.bodyActionText = extractPlainText(options.bodyActionText);
    modalState.bodyActionDisabled = options.bodyActionDisabled ?? false;
    modalState.bodyActionHandler = typeof options.bodyActionHandler === "function" ? options.bodyActionHandler : null;
    modalState._resolve = resolve;
  });
}

export function resolveModal(ok) {
  modalState.visible = false;
  const resolve = modalState._resolve;
  modalState._resolve = null;
  modalState.bodyActionHandler = null;
  resolve?.(ok);
}
