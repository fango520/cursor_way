<template>
  <MainLayout />
  <Transition name="boot-loader">
    <div v-if="loadingVisible" class="boot-loader-overlay">
      <div class="boot-loader-core">
        <div class="boot-loader-ring ring-primary"></div>
        <div class="boot-loader-ring ring-secondary"></div>
        <div class="boot-loader-ring ring-dotted"></div>
        <div class="boot-loader-dot"></div>
      </div>
      <div class="mt-[24px] text-[16px] font-semibold text-white">步骤 3/4: 数据加载</div>
      <div class="mt-[12px] text-[14px] text-[#8f96a3]">加载缓存账号...</div>
      <div class="mt-[18px] center-row justify-center gap-[8px]">
        <span class="boot-step active"></span>
        <span class="boot-step active"></span>
        <span class="boot-step active muted"></span>
        <span class="boot-step"></span>
      </div>
    </div>
  </Transition>
  <MessageProvider />
  <AdModelProvider v-if="isMainWindow" />
  <Modal
    :visible="modalState.visible"
    :title="modalState.title"
    :content="modalState.content"
    :tone="modalState.tone"
    :confirm-text="modalState.confirmText"
    :cancel-text="modalState.cancelText"
    :show-cancel="modalState.showCancel"
    :confirm-disabled="modalState.confirmDisabled"
    :body-action-text="modalState.bodyActionText"
    :body-action-disabled="modalState.bodyActionDisabled"
    @confirm="resolveModal(true)"
    @cancel="resolveModal(false)"
    @body-action="modalState.bodyActionHandler?.()"
  />
  <InputModal
    :visible="inputModalState.visible"
    :title="inputModalState.title"
    :content="inputModalState.content"
    :placeholder="inputModalState.placeholder"
    :model-value="inputModalState.value"
    @update:model-value="inputModalState.value = $event"
    @confirm="resolveInputModal(true)"
    @cancel="resolveInputModal(false)"
  />
    <Teleport to="body">
    <Transition name="agreement-mask">
      <div
        v-if="agreementVisible"
        class="fixed inset-0 z-[100002] flex items-center justify-center bg-black/82 p-[12px] backdrop-blur-[3px]"
      >
        <div class="w-full max-w-[360px] overflow-hidden rounded-[10px] border border-[#2d3440] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]">
          <div class="border-b border-[var(--cw-border)] px-[12px] py-[10px]">
            <div class="text-[14px] font-semibold leading-[18px] text-[var(--cw-text)]">
              用户协议和隐私政策
            </div>
          </div>

          <div class="px-[12px] pt-[10px]">
            <div class="flex gap-[6px]">
              <button
                v-for="documentKey in legalDocumentKeys"
                :key="documentKey"
                type="button"
                class="rounded-[5px] border px-[10px] py-[5px] text-[11px] font-medium leading-[14px]"
                :class="activeLegalDocumentKey === documentKey
                  ? 'border-[#d68a27] bg-[#3b241c] text-[#ffd27d]'
                  : 'border-[var(--cw-border)] bg-[rgba(255,255,255,0.02)] text-[var(--cw-text-muted)] hover:text-[var(--cw-text)]'"
                @click="activeLegalDocumentKey = documentKey"
              >
                {{ getLegalDocument(documentKey).title }}
              </button>
            </div>
          </div>

          <div class="px-[12px] pt-[10px]">
            <div class="max-h-[44vh] overflow-y-auto rounded-[8px] border border-[var(--cw-border)] bg-[rgba(255,255,255,0.02)] px-[10px] py-[10px] text-[11px] leading-[17px] text-[var(--cw-text-muted)]">
              <div v-if="activeLegalDocument.intro" class="mb-[8px]">
                {{ activeLegalDocument.intro }}
              </div>
              <section
                v-for="section in activeLegalDocument.sections"
                :key="section.title"
                class="mb-[10px] last:mb-0"
              >
                <h4 class="text-[12px] font-semibold leading-[16px] text-[var(--cw-text)]">
                  {{ section.title }}
                </h4>
                <p
                  v-for="paragraph in section.paragraphs || []"
                  :key="paragraph"
                  class="mt-[5px]"
                >
                  {{ paragraph }}
                </p>
                <ul v-if="section.items?.length" class="mt-[5px] list-disc space-y-[4px] pl-[16px]">
                  <li v-for="item in section.items" :key="item">
                    {{ item }}
                  </li>
                </ul>
              </section>
            </div>
          </div>

          <div class="border-t border-[var(--cw-border)] px-[12px] py-[10px]">
            <label class="flex items-center gap-[6px] text-[11px] leading-[15px] text-[var(--cw-text-muted)]">
              <input
                v-model="agreementChecked"
                type="checkbox"
                class="h-[13px] w-[13px] shrink-0 accent-[#e29a33]"
              >
              <span class="whitespace-nowrap">
                我已阅读并同意《用户协议》和《隐私政策》
              </span>
            </label>
            <div class="mt-[10px] grid grid-cols-2 gap-[8px]">
              <button
                type="button"
                class="cw-button cw-button-primary !h-[28px] !rounded-[5px] !px-[12px] !text-[11px]"
                :disabled="!agreementChecked"
                @click="acceptLegalAgreement"
              >
                同意
              </button>
              <button
                type="button"
                class="cw-button cw-button-danger !h-[28px] !rounded-[5px] !px-[12px] !text-[11px]"
                @click="rejectLegalAgreement"
              >
                拒绝
              </button>
            </div>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
  <Teleport to="body">
    <div
      v-if="appState.forceUpdateRequired"
      class="fixed inset-0 z-[100001] flex items-center justify-center bg-black/80 p-[18px] backdrop-blur-[3px]"
    >
      <div class="w-full max-w-[310px] border border-[#d68a27] bg-[var(--cw-panel)] px-[18px] pb-[18px] pt-[17px] shadow-[var(--cw-shadow-popover)]">
        <div class="flex items-center gap-[8px] text-[#ffd27d]">
          <span class="icon-[mdi--update] text-[21px]"></span>
          <h2 class="text-[15px] font-semibold leading-[21px]">需要更新客户端</h2>
        </div>
        <p class="mt-[11px] text-[12px] leading-[20px] text-[var(--cw-text-muted)]">
          当前版本过低，请更新到 v{{ appState.latestVersion }} 后继续使用。
        </p>
        <p v-if="appState.updateDownloadError" class="mt-[8px] text-[11px] leading-[17px] text-[#ff9b9b]">
          {{ appState.updateDownloadError }}
        </p>
        <button
          type="button"
          class="cw-button cw-button-warning mt-[16px] h-[32px] w-full text-[12px]"
          @click="openForcedUpdateDownload"
        >
          <span class="icon-[mdi--download-outline] text-[16px]"></span>
          <span>打开下载页面</span>
        </button>
      </div>
    </div>
  </Teleport>
</template>
<script setup>
import MainLayout from "@/layouts/MainLayout.vue";
import AdModelProvider from "@/components/AdModelProvider.vue";
import Modal from "@/components/ui/Modal.vue";
import MessageProvider from "@/components/ui/MessageProvider.vue";
import { modalState, resolveModal } from "@/composables/useModal";

import InputModal from "@/components/ui/InputModal.vue";
import { inputModalState, resolveInputModal } from "@/composables/useInputModal";
import { Application } from "@wailsio/runtime";
import { computed, onMounted, ref } from "vue";
import {
  getLegalDocument,
  hasAcceptedLegalAgreement,
  LEGAL_DOCUMENT_ORDER,
  saveLegalAgreementAcceptance,
} from "@/constants/legal";
import { useRoute } from "vue-router";
import { appState, openRemoteUpdateDownload } from "@/state/appState";

const route = useRoute();
const isMainWindow = computed(() => route.path === "/");
const loadingVisible = ref(true);
const agreementVisible = ref(!hasAcceptedLegalAgreement());
const agreementChecked = ref(false);
const legalDocumentKeys = LEGAL_DOCUMENT_ORDER;
const activeLegalDocumentKey = ref(LEGAL_DOCUMENT_ORDER[0]);
const activeLegalDocument = computed(() => getLegalDocument(activeLegalDocumentKey.value));

async function openForcedUpdateDownload() {
  await openRemoteUpdateDownload();
}

function acceptLegalAgreement() {
  saveLegalAgreementAcceptance();
  agreementVisible.value = false;
}

async function rejectLegalAgreement() {
  await Application.Quit();
}

onMounted(() => {
  window.setTimeout(() => {
    loadingVisible.value = false;
  }, 1450);
});
</script>

<style scoped>
.agreement-mask-enter-active,
.agreement-mask-leave-active {
  transition: opacity 0.2s ease, backdrop-filter 0.2s ease;
}

.agreement-mask-enter-from,
.agreement-mask-leave-to {
  opacity: 0;
  backdrop-filter: blur(0);
}

.boot-loader-overlay {
  position: fixed;
  inset: 0;
  z-index: 100000;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  background:
    radial-gradient(circle at 50% 48%, rgba(31, 41, 55, 0.36), transparent 42%),
    #101114;
}

.boot-loader-core {
  position: relative;
  width: 104px;
  height: 104px;
}

.boot-loader-ring {
  position: absolute;
  inset: 0;
  border-radius: 999px;
}

.ring-primary {
  border: 3px solid transparent;
  border-top-color: #25a8ff;
  border-right-color: #18d7ef;
  animation: boot-spin 1.4s linear infinite;
}

.ring-secondary {
  inset: 10px;
  border: 2px solid transparent;
  border-left-color: #7050ff;
  border-bottom-color: #13e7d2;
  animation: boot-spin-reverse 1.8s linear infinite;
}

.ring-dotted {
  inset: 22px;
  border: 2px dashed rgba(255, 77, 143, 0.56);
  animation: boot-spin 2.8s linear infinite;
}

.boot-loader-dot {
  position: absolute;
  left: 50%;
  top: 50%;
  width: 12px;
  height: 12px;
  transform: translate(-50%, -50%);
  border-radius: 999px;
  background: #a3a3a3;
  box-shadow: 0 0 28px rgba(37, 168, 255, 0.45);
}

.boot-step {
  width: 8px;
  height: 8px;
  border-radius: 999px;
  background: #344151;
}

.boot-step.active {
  background: #18d7ef;
  box-shadow: 0 0 12px rgba(24, 215, 239, 0.6);
}

.boot-step.muted {
  opacity: 0.65;
}

.boot-loader-enter-active,
.boot-loader-leave-active {
  transition: opacity 260ms ease;
}

.boot-loader-enter-from,
.boot-loader-leave-to {
  opacity: 0;
}

@keyframes boot-spin {
  to {
    transform: rotate(360deg);
  }
}

@keyframes boot-spin-reverse {
  to {
    transform: rotate(-360deg);
  }
}
</style>
