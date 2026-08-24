<script setup>
import copyTextToClipboard from "copy-text-to-clipboard";
import ModelAdapterTestCard from "@/components/ModelAdapterTestCard.vue";
import { useMessage } from "@/composables/useMessage";
import { showInputModal } from "@/composables/useInputModal";
import { showModal } from "@/composables/useModal";
import { getAgentRunModeStatus, openExternalURL, openRunModeGuideWindow, queryUsageRecords, runNetworkDiagnostics } from "@/services/clientApi";
import {
  appState,
  activateRemoteLicense,
  deactivateRemoteLicense,
  getModelAdapterTestResult,
  isModelAdapterTestResultStale,
  openRemoteUpdateDownload,
  reloadUserConfig,
  unbindRemoteLicenseDevice,
  runModelAdapterTest,
  syncRemoteLicense,
  syncHomeMetrics,
  syncServiceState,
  toUserError,
  toUserSafeText,
  toggleService,
} from "@/state/appState";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { LEGAL_DOCUMENT_ORDER, getLegalDocument } from "@/constants/legal";

const agentRunModeStatus = ref(null);
const runModeGuideVisible = ref(false);
const licenseCodeInput = ref("");
const licenseCodeHistory = ref([]);
const licenseCodeHistoryVisible = ref(false);
const usageRecordsVisible = ref(false);
const usageRecordsLoading = ref(false);
const usageRecordsError = ref("");
const usageRecordsPage = ref(1);
const usageRecordsPageSize = ref(10);
const usageRecordsData = ref({
  items: [],
  total: 0,
  page: 1,
  pageSize: 10,
});
const serverActionLoading = ref(false);
const serverActionLabel = ref("正在请求服务器...");
const DAILY_ANNOUNCEMENT_STORAGE_KEY = "cursor-way:announcement-last-shown-date:v1";
const LICENSE_CODE_HISTORY_STORAGE_KEY = "cursor-way:license-code-history:v1";
const LICENSE_CODE_HISTORY_LIMIT = 10;
const licenseCodeCopied = ref(false);
const settingsVisible = ref(false);
const legalViewerVisible = ref(false);
const modelTestVisible = ref(false);
const modelTestBusy = ref(false);
const modelTestError = ref("");
const selectedModelTestIndex = ref("");
const networkDiagnosticsVisible = ref(false);
const networkDiagnosticsLoading = ref(false);
const networkDiagnosticsError = ref("");
const networkDiagnosticsResult = ref(null);
const noticeDialogVisible = ref(false);
const noticeDialogTitle = ref("");
const noticeDialogContent = ref("");
const activeLegalDocumentKey = ref(LEGAL_DOCUMENT_ORDER[0]);
const activeLegalDocument = computed(() => getLegalDocument(activeLegalDocumentKey.value));
const settingsEntries = computed(() => [
  {
    key: "networkDiagnostics",
    title: "网络检测",
    subtitle: "DNS、代理与服务器连通性",
    icon: "icon-[mdi--network-outline]",
    accent: "text-[#4fd1ff]",
    iconBg: "bg-[#103140]",
    action: openNetworkDiagnostics,
  },
  {
    key: "legalDocuments",
    title: "用户协议和隐私政策",
    subtitle: "查看使用条款与隐私说明",
    icon: "icon-[mdi--file-document-multiple-outline]",
    accent: "text-[#ffd36b]",
    iconBg: "bg-[#2b2616]",
    action: () => openLegalViewer("userAgreement"),
  },
  {
    key: "modelTest",
    title: "模型测试",
    subtitle: "选择模型并发送测试",
    icon: "icon-[mdi--test-tube]",
    accent: "text-[#7dd3fc]",
    iconBg: "bg-[#10263b]",
    action: openModelTestPanel,
  },
]);
const message = useMessage();
let licenseSyncTimer = null;
let licenseCopyTimer = null;
let licenseCodeHistoryCloseTimer = null;

function formatModelTestOptionLabel(adapter, index) {
  const displayName = asString(adapter?.displayName) || asString(adapter?.modelID) || `模型 ${index + 1}`;
  const modelID = asString(adapter?.modelID);
  if (!modelID) {
    return displayName;
  }
  const normalizedDisplayName = displayName.toLowerCase();
  const normalizedModelID = modelID.toLowerCase();
  if (!normalizedDisplayName || normalizedDisplayName === normalizedModelID || normalizedDisplayName.includes(normalizedModelID)) {
    return displayName;
  }
  return `${displayName} · ${modelID}`;
}

const modelTestOptions = computed(() => {
  const adapters = Array.isArray(appState.modelAdapters) ? appState.modelAdapters : [];
  return adapters.map((adapter, index) => ({
    label: formatModelTestOptionLabel(adapter, index),
    value: String(index),
    icon: adapter.type === "anthropic" ? "icon-[logos--claude-icon]" : "icon-[bxl--openai]",
  }));
});

const selectedModelTestAdapter = computed(() => {
  const adapters = Array.isArray(appState.modelAdapters) ? appState.modelAdapters : [];
  if (!adapters.length) {
    return null;
  }
  const index = Number(selectedModelTestIndex.value);
  if (Number.isInteger(index) && index >= 0 && index < adapters.length) {
    return adapters[index];
  }
  return adapters[0] ?? null;
});

const selectedModelTestResult = computed(() => {
  if (!selectedModelTestAdapter.value) {
    return null;
  }
  return getModelAdapterTestResult(selectedModelTestAdapter.value);
});

const selectedModelTestStale = computed(() => {
  if (!selectedModelTestAdapter.value || !selectedModelTestResult.value) {
    return false;
  }
  return isModelAdapterTestResultStale(selectedModelTestAdapter.value, selectedModelTestResult.value);
});

const modelTestStatusText = computed(() => {
  if (modelTestBusy.value || selectedModelTestResult.value?.status === "running") {
    return "正在测试...";
  }
  if (selectedModelTestResult.value?.status === "success") {
    return "测试完成";
  }
  if (selectedModelTestResult.value?.status === "error") {
    return "测试失败";
  }
  return "请选择模型后发送测试";
});

watch(
  () => appState.modelAdapters.length,
  (count) => {
    if (count <= 0) {
      selectedModelTestIndex.value = "";
      return;
    }
    const index = Number(selectedModelTestIndex.value);
    if (!Number.isInteger(index) || index < 0 || index >= count) {
      selectedModelTestIndex.value = "0";
    }
  },
  { immediate: true },
);

async function runServerAction(label, action) {
  if (serverActionLoading.value) {
    return null;
  }
  serverActionLabel.value = label;
  serverActionLoading.value = true;
  try {
    return await action();
  } finally {
    serverActionLoading.value = false;
  }
}

function asString(value) {
  if (typeof value === "string") {
    return value.trim();
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  return "";
}

function asBoolean(value) {
  return value === true || value === "true" || value === 1 || value === "1";
}

const agentRunModeWarning = computed(() => {
  const status = agentRunModeStatus.value && typeof agentRunModeStatus.value === "object"
    ? agentRunModeStatus.value
    : {};
  if (!asBoolean(status.needsRunEverything)) {
    return "";
  }
  return asString(status.warning)
    || "Cursor Agent Run Mode 当前不是 Run Everything，Windows 下可能阻塞 MCP/终端执行。";
});

const agentRunModeDetails = computed(() => {
  const status = agentRunModeStatus.value && typeof agentRunModeStatus.value === "object"
    ? agentRunModeStatus.value
    : {};
  const parts = [];
  const approvalMode = asString(status.approvalMode);
  const policyType = asString(status.userConfiguredPolicyType);
  if (approvalMode) {
    parts.push(`approvalMode=${approvalMode}`);
  }
  if (policyType) {
    parts.push(`policy=${policyType}`);
  }
  if (asBoolean(status.recentSandboxUnsupportedError)) {
    parts.push("检测到 Windows sandbox 报错");
  }
  return parts.join(" · ");
});

const licenseAuthorized = computed(() => appState.licenseStatus === "active" && Boolean(appState.licenseToken));
const licenseQuotaExceeded = computed(() =>
  appState.licenseStatus === "quota_exceeded"
  || asString(appState.licenseLastError).includes("卡密已超额"),
);
const licenseInspectable = computed(() => Boolean(appState.licenseToken) && (licenseAuthorized.value || licenseQuotaExceeded.value));
const licenseActionAuthorized = computed(() => licenseInspectable.value);
const licenseInvalid = computed(() => !licenseInspectable.value && Boolean(appState.licenseLastError));
const loadedModelSummary = computed(() => {
  const groups = Array.isArray(appState.licenseModelGroups) ? appState.licenseModelGroups : [];
  const modelCount = groups.reduce((total, group) => total + Math.max(0, Number(group.modelCount) || 0), 0);
  if (licenseQuotaExceeded.value) {
    return groups.length > 0
      ? `额度已用完 · 已保留 ${groups.length} 个分组 / ${modelCount} 个模型`
      : "额度已用完，无法启动服务";
  }
  if (!licenseAuthorized.value || groups.length === 0) {
    return "请激活解锁模型";
  }
  return `${groups.length} 个分组 · ${modelCount} 个模型已加载`;
});
const usageTotal = computed(() => licenseInspectable.value ? Math.max(0, Number(appState.licenseUsage?.usedAmount) || 0) : 0);
const usageLimit = computed(() => licenseInspectable.value ? Math.max(0, Number(appState.licenseUsage?.totalAmount) || 0) : 0);
const usagePercent = computed(() => licenseInspectable.value ? Math.max(0, Number(appState.licenseUsage?.usagePercent) || 0) : 0);
const usageProgressStyle = computed(() => ({
  width: `${Math.min(100, usagePercent.value)}%`,
}));

const localStats = computed(() => {
  if (!licenseInspectable.value) {
    return {
      cache: { value: "0%", lines: ["请先激活软件"] },
      turns: { value: "0", lines: ["请先激活软件"] },
      tokens: { value: "0", lines: ["请先激活软件"] },
    };
  }
  const summary = appState.homeMetrics || {};
  const providerCalls = Math.max(0, Number(summary.providerCallsTotal) || 0);
  const turnsTotal = Math.max(0, Number(summary.turnsTotal) || 0);
  // The server may report cache creation in cacheWriteTokens while
  // cacheReadTokens remains zero.  Derive the homepage rate from the same
  // totals shown in the usage details so cached traffic is not displayed as
  // 0% merely because the provider uses the write bucket.
  const cacheReadTokens = Math.max(0, Number(summary.cacheReadTokens) || 0);
  const cacheWriteTokens = Math.max(0, Number(summary.cacheWriteTokens) || 0);
  const promptTokens = Math.max(0, Number(summary.promptTokensTotal) || 0);
  const cacheTokens = cacheReadTokens + cacheWriteTokens;
  const cacheHit = promptTokens > 0
    ? Math.max(0, Math.min(100, (cacheTokens / promptTokens) * 100))
    : null;
  const requestTokens = Math.max(0, Number(summary.requestTokensTotal) || 0);
  return {
    cache: {
      value: cacheHit == null ? "--" : `${cacheHit.toFixed(2)}%`,
      lines: [
        "当前卡密 · 本地统计",
        `命中率：${cacheHit == null ? "暂无数据" : `${cacheHit.toFixed(2)}%`}`,
        `缓存读取：${formatCompactNumber(cacheReadTokens)}`,
        `缓存写入：${formatCompactNumber(cacheWriteTokens)}`,
      ],
    },
    turns: {
      value: formatCompactNumber(turnsTotal),
      lines: [
        "当前卡密 · 本地统计",
        `对话轮次：${formatCompactNumber(turnsTotal)}`,
        `请求次数：${formatCompactNumber(providerCalls)}`,
      ],
    },
    tokens: {
      value: formatTokenCount(requestTokens),
      lines: [
        "当前卡密 · 本地统计",
        `Prompt（含缓存）：${formatTokenCount(summary.promptTokensTotal)}`,
        `输出：${formatTokenCount(summary.outputTokens)}`,
        `总 token（含缓存）：${formatTokenCount(requestTokens)}`,
      ],
    },
  };
});

const licenseState = computed(() => ({
  authorized: licenseInspectable.value,
  statusText: licenseAuthorized.value ? "已激活" : (licenseQuotaExceeded.value ? "额度已用完" : "未授权"),
  displayCode: licenseAuthorized.value || licenseQuotaExceeded.value
    ? (appState.licenseCodeMasked || maskActivationCode(appState.licenseCode) || "已绑定")
    : "未绑定",
  expiresAt: licenseAuthorized.value || licenseQuotaExceeded.value ? (appState.licenseExpiresAt || "-") : "-",
}));
const licenseCopyText = computed(() =>
  licenseInspectable.value ? (appState.licenseCode || appState.licenseCodeMasked || "") : "",
);
const announcementContent = computed(() =>
  appState.licenseNotice?.content
  || appState.licenseAgent?.announcement
  || "暂无公告",
);
const afterSalesContent = computed(() =>
  appState.licenseAgent?.afterSaleDetail
  || "暂未配置售后联系方式",
);
const purchaseUrl = computed(() => appState.licenseAgent?.purchaseUrl || "");
const helpUrl = computed(() => appState.licenseAgent?.helpUrl || "");

const appVersionLabel = computed(() => `版本号：v${appState.appVersion || "1.0.45.3-beta"}`);
const updateAvailable = computed(() => appState.updateAvailable);

function formatCompactNumber(value) {
  const number = Math.max(0, Number(value) || 0);
  if (number >= 1000000) {
    return `${trimNumber(number / 1000000, 1)}M`;
  }
  if (number >= 1000) {
    return `${trimNumber(number / 1000, 1)}K`;
  }
  return String(Math.round(number));
}

function formatTokenCount(value) {
  const number = Math.max(0, Number(value) || 0);
  if (number >= 100000000) {
    return `${trimNumber(number / 100000000, 1)}亿`;
  }
  if (number >= 10000) {
    return `${trimNumber(number / 10000, 1)}万`;
  }
  return String(Math.round(number));
}

function trimNumber(value, digits) {
  return value.toFixed(digits).replace(/\.0$/, "");
}

function maskActivationCode(code) {
  const text = asString(code);
  if (!text) {
    return "";
  }
  if (text.length <= 8) {
    return "***";
  }
  return `${text.slice(0, 4)}****${text.slice(-4)}`;
}

function loadLicenseCodeHistory() {
  if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
    return [];
  }
  try {
    const parsed = JSON.parse(window.localStorage.getItem(LICENSE_CODE_HISTORY_STORAGE_KEY) || "[]");
    if (!Array.isArray(parsed)) {
      return [];
    }
    return parsed
      .map((item) => asString(item))
      .filter((item, index, items) => item && items.indexOf(item) === index)
      .slice(0, LICENSE_CODE_HISTORY_LIMIT);
  } catch (_error) {
    return [];
  }
}

function persistLicenseCodeHistory(items) {
  if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
    return;
  }
  try {
    window.localStorage.setItem(
      LICENSE_CODE_HISTORY_STORAGE_KEY,
      JSON.stringify(items.slice(0, LICENSE_CODE_HISTORY_LIMIT)),
    );
  } catch (_error) {
    // Local persistence failure must not block license activation.
  }
}

function rememberLicenseCode(code) {
  const normalized = asString(code);
  if (!normalized) {
    return;
  }
  const next = [
    normalized,
    ...licenseCodeHistory.value.filter((item) => item !== normalized),
  ].slice(0, LICENSE_CODE_HISTORY_LIMIT);
  licenseCodeHistory.value = next;
  persistLicenseCodeHistory(next);
}

function clearLicenseCodeHistoryCloseTimer() {
  if (licenseCodeHistoryCloseTimer) {
    window.clearTimeout(licenseCodeHistoryCloseTimer);
    licenseCodeHistoryCloseTimer = null;
  }
}

function openLicenseCodeHistory() {
  clearLicenseCodeHistoryCloseTimer();
  if (licenseCodeHistory.value.length > 0) {
    licenseCodeHistoryVisible.value = true;
  }
}

function closeLicenseCodeHistorySoon() {
  clearLicenseCodeHistoryCloseTimer();
  licenseCodeHistoryCloseTimer = window.setTimeout(() => {
    licenseCodeHistoryVisible.value = false;
    licenseCodeHistoryCloseTimer = null;
  }, 120);
}

function toggleLicenseCodeHistory() {
  clearLicenseCodeHistoryCloseTimer();
  if (licenseCodeHistory.value.length === 0) {
    return;
  }
  licenseCodeHistoryVisible.value = !licenseCodeHistoryVisible.value;
}

function selectLicenseCodeHistory(code) {
  licenseCodeInput.value = code;
  licenseCodeHistoryVisible.value = false;
}

function clearLicenseCodeHistory() {
  licenseCodeHistory.value = [];
  licenseCodeHistoryVisible.value = false;
  persistLicenseCodeHistory([]);
  message.success("卡密记忆已清除", { duration: 1800 });
}

function getLocalDateKey(date = new Date()) {
  const year = String(date.getFullYear());
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function hasShownAnnouncementToday() {
  if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
    return false;
  }
  try {
    return window.localStorage.getItem(DAILY_ANNOUNCEMENT_STORAGE_KEY) === getLocalDateKey();
  } catch (_error) {
    return false;
  }
}

function markAnnouncementShownToday() {
  if (typeof window === "undefined" || typeof window.localStorage === "undefined") {
    return;
  }
  try {
    window.localStorage.setItem(DAILY_ANNOUNCEMENT_STORAGE_KEY, getLocalDateKey());
  } catch (_error) {
    // ignore persistence errors
  }
}

function clearLicenseCopyTimer() {
  if (licenseCopyTimer) {
    window.clearTimeout(licenseCopyTimer);
    licenseCopyTimer = null;
  }
}

function copyLicenseCode() {
  const text = licenseCopyText.value;
  if (!text) {
    return;
  }
  copyTextToClipboard(text);
  message.success("完整激活码已复制", { duration: 2200 });
  licenseCodeCopied.value = true;
  clearLicenseCopyTimer();
  licenseCopyTimer = window.setTimeout(() => {
    licenseCodeCopied.value = false;
    licenseCopyTimer = null;
  }, 1500);
}

function normalizeUsageRecord(source) {
  const raw = source && typeof source === "object" ? source : {};
  const inputTokens = Math.max(0, Number(raw.inputTokens) || 0);
  const outputTokens = Math.max(0, Number(raw.outputTokens) || 0);
  const cacheReadTokens = Math.max(0, Number(raw.cacheReadTokens) || 0);
  const cacheWriteTokens = Math.max(0, Number(raw.cacheWriteTokens) || 0);
  return {
    createdAt: asString(raw.createdAt),
    kind: asString(raw.kind),
    status: asString(raw.status),
    requestID: asString(raw.requestId),
    modelCallID: asString(raw.modelCallId),
    conversationID: asString(raw.conversationId),
    runtimeModelID: asString(raw.runtimeModelId),
    inputTokens,
    outputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    totalTokens: inputTokens + outputTokens + cacheReadTokens + cacheWriteTokens,
    totalCost: Math.max(0, Number(raw.totalCost) || 0),
    durationMS: Math.max(0, Number(raw.durationMs) || 0),
    usagePresent: asBoolean(raw.usagePresent),
  };
}

function formatUsageRecordTime(value) {
  const text = asString(value);
  if (!text) {
    return "-";
  }
  const date = new Date(text);
  if (Number.isNaN(date.getTime())) {
    return text;
  }
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${year}-${month}-${day} ${hours}:${minutes}`;
}

function formatUsageRecordKind(record) {
  if (record?.kind === "turn_finalized") {
    return "回合";
  }
  return "请求";
}

function formatUsageRecordStatus(record) {
  const status = asString(record?.status).toLowerCase();
  if (status === "completed") {
    return "完成";
  }
  if (status === "canceled") {
    return "已取消";
  }
  if (status === "failed") {
    return "失败";
  }
  if (status === "provider_error") {
    return "错误";
  }
  if (status) {
    return status;
  }
  return record?.usagePresent ? "完成" : "无用量";
}

function formatUsageRecordLabel(record) {
  return record?.requestID || record?.modelCallID || record?.conversationID || "请求记录";
}

async function loadUsageRecords(page = 1) {
  usageRecordsLoading.value = true;
  usageRecordsError.value = "";
  try {
    const result = await queryUsageRecords({
      page,
      pageSize: usageRecordsPageSize.value,
    });
    const data = result && typeof result === "object" ? result.data || {} : {};
    const items = Array.isArray(data.items) ? data.items.map(normalizeUsageRecord) : [];
    usageRecordsData.value = {
      items,
      total: Math.max(0, Number(data.total) || items.length),
      page: Math.max(1, Number(data.page) || page),
      pageSize: Math.max(1, Number(data.pageSize) || usageRecordsPageSize.value),
    };
    usageRecordsPage.value = usageRecordsData.value.page;
    usageRecordsPageSize.value = usageRecordsData.value.pageSize;
  } catch (error) {
    usageRecordsError.value = toUserError(error);
  } finally {
    usageRecordsLoading.value = false;
  }
}

async function openUsageRecordsModal() {
  if (!licenseInspectable.value) {
    message.info("请激活软件后查看使用详情", { duration: 2200 });
    return;
  }
  usageRecordsVisible.value = true;
  await runServerAction("正在加载使用明细...", () => loadUsageRecords(1));
}

function closeUsageRecordsModal() {
  usageRecordsVisible.value = false;
}

async function goToUsageRecordsPage(nextPage) {
  const totalPages = Math.max(1, Math.ceil(usageRecordsData.value.total / usageRecordsPageSize.value));
  const page = Math.max(1, Math.min(totalPages, nextPage));
  if (page === usageRecordsPage.value) {
    return;
  }
  await runServerAction("正在加载使用明细...", () => loadUsageRecords(page));
}

const usageRecordsTotalPages = computed(() =>
  Math.max(1, Math.ceil((usageRecordsData.value.total || 0) / usageRecordsPageSize.value)),
);

const usageRecordsRangeText = computed(() => {
  const total = Math.max(0, usageRecordsData.value.total || 0);
  if (total === 0) {
    return "0 / 0";
  }
  const start = (usageRecordsPage.value - 1) * usageRecordsPageSize.value + 1;
  const end = Math.min(total, usageRecordsPage.value * usageRecordsPageSize.value);
  return `${start}-${end} / ${total}`;
});

async function handleActivateLicense() {
  const code = asString(licenseCodeInput.value);
  if (!code) {
    message.error("请输入激活码", { duration: 2200 });
    return;
  }
  rememberLicenseCode(code);
  licenseCodeHistoryVisible.value = false;
  const result = await runServerAction("正在激活授权...", () => activateRemoteLicense(code));
  if (!result) {
    return;
  }
  if (!result.ok) {
    message.error(`激活失败：${result.error}`, { duration: 2800 });
    return;
  }
  if (result.quotaExceeded) {
    licenseCodeInput.value = "";
    resetLicenseSyncTimer();
    message.warning("额度已用完，已保留当前卡密和用量记录", { duration: 2800 });
    await maybeShowDailyAnnouncement();
    return;
  }
  if (result.ok) {
    licenseCodeInput.value = "";
    resetLicenseSyncTimer();
    message.success("激活成功", { duration: 2200 });
    await maybeShowDailyAnnouncement();
  }
}

async function handleLicenseAction() {
  if (!licenseActionAuthorized.value) {
    await handleActivateLicense();
    return;
  }
  const result = await runServerAction("正在退出授权...", () => deactivateRemoteLicense());
  if (!result?.ok) {
    await showActionError("退出失败", result?.error || "退出授权失败");
    return;
  }
  message.success("退出成功", { duration: 2200 });
}

async function handleUnbindDevice() {
  if (appState.licenseSyncing) {
    return;
  }
  const code = await showInputModal({
    title: "解绑设备",
    content: "输入需要解绑的激活码，将解除该卡密在当前设备上的绑定。解绑成功后可重新激活。",
    placeholder: "请输入激活码",
  });
  if (code === null) {
    return;
  }
  if (!code) {
    message.error("请输入激活码", { duration: 2200 });
    return;
  }
  const result = await runServerAction("正在解绑设备...", () => unbindRemoteLicenseDevice(code));
  if (!result?.ok) {
    await showActionError("解绑失败", result?.error || "设备解绑失败");
    return;
  }
  resetLicenseSyncTimer();
  message.success("设备已解绑，请重新激活", { duration: 2400 });
}

async function syncAgentRunModeQuietly() {
  try {
    agentRunModeStatus.value = await getAgentRunModeStatus();
    if (asBoolean(agentRunModeStatus.value?.needsRunEverything)) {
      runModeGuideVisible.value = true;
    }
  } catch (_error) {
    agentRunModeStatus.value = null;
  }
}

function closeRunModeGuide() {
  runModeGuideVisible.value = false;
}

async function showRunModeGuideImage() {
  try {
    await openRunModeGuideWindow();
    closeRunModeGuide();
  } catch (error) {
    message.error(`示意图打开失败：${toUserError(error)}`, { duration: 2600 });
  }
}

async function showActionError(title, error) {
  await showModal({
    title,
    content: toUserError(error),
    tone: "error",
    showCancel: false,
  });
}

async function showActionSuccess(title, content) {
  await showModal({
    title,
    content,
    tone: "success",
    showCancel: false,
  });
}

function openSettingsPanel() {
  settingsVisible.value = true;
}

function closeSettingsPanel() {
  settingsVisible.value = false;
}

function openLegalViewer(documentKey) {
  activeLegalDocumentKey.value = documentKey;
  legalViewerVisible.value = true;
  settingsVisible.value = false;
}

function closeLegalViewer() {
  legalViewerVisible.value = false;
}

async function openModelTestPanel() {
  settingsVisible.value = false;
  modelTestError.value = "";
  modelTestVisible.value = true;
  void reloadUserConfig({ modelAdaptersOnly: true }).catch(() => { });
}

function closeModelTestPanel() {
  modelTestVisible.value = false;
  modelTestBusy.value = false;
  modelTestError.value = "";
}

async function handleRunModelTest() {
  const adapter = selectedModelTestAdapter.value;
  if (!adapter || modelTestBusy.value) {
    return;
  }
  modelTestBusy.value = true;
  modelTestError.value = "";
  try {
    await runModelAdapterTest(adapter);
  } catch (error) {
    modelTestError.value = toUserError(error);
  } finally {
    modelTestBusy.value = false;
  }
}

function normalizeDiagnosticStatus(value) {
  const status = asString(value).toLowerCase();
  if (["success", "warning", "error", "info"].includes(status)) {
    return status;
  }
  return "info";
}

function normalizeDiagnosticItem(source, index) {
  const raw = source && typeof source === "object" ? source : {};
  return {
    key: asString(raw.key) ? toUserSafeText(raw.key) : `diagnostic-${index}`,
    title: asString(raw.title) ? toUserSafeText(raw.title) : "检测项",
    status: normalizeDiagnosticStatus(raw.status),
    detail: asString(raw.detail) ? toUserSafeText(raw.detail) : "暂无详情",
    suggestion: asString(raw.suggestion) ? toUserSafeText(raw.suggestion) : "",
    durationMS: Math.max(0, Number(raw.durationMs) || Number(raw.durationMS) || 0),
  };
}

function normalizeNetworkDiagnosticsResult(source) {
  const raw = source && typeof source === "object" ? source : {};
  const items = Array.isArray(raw.items) ? raw.items.map(normalizeDiagnosticItem) : [];
  return {
    overallStatus: normalizeDiagnosticStatus(raw.overallStatus),
    summary: asString(raw.summary) ? toUserSafeText(raw.summary) : "检测完成",
    checkedAt: asString(raw.checkedAt),
    items,
  };
}

function networkDiagnosticStatusText(status) {
  switch (status) {
    case "success":
      return "正常";
    case "warning":
      return "提醒";
    case "error":
      return "异常";
    default:
      return "提示";
  }
}

function networkDiagnosticDotClass(status) {
  switch (status) {
    case "success":
      return "bg-[#23f08f] shadow-[0_0_8px_rgba(35,240,143,0.45)]";
    case "warning":
      return "bg-[#f59e0b] shadow-[0_0_8px_rgba(245,158,11,0.4)]";
    case "error":
      return "bg-[#ff6b6b] shadow-[0_0_8px_rgba(255,107,107,0.4)]";
    default:
      return "bg-[#8e98a5]";
  }
}

function networkDiagnosticStatusClass(status) {
  switch (status) {
    case "success":
      return "text-[#23f08f]";
    case "warning":
      return "text-[#f7b955]";
    case "error":
      return "text-[#ff8d8d]";
    default:
      return "text-[var(--cw-text-muted)]";
  }
}

async function openNetworkDiagnostics() {
  settingsVisible.value = false;
  networkDiagnosticsVisible.value = true;
  await refreshNetworkDiagnostics();
}

function closeNetworkDiagnostics() {
  networkDiagnosticsVisible.value = false;
}

function openNoticeDialog(title, content) {
  noticeDialogTitle.value = title;
  noticeDialogContent.value = content;
  noticeDialogVisible.value = true;
}

function closeNoticeDialog() {
  noticeDialogVisible.value = false;
}

async function refreshNetworkDiagnostics() {
  if (networkDiagnosticsLoading.value) {
    return;
  }
  networkDiagnosticsLoading.value = true;
  networkDiagnosticsError.value = "";
  try {
    networkDiagnosticsResult.value = normalizeNetworkDiagnosticsResult(await runNetworkDiagnostics());
  } catch (error) {
    networkDiagnosticsError.value = toUserError(error);
  } finally {
    networkDiagnosticsLoading.value = false;
  }
}

function showAnnouncement() {
  openNoticeDialog("今日公告", announcementContent.value);
}

async function openHelpDocument() {
  if (!helpUrl.value) {
    message.info("帮助文档链接暂未配置", { duration: 2200 });
    return;
  }
  try {
    await openExternalURL(helpUrl.value);
  } catch (error) {
    message.error(`帮助文档打开失败：${toUserError(error)}`, { duration: 2600 });
  }
}

function showAfterSales() {
  openNoticeDialog("联系售后", afterSalesContent.value);
}

async function showCardPurchase() {
  if (!licenseInspectable.value) {
    message.info("购买卡密请联系QQ群主", { duration: 2200 });
    return;
  }
  if (!purchaseUrl.value) {
    await showActionError("购买卡密", "未配置购买链接");
    return;
  }
  try {
    await openExternalURL(purchaseUrl.value);
  } catch (error) {
    await showActionError("购买卡密", error);
  }
}

async function openUpdateDownload() {
  const result = await openRemoteUpdateDownload();
  if (!result.ok) {
    await showActionError("打开下载页面失败", result.error);
  }
}

function maybeShowDailyAnnouncement() {
  if (!licenseInspectable.value || !announcementContent.value || hasShownAnnouncementToday()) {
    return;
  }
  openNoticeDialog("今日公告", announcementContent.value);
  markAnnouncementShownToday();
}

async function handleToggleService() {
  if (licenseQuotaExceeded.value && !appState.serviceRunning) {
    message.error("启动失败，卡密额度已消耗完，请重新购买。", { duration: 2800 });
    return;
  }
  if (!licenseAuthorized.value && !appState.serviceRunning) {
    message.info("请激活软件", { duration: 2200 });
    return;
  }
  const starting = !appState.serviceRunning;
  const result = await runServerAction(
    starting ? "正在启动服务..." : "正在停止服务...",
    () => toggleService(),
  );
  if (result && !result.ok) {
    await showActionError("服务操作失败", result.error);
    return;
  }
  if (result?.ok) {
    message.success(starting ? "服务启动成功" : "服务停止成功", { duration: 2200 });
  }
}

async function handleRefreshState() {
  const [serviceStateResult, licenseResult] = await Promise.allSettled([
    syncServiceState(),
    appState.licenseToken ? syncRemoteLicense({ quiet: true }) : Promise.resolve({ ok: true }),
    syncHomeMetrics(),
    syncAgentRunModeQuietly(),
  ]);
  if (serviceStateResult.status === "rejected") {
    await showActionError("刷新失败", toUserError(serviceStateResult.reason));
  }
  if (licenseResult.status === "fulfilled" && licenseResult.value?.ok === false) {
    await showActionError("授权同步失败", licenseResult.value.error);
  }
}

async function handleRefreshMetrics() {
  const result = await runServerAction("正在刷新使用量...", async () => {
    const remote = await syncRemoteLicense({ quiet: true, refreshUsage: true });
    await syncHomeMetrics().catch(() => {});
    return remote;
  });
  if (!result) {
    return;
  }
  if (!result.ok) {
    await showActionError("刷新失败", result.error);
    return;
  }
  message.success("使用量已更新", { duration: 2200 });
}

function resetLicenseSyncTimer() {
  if (licenseSyncTimer) {
    window.clearInterval(licenseSyncTimer);
    licenseSyncTimer = null;
  }
  const intervalSeconds = Math.max(60, Number(appState.licensePollIntervalSeconds) || 180);
  licenseSyncTimer = window.setInterval(() => {
    if (appState.licenseToken) {
      void syncRemoteLicense({ quiet: true, refreshUsage: true });
    }
  }, intervalSeconds * 1000);
}

onMounted(() => {
  licenseCodeHistory.value = loadLicenseCodeHistory();
  void syncAgentRunModeQuietly();
  if (appState.licenseToken) {
    void (async () => {
      const result = await syncRemoteLicense({ quiet: true });
      resetLicenseSyncTimer();
      if (result?.ok) {
        await maybeShowDailyAnnouncement();
      }
    })();
  } else {
    resetLicenseSyncTimer();
  }
});

onUnmounted(() => {
  if (licenseSyncTimer) {
    window.clearInterval(licenseSyncTimer);
    licenseSyncTimer = null;
  }
  clearLicenseCopyTimer();
  clearLicenseCodeHistoryCloseTimer();
});

</script>

<template>
  <div class="cw-page flex flex-col">
    <section class="cw-card cw-card-pad shrink-0">
      <div class="flex items-center justify-between">
        <div class="cw-section-title">
          <span class="icon-[mdi--shield-key-outline] text-[17px] text-[#bd75ff]"></span>
          <span>软件授权</span>
          <button
            type="button"
            class="cw-icon-button !h-[22px] !w-[22px] text-[15px] text-[#d7b84e] hover:!bg-[#3b3218] hover:!text-[#f0d56f]"
            title="今日公告"
            @click="showAnnouncement"
          >
            <span class="icon-[mdi--bell-outline]"></span>
          </button>
        </div>
        <div class="center-row gap-[7px]">
          <button
            type="button"
            class="center-row h-[22px] gap-[5px] rounded-full border px-[8px] text-[10px] font-medium transition-colors duration-150"
            :class="licenseQuotaExceeded ? 'border-[#7c2d12] bg-[#2b1710] text-[#fed7aa]' : (licenseInvalid ? 'border-[#7c2d12] bg-[#2b1710] text-[#fed7aa]' : (licenseState.authorized ? 'border-[#143d2a] bg-[#102c20] text-[#23f08f]' : 'border-[#3a3d41] bg-[#24272a] text-[#a5adb8]'))"
            :title="licenseQuotaExceeded ? '当前卡密已激活，但额度已用完' : (licenseInvalid ? appState.licenseLastError : (licenseInspectable && licenseCopyText ? '已激活，可在下方复制激活码' : ''))"
            disabled
          >
            <span class="h-[5px] w-[5px] rounded-full" :class="licenseQuotaExceeded || licenseInvalid ? 'bg-[#f97316]' : (licenseState.authorized ? 'bg-[#23f08f]' : 'bg-[#8a8a8a]')"></span>
            <span>{{ licenseQuotaExceeded ? "额度已用完" : (licenseInvalid ? "授权失效" : licenseState.statusText) }}</span>
          </button>
        </div>
      </div>

      <div class="mt-[10px] flex gap-[7px]">
        <div class="relative min-w-0 flex-1">
          <input
            v-model="licenseCodeInput"
            :placeholder="licenseQuotaExceeded ? '当前卡密额度已用完' : (licenseInvalid ? '卡密已失效，请输入新激活码' : '请输入激活码')"
            class="cw-input w-full !pr-[32px]"
            @focus="openLicenseCodeHistory"
            @blur="closeLicenseCodeHistorySoon"
            @keydown.enter="handleActivateLicense"
            @keydown.esc="licenseCodeHistoryVisible = false"
          />
          <button
            type="button"
            class="absolute right-[5px] top-1/2 z-[2] flex h-[22px] w-[22px] -translate-y-1/2 items-center justify-center rounded-[4px] text-[14px] transition-colors duration-150"
            :class="licenseCodeHistory.length > 0 ? 'text-[var(--cw-text-muted)] hover:bg-[var(--cw-control-hover)] hover:text-[var(--cw-text)]' : 'cursor-default text-[#555b63]'"
            :disabled="licenseCodeHistory.length === 0"
            :title="licenseCodeHistory.length > 0 ? '历史卡密' : '暂无历史卡密'"
            @mousedown.prevent
            @click="toggleLicenseCodeHistory"
          >
            <span class="icon-[mdi--history]"></span>
          </button>

          <div
            v-if="licenseCodeHistoryVisible && licenseCodeHistory.length > 0"
            class="absolute left-0 right-0 top-[calc(100%+5px)] z-[200] overflow-hidden rounded-[5px] border border-[var(--cw-border)] bg-[var(--cw-panel)] shadow-[0_10px_28px_rgba(0,0,0,0.42)]"
          >
            <div class="max-h-[170px] overflow-y-auto py-[4px]">
              <button
                v-for="code in licenseCodeHistory"
                :key="code"
                type="button"
                class="flex h-[30px] w-full items-center gap-[8px] px-[9px] text-left text-[11px] text-[var(--cw-text)] transition-colors duration-100 hover:bg-[var(--cw-control-hover)]"
                @mousedown.prevent
                @click="selectLicenseCodeHistory(code)"
              >
                <span class="icon-[mdi--key-outline] shrink-0 text-[13px] text-[#d7b84e]"></span>
                <span class="min-w-0 flex-1 truncate font-medium">{{ maskActivationCode(code) }}</span>
              </button>
            </div>
            <button
              type="button"
              class="flex h-[31px] w-full items-center justify-center gap-[5px] border-t border-[var(--cw-border)] text-[10px] text-[#f59e0b] transition-colors duration-100 hover:bg-[#332719] hover:text-[#ffd27d]"
              @mousedown.prevent
              @click="clearLicenseCodeHistory"
            >
              <span class="icon-[mdi--delete-sweep-outline] text-[13px]"></span>
              <span>清除所有记忆</span>
            </button>
          </div>
        </div>
        <button
          type="button"
          class="cw-button min-w-[52px]"
          :class="licenseActionAuthorized ? 'cw-button-primary' : 'cw-button-warning'"
          :disabled="appState.licenseSyncing"
          @click="handleLicenseAction"
        >
          {{ appState.licenseSyncing ? (licenseActionAuthorized ? "退出" : "同步") : (licenseActionAuthorized ? "退出" : "激活") }}
        </button>
      </div>

      <div class="mt-[8px] grid grid-cols-[64px_1fr] items-center gap-y-0">
        <div class="cw-label flex items-center gap-[1px]">
          <span>激活码</span>
          <button
            type="button"
            class="cw-icon-button !h-[18px] !w-[18px] !rounded-[3px] text-[11px] text-[#f59e0b] hover:!bg-[#3b241c] hover:!text-[#ffd27d]"
            title="解绑设备"
            :disabled="appState.licenseSyncing"
            @click="handleUnbindDevice"
          >
            <span class="icon-[mdi--link-variant-remove]" />
          </button>
        </div>
        <div class="flex min-w-0 items-center justify-end gap-[6px]">
          <button
            type="button"
            class="min-w-0 truncate text-right text-[11px] font-medium leading-[24px] text-[var(--cw-text)]"
            :title="licenseState.displayCode"
            :disabled="!licenseCopyText"
            @click="copyLicenseCode"
          >
            {{ licenseState.displayCode }}
          </button>
          <button
            type="button"
            class="cw-icon-button !h-[20px] !w-[20px] !rounded-[4px] text-[13px] text-[var(--cw-text-muted)] hover:!bg-[var(--cw-control-hover)] hover:!text-[var(--cw-text)]"
            :title="licenseCodeCopied ? '已复制' : '复制卡密'"
            :disabled="!licenseCopyText"
            @click="copyLicenseCode"
          >
            <span :class="licenseCodeCopied ? 'icon-[mdi--check]' : 'icon-[mdi--content-copy]'" />
          </button>
        </div>
        <div class="cw-label">到期时间</div>
        <div class="cw-value truncate text-right">{{ licenseState.expiresAt }}</div>
        <div class="cw-label">服务状态</div>
        <div class="cw-value text-right" :class="appState.serviceRunning ? 'text-[#23f08f]' : 'text-[#8f98a3]'">
          {{ appState.serviceRunning ? "运行中" : "未启动" }}
        </div>
      </div>
    </section>

    <section class="cw-card mt-[10px] shrink-0 overflow-hidden">
      <div class="px-[12px] pb-[8px] pt-[11px]">
      <div class="flex items-start justify-between">
        <div class="cw-section-title">
          <span class="icon-[mdi--account-outline] text-[17px] text-[var(--cw-accent)]"></span>
          <span>当前用量</span>
        </div>
        <div class="center-row gap-[8px] text-[14px]">
          <button
            type="button"
            class="text-[#8e98a5] hover:text-white"
            title="软件设置"
            @click="openSettingsPanel"
          >
            <span class="icon-[mdi--cog-outline]"></span>
          </button>
          <button class="text-[#8e98a5] hover:text-white" title="刷新统计" :disabled="appState.licenseSyncing" @click="handleRefreshMetrics">
            <span class="icon-[mdi--refresh]" :class="{ '!animate-spin': appState.licenseSyncing }"></span>
          </button>
        </div>
      </div>

      <div class="mt-[10px] grid h-[68px] grid-cols-3 rounded-[8px] border border-[#2a2d2f] bg-[#202121]">
        <div class="group relative flex min-w-0 flex-col border-r border-[#303234] px-[8px] py-[7px]">
          <div class="center-row gap-[3px] text-[10px] leading-[13px] text-[#8f98a3]">
            <span>缓存命中</span>
            <span class="icon-[mdi--information-outline] text-[11px]"></span>
            <div class="cw-tooltip left-[8px] top-[21px]">
              <div v-for="line in localStats.cache.lines" :key="line">{{ line }}</div>
            </div>
          </div>
          <div class="mt-[11px] text-center text-[19px] font-normal leading-[22px] text-[#c2c7cd]">
            {{ localStats.cache.value }}
          </div>
        </div>
        <div class="group relative flex min-w-0 flex-col border-r border-[#303234] px-[8px] py-[7px]">
          <div class="center-row gap-[3px] text-[10px] leading-[13px] text-[#8f98a3]">
            <span>对话轮次</span>
            <span class="icon-[mdi--information-outline] text-[11px]"></span>
            <div class="cw-tooltip left-[-42px] top-[21px]">
              <div v-for="line in localStats.turns.lines" :key="line">{{ line }}</div>
            </div>
          </div>
          <div class="mt-[11px] text-center text-[19px] font-normal leading-[22px] text-[#c2c7cd]">
            {{ localStats.turns.value }}
          </div>
        </div>
        <div class="group relative flex min-w-0 flex-col px-[8px] py-[7px]">
          <div class="center-row gap-[3px] text-[10px] leading-[13px] text-[#8f98a3]">
            <span class="whitespace-nowrap">token消耗</span>
            <span class="icon-[mdi--information-outline] text-[11px]"></span>
            <div class="cw-tooltip right-[8px] top-[21px]">
              <div v-for="line in localStats.tokens.lines" :key="line">{{ line }}</div>
            </div>
          </div>
          <div class="mt-[11px] whitespace-nowrap text-center text-[18px] font-normal leading-[22px] text-[#c2c7cd]">
            {{ localStats.tokens.value }}
          </div>
        </div>
      </div>

      <div class="mt-[10px] leading-none">
        <span class="text-[19px] font-semibold leading-[23px] text-white">
          ${{ usageTotal.toFixed(2) }}
        </span>
        <span class="ml-[4px] text-[13px] font-medium text-[#969da5]">/ ${{ usageLimit.toFixed(2) }}</span>
      </div>
      <div class="cw-progress mt-[10px]">
        <div class="cw-progress-bar" :style="usageProgressStyle"></div>
      </div>
      <div class="mt-[8px] flex h-[18px] items-center justify-between text-[11px]">
        <span class="text-[12px] font-medium text-[#9aa3ad]">使用率 <span class="font-semibold text-[#23f08f]">{{ usagePercent.toFixed(2) }}%</span></span>
        <button class="center-row gap-[3px] text-[#23f08f]" :disabled="!licenseInspectable" @click="openUsageRecordsModal">
          <span>查看使用详情</span>
          <span class="icon-[mdi--chevron-right] text-[15px]"></span>
        </button>
      </div>
      </div>
    </section>

    <section class="relative mt-[10px] flex h-[52px] shrink-0 items-center gap-[9px] rounded-[10px] border border-[#5b4b20] bg-[#2a271c] px-[11px]">
      <div class="center-row h-[32px] w-[32px] shrink-0 justify-center rounded-[8px] border border-[#665624] bg-[#403719] text-[19px] text-[#e5c65b]">
        <span class="icon-[mdi--shield-check]"></span>
      </div>
      <div class="min-w-0 flex-1">
        <div class="text-[12px] font-semibold leading-[15px] text-[#e8c85b]">免魔法模式</div>
        <div class="mt-[2px] truncate text-[10px] leading-[14px] text-[#aaa38c]">{{ licenseQuotaExceeded ? "额度已用完，暂不可启动" : (licenseAuthorized ? "极速稳定 · 无需魔法 · 畅享 AI" : "激活后开启") }}</div>
      </div>
      <div class="rounded-[6px] border border-[#806b27] bg-[#3b3218] px-[8px] py-[3px] text-[10px] font-semibold leading-[14px] text-[#e8c85b]">{{ licenseAuthorized ? "已开启" : "未开启" }}</div>
    </section>

    <section class="relative mt-[10px] flex h-[52px] shrink-0 items-center gap-[9px] rounded-[10px] border border-[#214532] bg-[#17231d] px-[11px]">
      <div class="center-row h-[32px] w-[32px] shrink-0 justify-center rounded-[8px] bg-[#0f3324] text-[20px] text-[#23f08f]">
        <span class="icon-[mdi--layers-triple-outline]"></span>
      </div>
      <div class="min-w-0 flex-1">
        <div class="text-[12px] font-semibold leading-[15px] text-[#23f08f]">{{ licenseQuotaExceeded ? "额度已用完" : (licenseAuthorized ? "模型已加载" : "模型未加载") }}</div>
        <div class="mt-[2px] truncate text-[11px] leading-[15px] text-[#e1e1e1]">{{ loadedModelSummary }}</div>
      </div>
      <span
        :class="licenseQuotaExceeded
          ? 'icon-[mdi--alert-circle-outline] text-[#e5c65b]'
          : (licenseAuthorized ? 'icon-[mdi--check-circle-outline] text-[#23f08f]' : 'icon-[mdi--lock-outline] text-[#8f98a3]')"
        class="text-[17px]"
      ></span>
    </section>

    <div v-if="appState.serviceLastError" class="mt-[6px] rounded-[8px] border border-[#4b1d1d] bg-[#2a1313] px-[10px] py-[7px] text-[11px] leading-[17px] text-[#fca5a5]">
      {{ appState.serviceLastError }}
    </div>

    <div class="mt-[10px] flex shrink-0 flex-col gap-[7px]">
      <button
        type="button"
        class="cw-button cw-button-primary cw-action-button w-full"
        :disabled="appState.serviceBusy || appState.serviceRunning"
        @click="handleToggleService"
      >
        <span class="icon-[mdi--lightning-bolt-outline] text-[18px]"></span>
        <span>启动服务</span>
      </button>
      <button
        type="button"
        class="cw-button cw-button-danger cw-action-button w-full"
        :disabled="appState.serviceBusy || !appState.serviceRunning"
        @click="handleToggleService"
      >
        <span class="icon-[mdi--power] text-[18px]"></span>
        <span>停止服务</span>
      </button>
    </div>
    <div class="flex h-[31px] shrink-0 items-center justify-between px-[1px] pt-[6px] text-[11px] leading-[15px] text-[#8b95a1]">
      <div class="center-row min-w-0 gap-[4px]">
        <span>{{ appVersionLabel }}</span>
        <button
          v-if="updateAvailable"
          type="button"
          class="rounded-[3px] border border-[#e5a83c] bg-[#5c3511] px-[3px] text-[8px] font-bold leading-[13px] text-[#ffd87c] hover:bg-[#754517]"
          :title="`发现新版本 v${appState.latestVersion}`"
          @click="openUpdateDownload"
        >
          NEW
        </button>
      </div>
      <div class="center-row gap-[8px]">
        <button
          type="button"
          class="cw-button cw-button-secondary !h-[24px] !rounded-[4px] !px-[9px] !text-[11px] !leading-[22px]"
          @click="showAfterSales"
        >
          联系售后
        </button>
        <button
          type="button"
          class="cw-button cw-button-secondary !h-[24px] !rounded-[4px] !px-[9px] !text-[11px] !leading-[22px]"
          @click="showCardPurchase"
        >
          购买卡密
        </button>
      </div>
    </div>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-if="runModeGuideVisible"
          class="fixed inset-0 z-[1003] flex items-center justify-center bg-black/70 p-[12px] backdrop-blur-[2px]"
          @click.self="closeRunModeGuide"
        >
          <div class="w-full max-w-[300px] overflow-hidden rounded-[9px] border border-[#4a4d50] bg-[#202122] shadow-[0_18px_46px_rgba(0,0,0,0.52)]">
            <div class="flex h-[38px] items-center justify-between border-b border-[#35383a] px-[12px]">
              <div class="flex items-center gap-[7px] text-[12px] font-semibold text-[#f2f2f2]">
                <span class="icon-[mdi--alert-circle-outline] text-[16px] text-[#fb923c]"></span>
                <span>请设置 Run Everything</span>
              </div>
              <button
                type="button"
                class="cw-icon-button !h-[24px] !w-[24px] text-[15px]"
                title="关闭"
                @click="closeRunModeGuide"
              >
                <span class="icon-[mdi--close]"></span>
              </button>
            </div>

            <div class="p-[12px]">
              <p class="text-[11px] leading-[18px] text-[#c7cbd0]">
                {{ agentRunModeWarning }}
              </p>

              <div class="mt-[12px] grid grid-cols-2 gap-[8px] border-t border-[#35383a] pt-[10px]">
                <button
                  type="button"
                  class="cw-button cw-button-secondary !h-[28px] !rounded-[5px] !text-[11px]"
                  @click="closeRunModeGuide"
                >
                  稍后设置
                </button>
                <button
                  type="button"
                  class="cw-button cw-button-primary !h-[28px] !rounded-[5px] !text-[11px]"
                  @click="showRunModeGuideImage"
                >
                  查看示意图
                </button>
              </div>
            </div>
          </div>
        </div>
      </Transition>
    </Teleport>

    <Transition name="modal-mask">
      <div v-if="serverActionLoading" class="server-action-overlay">
        <div class="server-action-core">
          <div class="server-action-ring ring-primary"></div>
          <div class="server-action-ring ring-secondary"></div>
          <div class="server-action-ring ring-dotted"></div>
          <div class="server-action-dot"></div>
        </div>
        <div class="server-action-title">{{ serverActionLabel }}</div>
        <div class="server-action-subtitle">请稍候，正在处理本地数据</div>
        <div class="server-action-steps">
          <span class="server-action-step active"></span>
          <span class="server-action-step active"></span>
          <span class="server-action-step active muted"></span>
          <span class="server-action-step"></span>
        </div>
      </div>
    </Transition>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="settingsVisible"
          class="fixed inset-0 z-[1001] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeSettingsPanel"
        >
          <Transition name="modal-content">
            <div
              v-show="settingsVisible"
              class="w-full max-w-[360px] overflow-hidden rounded-[12px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="flex items-center justify-between border-b border-[var(--cw-border)] px-[14px] py-[12px]">
                <div class="min-w-0">
                  <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">系统设置</div>
                  <div class="mt-[2px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    常用工具与协议入口
                  </div>
                </div>
                <button
                  type="button"
                  class="cw-icon-button text-[15px]"
                  title="关闭"
                  @click="closeSettingsPanel"
                >
                  <span class="icon-[mdi--close]"></span>
                </button>
              </div>

              <div class="px-[14px] pb-[14px] pt-[10px]">
                <div class="space-y-[8px]">
                  <button
                    v-for="entry in settingsEntries"
                    :key="entry.key"
                    type="button"
                    class="group flex w-full items-center justify-between gap-[12px] rounded-[12px] border border-[#2a2d2f] bg-[#1b1c1d] px-[12px] py-[11px] text-left transition-colors hover:border-[#3a4046] hover:bg-[#232526]"
                    @click="entry.action"
                  >
                    <div class="flex min-w-0 items-center gap-[10px]">
                      <div class="flex h-[32px] w-[32px] shrink-0 items-center justify-center rounded-[9px] border border-white/5" :class="entry.iconBg">
                        <span :class="[entry.icon, entry.accent, 'text-[16px]']"></span>
                      </div>
                      <div class="min-w-0">
                        <div class="truncate text-[12px] font-semibold leading-[16px] text-[var(--cw-text)]">
                          {{ entry.title }}
                        </div>
                        <div class="mt-[2px] truncate text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                          {{ entry.subtitle }}
                        </div>
                      </div>
                    </div>
                    <span class="icon-[mdi--chevron-right] text-[15px] text-[var(--cw-text-muted)] transition-transform group-hover:translate-x-[1px] group-hover:text-[var(--cw-text)]"></span>
                  </button>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="networkDiagnosticsVisible"
          class="fixed inset-0 z-[1002] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeNetworkDiagnostics"
        >
          <Transition name="modal-content">
            <div
              v-show="networkDiagnosticsVisible"
              class="w-full max-w-[340px] overflow-hidden rounded-[10px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="flex items-center justify-between border-b border-[var(--cw-border)] px-[13px] py-[10px]">
                <div class="min-w-0">
                  <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">网络检测</div>
                  <div class="mt-[2px] truncate text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    {{ networkDiagnosticsResult?.summary || "DNS / 代理 / 目标服务" }}
                  </div>
                </div>
                <button
                  type="button"
                  class="cw-icon-button text-[15px]"
                  title="关闭"
                  @click="closeNetworkDiagnostics"
                >
                  <span class="icon-[mdi--close]"></span>
                </button>
              </div>

              <div class="px-[13px] pb-[12px] pt-[9px]">
                <div v-if="networkDiagnosticsError" class="mb-[8px] rounded-[7px] border border-[#4b1d1d] bg-[#2a1313] px-[9px] py-[7px] text-[11px] leading-[16px] text-[#fca5a5]">
                  {{ networkDiagnosticsError }}
                </div>

                <div v-if="networkDiagnosticsLoading && !networkDiagnosticsResult" class="py-[28px] text-center text-[11px] text-[var(--cw-text-muted)]">
                  正在检测网络...
                </div>

                <div v-else-if="!networkDiagnosticsResult" class="py-[24px] text-center text-[11px] text-[var(--cw-text-muted)]">
                  点击重新检测查看结果
                </div>

                <div v-else>
                  <div class="mb-[7px] flex items-center justify-between rounded-[7px] border border-[var(--cw-border)] bg-[rgba(255,255,255,0.02)] px-[9px] py-[6px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    <span>{{ networkDiagnosticsResult.checkedAt || "刚刚" }}</span>
                    <span :class="networkDiagnosticStatusClass(networkDiagnosticsResult.overallStatus)">
                      {{ networkDiagnosticStatusText(networkDiagnosticsResult.overallStatus) }}
                    </span>
                  </div>

                  <div class="max-h-[350px] overflow-y-auto pr-[2px]">
                    <div
                      v-for="item in networkDiagnosticsResult.items"
                      :key="item.key"
                      class="border-b border-[var(--cw-border)] px-[1px] py-[7px] last:border-b-0"
                    >
                      <div class="flex items-center gap-[7px]">
                        <span class="h-[7px] w-[7px] shrink-0 rounded-full" :class="networkDiagnosticDotClass(item.status)"></span>
                        <div class="min-w-0 flex-1 truncate text-[11px] font-semibold leading-[15px] text-[var(--cw-text)]">
                          {{ item.title }}
                        </div>
                        <div class="shrink-0 text-[9px] font-medium leading-[13px]" :class="networkDiagnosticStatusClass(item.status)">
                          {{ networkDiagnosticStatusText(item.status) }}
                        </div>
                      </div>
                      <div class="mt-[4px] break-words pl-[14px] text-[10px] leading-[15px] text-[var(--cw-text-muted)]">
                        {{ item.detail }}
                      </div>
                      <div v-if="item.suggestion" class="mt-[3px] break-words pl-[14px] text-[9px] leading-[14px] text-[#e6a852]">
                        {{ item.suggestion }}
                      </div>
                      <div v-if="item.durationMS" class="mt-[2px] pl-[14px] text-[9px] leading-[13px] text-[var(--cw-text-secondary)]">
                        耗时 {{ item.durationMS }}ms
                      </div>
                    </div>
                  </div>
                </div>

                <div class="mt-[10px] grid grid-cols-2 gap-[8px] border-t border-[var(--cw-border)] pt-[10px]">
                  <button
                    type="button"
                    class="cw-button cw-button-secondary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    :disabled="networkDiagnosticsLoading"
                    @click="refreshNetworkDiagnostics"
                  >
                    {{ networkDiagnosticsLoading ? "检测中" : "重新检测" }}
                  </button>
                  <button
                    type="button"
                    class="cw-button cw-button-primary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    @click="closeNetworkDiagnostics"
                  >
                    关闭
                  </button>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="modelTestVisible"
          class="fixed inset-0 z-[1002] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeModelTestPanel"
        >
          <Transition name="modal-content">
            <div
              v-show="modelTestVisible"
              class="w-full max-w-[360px] overflow-hidden rounded-[10px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="flex items-center justify-between border-b border-[var(--cw-border)] px-[14px] py-[12px]">
                <div class="min-w-0">
                  <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">
                    模型测试
                  </div>
                  <div class="mt-[2px] truncate text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    {{ modelTestStatusText }}
                  </div>
                </div>
                <button
                  type="button"
                  class="cw-icon-button text-[15px]"
                  title="关闭"
                  @click="closeModelTestPanel"
                >
                  <span class="icon-[mdi--close]"></span>
                </button>
              </div>

              <div class="px-[14px] pb-[14px] pt-[10px]">
                <div v-if="modelTestError" class="mb-[8px] rounded-[7px] border border-[#4b1d1d] bg-[#2a1313] px-[9px] py-[7px] text-[11px] leading-[16px] text-[#fca5a5]">
                  {{ modelTestError }}
                </div>

                <div v-if="!modelTestOptions.length" class="py-[24px] text-center text-[11px] text-[var(--cw-text-muted)]">
                  暂无已加载模型
                </div>

                <div v-else class="space-y-[8px]">
                  <div>
                    <div class="mb-[5px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                      选择模型
                    </div>
                    <div class="relative">
                      <select
                        v-model="selectedModelTestIndex"
                        class="h-[30px] w-full appearance-none rounded-[6px] border border-[#3f3f3f] bg-[#232323] px-[10px] pr-[30px] text-[12px] text-[#e5e5e5] outline-none transition-colors focus:border-[#10AD5D]"
                        aria-label="选择模型"
                      >
                        <option value="" disabled>请选择模型</option>
                        <option
                          v-for="option in modelTestOptions"
                          :key="option.value"
                          :value="option.value"
                        >
                          {{ option.label }}
                        </option>
                      </select>
                      <span class="pointer-events-none absolute right-[10px] top-1/2 -translate-y-1/2 text-[13px] text-[#8f8f8f]">
                        <span class="icon-[mdi--chevron-down]"></span>
                      </span>
                    </div>
                  </div>

                  <div class="rounded-[7px] border border-[var(--cw-border)] bg-[rgba(255,255,255,0.02)] px-[9px] py-[7px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    {{ selectedModelTestAdapter ? (selectedModelTestAdapter.displayName || selectedModelTestAdapter.modelID || "当前模型") : "请选择模型" }}
                  </div>

                  <ModelAdapterTestCard
                    compact
                    show-metrics
                    title="测试结果"
                    empty-text="尚未测试"
                    :result="selectedModelTestResult"
                    :stale="selectedModelTestStale"
                  />
                </div>

                <div class="mt-[10px] grid grid-cols-2 gap-[8px] border-t border-[var(--cw-border)] pt-[10px]">
                  <button
                    type="button"
                    class="cw-button cw-button-secondary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    @click="closeModelTestPanel"
                  >
                    关闭
                  </button>
                  <button
                    type="button"
                    class="cw-button cw-button-primary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    :disabled="modelTestBusy || !selectedModelTestAdapter"
                    @click="handleRunModelTest"
                  >
                    {{ modelTestBusy ? "测试中..." : "发送测试" }}
                  </button>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>
    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="noticeDialogVisible"
          class="fixed inset-0 z-[1002] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeNoticeDialog"
        >
          <Transition name="modal-content">
            <div
              v-show="noticeDialogVisible"
              class="w-full max-w-[320px] overflow-hidden rounded-[10px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="px-[14px] pb-[12px] pt-[12px]">
                <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">
                  {{ noticeDialogTitle }}
                </div>
                <div class="mt-[10px] max-h-[260px] overflow-y-auto whitespace-pre-wrap text-[12px] leading-[19px] text-[var(--cw-text-muted)]">
                  {{ noticeDialogContent }}
                </div>
                <div class="mt-[12px] flex items-center justify-between gap-[8px] border-t border-[var(--cw-border)] pt-[10px]">
                  <button
                    type="button"
                    class="cw-button cw-button-warning !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    @click="openHelpDocument"
                  >
                    帮助文档
                  </button>
                  <button
                    type="button"
                    class="cw-button cw-button-primary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    @click="closeNoticeDialog"
                  >
                    关闭
                  </button>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="legalViewerVisible"
          class="fixed inset-0 z-[1002] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeLegalViewer"
        >
          <Transition name="modal-content">
            <div
              v-show="legalViewerVisible"
              class="w-full max-w-[340px] overflow-hidden rounded-[10px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="flex items-start justify-between border-b border-[var(--cw-border)] px-[14px] py-[12px]">
                <div class="min-w-0">
                  <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">
                    用户协议和隐私政策
                  </div>
                  <div class="mt-[2px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    点击下方标签切换
                  </div>
                </div>
                <button
                  type="button"
                  class="cw-icon-button text-[15px]"
                  title="关闭"
                  @click="closeLegalViewer"
                >
                  <span class="icon-[mdi--close]"></span>
                </button>
              </div>

              <div class="flex border-b border-[var(--cw-border)] px-[10px] pt-[10px]">
                <button
                  v-for="documentKey in LEGAL_DOCUMENT_ORDER"
                  :key="documentKey"
                  type="button"
                  class="min-w-0 flex-1 rounded-t-[6px] px-[10px] py-[8px] text-[11px] font-medium leading-[14px]"
                  :class="activeLegalDocumentKey === documentKey
                    ? 'border border-b-0 border-[var(--cw-border)] bg-[var(--cw-card)] text-[var(--cw-text)]'
                    : 'text-[var(--cw-text-muted)] hover:text-[var(--cw-text)]'"
                  @click="activeLegalDocumentKey = documentKey"
                >
                  {{ getLegalDocument(documentKey).title }}
                </button>
              </div>

              <div class="max-h-[420px] overflow-y-auto px-[14px] pb-[14px] pt-[10px] text-[12px] leading-[19px] text-[var(--cw-text-muted)]">
                <div v-if="activeLegalDocument.intro">{{ activeLegalDocument.intro }}</div>
                <section
                  v-for="section in activeLegalDocument.sections"
                  :key="section.title"
                  class="mt-[12px]"
                >
                  <div class="text-[12px] font-semibold leading-[18px] text-[var(--cw-text)]">
                    {{ section.title }}
                  </div>
                  <p
                    v-for="paragraph in section.paragraphs || []"
                    :key="paragraph"
                    class="mt-[6px]"
                  >
                    {{ paragraph }}
                  </p>
                  <ul v-if="section.items?.length" class="mt-[6px] list-disc space-y-[5px] pl-[18px]">
                    <li v-for="item in section.items" :key="item">
                      {{ item }}
                    </li>
                  </ul>
                </section>
              </div>

              <div class="flex items-center justify-between gap-[8px] border-t border-[var(--cw-border)] px-[14px] py-[10px]">
                <button
                  type="button"
                  class="cw-button cw-button-secondary !h-[26px] !rounded-[4px] !px-[8px] !text-[11px]"
                  @click="openSettingsPanel"
                >
                  返回设置
                </button>
                <button
                  type="button"
                  class="cw-button cw-button-primary !h-[26px] !rounded-[4px] !px-[10px] !text-[11px]"
                  @click="closeLegalViewer"
                >
                  关闭
                </button>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>

    <Teleport to="body">
      <Transition name="modal-mask">
        <div
          v-show="usageRecordsVisible"
          class="fixed inset-0 z-[999] flex items-center justify-center bg-black/65 p-[16px] backdrop-blur-[2px]"
          @click.self="closeUsageRecordsModal"
        >
          <Transition name="modal-content">
            <div
              v-show="usageRecordsVisible"
              class="w-full max-w-[360px] overflow-hidden rounded-[12px] border border-[var(--cw-border-strong)] bg-[var(--cw-panel)] shadow-[var(--cw-shadow-popover)]"
              @click.stop
            >
              <div class="flex items-center justify-between border-b border-[var(--cw-border)] px-[14px] py-[12px]">
                <div class="min-w-0">
                  <div class="text-[13px] font-semibold leading-[18px] text-[var(--cw-text)]">使用详情</div>
                  <div class="mt-[2px] text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    当前卡密请求明细 · {{ usageRecordsRangeText }}
                  </div>
                </div>
                <button
                  type="button"
                  class="cw-icon-button text-[15px]"
                  title="关闭"
                  @click="closeUsageRecordsModal"
                >
                  <span class="icon-[mdi--close]"></span>
                </button>
              </div>

              <div class="px-[14px] pb-[12px] pt-[10px]">
                <div v-if="usageRecordsError" class="mb-[8px] rounded-[8px] border border-[#4b1d1d] bg-[#2a1313] px-[10px] py-[7px] text-[11px] leading-[16px] text-[#fca5a5]">
                  {{ usageRecordsError }}
                </div>

                <div v-if="usageRecordsLoading && usageRecordsData.items.length === 0" class="py-[28px] text-center text-[11px] text-[var(--cw-text-muted)]">
                  加载中...
                </div>

                <div v-else-if="usageRecordsData.items.length === 0" class="py-[28px] text-center text-[11px] text-[var(--cw-text-muted)]">
                  暂无使用明细
                </div>

                <div v-else class="max-h-[360px] overflow-y-auto pr-[2px]">
                  <div
                    v-for="(record, index) in usageRecordsData.items"
                    :key="`${record.requestID}-${record.modelCallID}-${record.createdAt}-${index}`"
                    class="border-b border-[var(--cw-border)] px-[2px] py-[7px] last:border-b-0"
                  >
                    <div class="flex h-[18px] items-center justify-between gap-[8px]">
                      <div class="min-w-0 truncate text-[10px] font-medium leading-[14px] text-[var(--cw-text)]" :title="formatUsageRecordLabel(record)">
                        {{ formatUsageRecordLabel(record) }}
                      </div>
                      <div class="shrink-0 text-[9px] font-medium leading-[14px] text-[#6ee7a4]">
                        {{ formatUsageRecordStatus(record) }}
                      </div>
                    </div>
                    <div class="mt-[1px] truncate text-[9px] leading-[13px] text-[var(--cw-text-muted)]">
                      {{ formatUsageRecordTime(record.createdAt) }} · {{ formatUsageRecordKind(record) }} · {{ record.runtimeModelID || "未知模型" }}
                    </div>
                    <div class="mt-[3px] grid grid-cols-3 gap-[4px] text-[9px] leading-[13px] text-[var(--cw-text-secondary)]">
                      <span>入 {{ formatCompactNumber(record.inputTokens) }}</span>
                      <span>出 {{ formatCompactNumber(record.outputTokens) }}</span>
                      <span>总 {{ formatCompactNumber(record.totalTokens) }}</span>
                    </div>
                    <div class="mt-[1px] flex items-center justify-between gap-[5px] text-[9px] leading-[13px] text-[var(--cw-text-muted)]">
                      <span>缓存 {{ formatCompactNumber(record.cacheReadTokens + record.cacheWriteTokens) }}</span>
                      <span>费用 {{ record.totalCost.toFixed(4) }}</span>
                      <span v-if="record.durationMS > 0">耗时 {{ record.durationMS }}ms</span>
                    </div>
                  </div>
                </div>

                <div class="mt-[10px] flex items-center justify-between gap-[8px] border-t border-[var(--cw-border)] pt-[10px]">
                  <button
                    type="button"
                    class="cw-button cw-button-secondary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    :disabled="usageRecordsLoading || usageRecordsPage <= 1"
                    @click="goToUsageRecordsPage(usageRecordsPage - 1)"
                  >
                    上一页
                  </button>
                  <div class="text-[10px] leading-[14px] text-[var(--cw-text-muted)]">
                    {{ usageRecordsPage }} / {{ usageRecordsTotalPages }}
                  </div>
                  <button
                    type="button"
                    class="cw-button cw-button-secondary !h-[26px] !rounded-[4px] !px-[9px] !text-[11px]"
                    :disabled="usageRecordsLoading || usageRecordsPage >= usageRecordsTotalPages"
                    @click="goToUsageRecordsPage(usageRecordsPage + 1)"
                  >
                    下一页
                  </button>
                </div>
              </div>
            </div>
          </Transition>
        </div>
      </Transition>
    </Teleport>
  </div>
</template>

<style scoped>
.server-action-overlay {
  position: fixed;
  inset: 0;
  z-index: 100000;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  background: rgba(13, 15, 16, 0.94);
}

.server-action-core {
  position: relative;
  width: 76px;
  height: 76px;
}

.server-action-ring {
  position: absolute;
  inset: 0;
  border-radius: 999px;
}

.server-action-ring.ring-primary {
  border: 3px solid transparent;
  border-top-color: #25a8ff;
  border-right-color: #18d7ef;
  animation: server-action-spin 1.4s linear infinite;
}

.server-action-ring.ring-secondary {
  inset: 9px;
  border: 2px solid transparent;
  border-left-color: #7050ff;
  border-bottom-color: #13e7d2;
  animation: server-action-spin-reverse 1.8s linear infinite;
}

.server-action-ring.ring-dotted {
  inset: 18px;
  border: 2px dashed rgba(255, 77, 143, 0.56);
  animation: server-action-spin 2.8s linear infinite;
}

.server-action-dot {
  position: absolute;
  left: 50%;
  top: 50%;
  width: 10px;
  height: 10px;
  transform: translate(-50%, -50%);
  border-radius: 999px;
  background: #a3a3a3;
  box-shadow: 0 0 22px rgba(37, 168, 255, 0.45);
}

.server-action-title {
  margin-top: 18px;
  color: #fff;
  font-size: 13px;
  font-weight: 600;
  line-height: 18px;
}

.server-action-subtitle {
  margin-top: 7px;
  color: #8f96a3;
  font-size: 11px;
  line-height: 16px;
}

.server-action-steps {
  display: flex;
  gap: 7px;
  margin-top: 14px;
}

.server-action-step {
  width: 7px;
  height: 7px;
  border-radius: 999px;
  background: #344151;
}

.server-action-step.active {
  background: #18d7ef;
  box-shadow: 0 0 10px rgba(24, 215, 239, 0.6);
}

.server-action-step.muted {
  opacity: 0.65;
}

@keyframes server-action-spin {
  to { transform: rotate(360deg); }
}

@keyframes server-action-spin-reverse {
  to { transform: rotate(-360deg); }
}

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
