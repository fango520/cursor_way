<script setup>
import Button from "@/components/ui/Button.vue";
import { computed } from "vue";

const props = defineProps({
  visible: { type: Boolean, default: false },
  title: { type: String, default: "提示" },
  content: { type: String, default: "" },
  tone: {
    type: String,
    default: "default",
    validator: (value) => ["default", "error", "success"].includes(value),
  },
  confirmText: { type: String, default: "确定" },
  cancelText: { type: String, default: "取消" },
  showCancel: { type: Boolean, default: true },
  confirmDisabled: { type: Boolean, default: false },
  bodyActionText: { type: String, default: "" },
  bodyActionDisabled: { type: Boolean, default: false },
});

const toneClasses = computed(() => ({
  error: "modal-tone-error",
  success: "modal-tone-success",
}[props.tone] || "modal-tone-default"));

const displayContent = computed(() => {
  if (props.content.trim()) {
    return props.content;
  }
  if (props.tone === "success") {
    return "操作已成功完成";
  }
  if (props.tone === "error") {
    return "操作失败，请稍后重试";
  }
  return "暂无内容";
});

const emit = defineEmits(["update:visible", "confirm", "cancel", "body-action"]);

function handleConfirm() {
  emit("confirm");
  emit("update:visible", false);
}

function handleCancel() {
  emit("cancel");
  emit("update:visible", false);
}

function handleBodyAction() {
  emit("body-action");
}

function onMaskClick() {
  handleCancel();
}
</script>

<template>
  <Teleport to="body">
    <Transition name="modal-mask">
      <div
        v-show="visible"
        class="modal-mask-layer fixed inset-0 z-999 flex items-center justify-center bg-black/65 p-[18px] backdrop-blur-[2px]"
        @click.self="onMaskClick"
      >
        <Transition name="modal-content">
          <div
            v-show="visible"
            class="relative z-10 w-full max-w-[294px] overflow-hidden rounded-[10px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
            :class="toneClasses"
            @click.stop
          >
            <div class="px-[16px] pb-[14px] pt-[15px]">
              <h3 class="mb-[8px] text-[14px] font-semibold leading-[20px] text-[var(--cw-text)]">
                {{ title }}
              </h3>
              <p class="mb-[10px] max-h-[380px] overflow-y-auto whitespace-pre-wrap text-[12px] leading-[20px] text-[var(--cw-text-muted)]">
                {{ displayContent }}
              </p>
              <div class="flex items-center justify-between gap-[8px] border-t border-[var(--cw-border)] pt-[12px]">
                <Button
                  v-if="bodyActionText"
                  variant="warning"
                  :disabled="bodyActionDisabled"
                  @click="handleBodyAction"
                >
                  {{ bodyActionText }}
                </Button>
                <span v-else class="min-w-0 flex-1"></span>
                <div class="flex justify-end gap-[8px]">
                  <Button v-if="showCancel" variant="default" @click="handleCancel">{{ cancelText }}</Button>
                  <Button variant="primary" :disabled="confirmDisabled" @click="handleConfirm">{{ confirmText }}</Button>
                </div>
              </div>
            </div>
          </div>
        </Transition>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.modal-mask-enter-active,
.modal-mask-leave-active {
  transition: opacity 0.2s ease, backdrop-filter 0.2s ease;
}
.modal-mask-enter-from,
.modal-mask-leave-to {
  opacity: 0;
  backdrop-filter: blur(0);
}

.modal-content-enter-active,
.modal-content-leave-active {
  transition: opacity 0.22s cubic-bezier(0.16, 1, 0.3, 1), transform 0.22s cubic-bezier(0.16, 1, 0.3, 1);
}
.modal-content-enter-from,
.modal-content-leave-to {
  opacity: 0;
  transform: scale(0.96) translateY(-8px);
}
</style>

<style scoped>
.modal-tone-error {
  border-color: rgba(239, 68, 68, 0.48);
}

.modal-tone-error h3 {
  color: #ff6b6b;
}

.modal-tone-error :deep(.cw-button-primary) {
  border-color: #dc3f45;
  background: #dc3f45;
}

.modal-tone-success {
  border-color: rgba(34, 197, 94, 0.48);
}

.modal-tone-success h3 {
  color: #40d47e;
}

.modal-tone-success :deep(.cw-button-primary) {
  border-color: #16a460;
  background: #16a460;
}

.modal-tone-default :deep(.cw-button-warning),
.modal-tone-error :deep(.cw-button-warning),
.modal-tone-success :deep(.cw-button-warning) {
  border-color: #d97706;
  background: #d97706;
  color: #fff7ed;
}

.modal-tone-default :deep(.cw-button-warning:hover:not(:disabled)),
.modal-tone-error :deep(.cw-button-warning:hover:not(:disabled)),
.modal-tone-success :deep(.cw-button-warning:hover:not(:disabled)) {
  background: #ea8c13;
}
</style>
