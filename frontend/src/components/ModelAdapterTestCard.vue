<script setup>
import { computed } from "vue";
import Tooltip from "@/components/ui/Tooltip.vue";
import { formatDuration } from "@/state/appState";

const props = defineProps({
  result: {
    type: Object,
    default: null,
  },
  stale: {
    type: Boolean,
    default: false,
  },
  compact: {
    type: Boolean,
    default: false,
  },
  showMetrics: {
    type: Boolean,
    default: false,
  },
  title: {
    type: String,
    default: "模型测试",
  },
  emptyText: {
    type: String,
    default: "尚未测试",
  },
});

const normalizedStatus = computed(() => {
  const status = String(props.result?.status || "").trim().toLowerCase();
  return ["running", "success", "error"].includes(status) ? status : "idle";
});

const summaryText = computed(() => {
  const text = String(props.result?.summaryText || "").trim();
  if (text) {
    return text;
  }
  if (normalizedStatus.value === "running") {
    return "测试中...";
  }
  if (normalizedStatus.value === "error") {
    return "测试失败";
  }
  return props.emptyText;
});

const rawResponseText = computed(() => {
  const raw = String(props.result?.rawResponse || "").trim();
  if (raw) {
    return raw;
  }
  if (normalizedStatus.value === "error") {
    return String(props.result?.error || "").trim();
  }
  return "";
});

const detailLabel = computed(() => (
  normalizedStatus.value === "error" ? "安全详情" : "原始返回"
));

const panelClass = computed(() => {
  if (normalizedStatus.value === "running") {
    return "border-[#164e63] bg-[#0b2530]";
  }
  if (normalizedStatus.value === "error") {
    return "border-[#4b1d1d] bg-[#2a1313]";
  }
  if (normalizedStatus.value === "success" && props.result?.tokensEstimated) {
    return "border-[#5a4314] bg-[#2f2612]";
  }
  if (normalizedStatus.value === "success") {
    return "border-[#14532d] bg-[#102418]";
  }
  return "border-[#343434] bg-[#232323]";
});

const summaryClass = computed(() => {
  if (normalizedStatus.value === "running") {
    return "text-[#67e8f9]";
  }
  if (normalizedStatus.value === "error") {
    return "text-[#fca5a5]";
  }
  if (normalizedStatus.value === "success" && props.result?.tokensEstimated) {
    return "text-[#fcd34d]";
  }
  if (normalizedStatus.value === "success") {
    return "text-[#86efac]";
  }
  return "text-[#a3a3a3]";
});

const roundedTokensPerSecond = computed(() => Math.max(0, Math.round(Number(props.result?.tokensPerSecond) || 0)));

const metricItems = computed(() => {
  if (normalizedStatus.value !== "success") {
    return [];
  }
  return [
    {
      key: "firstTextTokenMS",
      label: "首字响应",
      value: formatDuration(props.result?.firstTextTokenMS),
    },
    {
      key: "totalDurationMS",
      label: "总耗时",
      value: formatDuration(props.result?.totalDurationMS),
    },
    {
      key: "outputTokens",
      label: "输出 TOKEN",
      value: String(Math.max(0, Math.round(Number(props.result?.outputTokens) || 0))),
    },
    {
      key: "tokensPerSecond",
      label: "速度",
      value: `${roundedTokensPerSecond.value} t/s`,
    },
  ];
});

const metricLabelClass = computed(() => (
  props.compact
    ? "text-[9px] uppercase tracking-[0.08em] text-[#767676] leading-[12px]"
    : "text-[10px] uppercase tracking-[0.08em] text-[#767676] leading-[13px]"
));

const metricValueClass = computed(() => (
  props.compact
    ? "mt-[5px] text-[13px] font-semibold leading-[16px] text-[#eaeaea]"
    : "mt-[6px] text-[14px] font-semibold leading-[17px] text-[#eaeaea]"
));
</script>

<template>
  <div class="rounded-[8px] border px-3 py-3" :class="panelClass">
    <div class="flex items-start justify-between gap-3">
      <div class="min-w-0 flex-1">
        <div class="flex items-center gap-1.5">
          <div
            :class="compact ? 'text-[11px] uppercase tracking-[0.08em] text-[#666]' : 'text-sm font-medium text-white'"
          >
            {{ title }}
          </div>
          <div v-if="rawResponseText" class="center-row gap-1 text-[11px] text-[#8f8f8f]">
            <span>{{ detailLabel }}</span>
            <Tooltip :content="rawResponseText" copyable />
          </div>
        </div>
        <div class="mt-1 text-sm leading-relaxed" :class="summaryClass">
          {{ summaryText }}
        </div>
      </div>
    </div>

    <div
      v-if="showMetrics && normalizedStatus === 'success'"
      class="mt-3 grid grid-cols-2 gap-[7px]"
    >
      <div
        v-for="metric in metricItems"
        :key="metric.key"
        class="flex min-h-[50px] flex-col justify-between rounded-[7px] border border-white/5 bg-[#1f1f1f] px-[8px] py-[7px]"
      >
        <div :class="metricLabelClass">{{ metric.label }}</div>
        <div :class="metricValueClass">{{ metric.value }}</div>
      </div>
    </div>

    <div
      v-if="normalizedStatus === 'success' && result?.tokensEstimated"
      class="mt-2 text-[10px] leading-[14px] text-[#8f8f8f]"
    >
      输出 Token 为估算值
    </div>
  </div>
</template>
