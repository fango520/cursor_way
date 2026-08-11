<script setup>
import runEverythingSettingImage from "@/assets/run-everything-setting.png";
</script>

<template>
  <main class="flex h-full min-h-0 flex-col bg-[#151616] p-[14px]">
    <div class="mb-[10px] shrink-0 text-[12px] leading-[18px] text-[#c8cdd2]">
      打开 Cursor Settings → Agents，将 Run Mode 设置为 Run Everything。
    </div>
    <div class="min-h-0 flex-1 overflow-hidden rounded-[7px] border border-[#34383b] bg-[#0d0e0e] p-[8px]">
      <img
        :src="runEverythingSettingImage"
        alt="Cursor Run Everything 设置示意图"
        class="h-full w-full object-contain"
      />
    </div>
  </main>
</template>
