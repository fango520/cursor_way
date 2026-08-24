<script setup>
import { Window } from "@wailsio/runtime";
import {
  appState,
  syncServiceState,
} from "@/state/appState";
import { isWindows } from "@/utils/isWindows";
import { computed, onMounted, onUnmounted } from "vue";
import { useRoute } from "vue-router";
import Logo from "@/assets/logo.png";

const route = useRoute();
const showIcon = computed(() => route.meta.showIcon !== false);
const title = computed(() => route.meta.title ?? `cursor way v${appState.appVersion || "1.0.45.3-beta"}`);
const directlyClose = computed(() => route.meta.directlyClose === true);
const isMainRoute = computed(() => route.path === "/");
let proxyStateTimer = null;
const proxyStatePollIntervalMs = 10000;

async function minimizeWindow() {
  await Window.Minimise();
}

async function closeWindow() {
  if (directlyClose.value) {
    await Window.Close();
    return;
  }
  // const confirmed = await showModal({
  //   title: "确认关闭",
  //   content: "程序将会最小化到托盘，彻底关闭请在托盘退出，关闭后无法使用Cursor",
  // });
  // if (!confirmed) {
  //   return;
  // }
  await new Promise((resolve) => setTimeout(resolve, 200));
  await Window.Hide();
}

onMounted(() => {
  proxyStateTimer = window.setInterval(() => {
    if (isMainRoute.value) {
      void syncServiceState().catch(() => {});
    }
  }, proxyStatePollIntervalMs);
});

onUnmounted(() => {
  if (proxyStateTimer) {
    window.clearInterval(proxyStateTimer);
    proxyStateTimer = null;
  }
});
</script>

<template>
  <div class="cw-window flex h-screen w-screen overflow-hidden flex-col">
    <div
      class="fixed top-0 z-9999 h-[30px] w-screen"
      style="--wails-draggable: drag"
    ></div>

    <header
      class="cw-titlebar relative flex min-h-0 w-full shrink-0 items-center justify-between"
      style="--wails-draggable: drag"
      :class="{ '!justify-center': !isWindows }"
    >
      <div class="cw-title-text center-row min-w-0 gap-[7px] pr-[82px]">
        <img v-if="showIcon" :src="Logo" class="h-[14px] w-[14px] shrink-0 rounded-[3px]" />
        <div class="truncate">{{ title }}</div>
      </div>
      <div
        v-if="isWindows"
        class="absolute right-[7px] top-[4px] z-99999 center-row gap-[2px]"
      >
        <button
          class="cw-icon-button cursor-pointer text-[17px]"
          @click="minimizeWindow"
        >
          <span class="icon-[ic--round-minus]"></span>
        </button>
        <button
          class="cw-icon-button cursor-pointer text-[17px] hover:!bg-[#3a1719] hover:!text-[#ff9b9b]"
          @click="closeWindow"
        >
          <span class="icon-[ic--round-close]"></span>
        </button>
      </div>
    </header>

    <main class="flex-1 min-h-0 overflow-hidden flex flex-col w-full">
      <router-view />
    </main>
  </div>
</template>
