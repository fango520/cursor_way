import { computed, reactive, watchSyncEffect } from "vue";
import { Events } from "@wailsio/runtime";
import {
  activateLicense as activateLicenseAPI,
  deactivateLicense as deactivateLicenseAPI,
  exportUserConfigToFile as exportUserConfigToFileAPI,
  unbindLicenseDevice as unbindLicenseDeviceAPI,
  getAppVersion,
  getModelAdapterTestResults,
  getProxyState,
  importUserConfigFromFile as importUserConfigFromFileAPI,
  openExternalURL,
  openConfigWindow as openConfig,
  loadUserConfig,
  openLogsDirectory,
  openModelConfig,
  openModelEditor,
  queryUsageRecords,
  saveUserConfig,
  selectLicenseModelGroup as selectLicenseModelGroupAPI,
  syncLicense as syncLicenseAPI,
  startProxyService,
  stopProxyService,
  testModelAdapter,
} from "@/services/clientApi";
import {
  normalizeReasoningEffort,
  SUPPORTED_REASONING_EFFORTS,
} from "@/state/modelAdapterReasoning";

const APP_STATE_STORAGE_KEY = "cursor-client:runtime-state:v2";
const GENERIC_SERVICE_ERROR = "服务错误";
const LICENSE_QUOTA_EXCEEDED_MESSAGE = "卡密已超额，请重新购买新卡密";
const SUPPORTED_MODEL_ADAPTER_TYPES = new Set(["openai", "anthropic"]);
const SUPPORTED_ANTHROPIC_THINKING_EFFORTS = new Set(["low", "medium", "high", "xhigh", "max"]);
export const ANTHROPIC_THINKING_EFFORT_DEFAULT = "xhigh";
export const OPENAI_ENDPOINT_RESPONSES = "/v1/responses";
export const OPENAI_ENDPOINT_CHAT_COMPLETIONS = "/v1/chat/completions";
export const OPENAI_ENDPOINT_CUSTOM = "/custom";
export const OPENAI_EXTRA_PARAMS_DEFAULT_JSON = `{
  "service_tier": "priority"
}`;
export const EXTRA_PARAMS_DEFAULT_JSON = `{
}`;
export const CUSTOM_HEADERS_DEFAULT_JSON = `{
}`;
const SUPPORTED_OPENAI_ENDPOINTS = new Set([OPENAI_ENDPOINT_RESPONSES, OPENAI_ENDPOINT_CHAT_COMPLETIONS, OPENAI_ENDPOINT_CUSTOM]);
const SUPPORTED_ROUTE_MODES = new Set(["local", "upstream"]);
const PROXY_STATE_EVENT = "proxy:state";
const USER_CONFIG_CHANGED_EVENT = "user-config:changed";
const MODEL_ADAPTER_TEST_UPDATED_EVENT = "model-adapter-test:updated";
const SUPPORTED_MODEL_ADAPTER_TEST_STATUSES = new Set(["idle", "running", "success", "error"]);
const HOME_METRICS_MIN_LOADING_MS = 600;

export const ROUTE_MODE_OPTIONS = [
  { label: "本地服务模式", value: "local" },
  { label: "直连 Cursor 模式", value: "upstream" },
];

function asString(value) {
  if (typeof value === "string") {
    const text = value.trim();
    return isNilLikeString(text) ? "" : text;
  }
  if (value instanceof String) {
    const text = value.toString().trim();
    return isNilLikeString(text) ? "" : text;
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return String(value);
  }
  return "";
}

function isNilLikeString(value) {
  const text = String(value ?? "").trim().toLowerCase();
  return text === "<nil>" || text === "null" || text === "undefined";
}

function asBoolean(value, fallback = false) {
  if (typeof value === "boolean") {
    return value;
  }
  if (typeof value === "number") {
    return value !== 0;
  }
  const normalized = asString(value).toLowerCase();
  if (!normalized) {
    return fallback;
  }
  return normalized === "true" || normalized === "1" || normalized === "yes";
}

function asArray(value) {
  return Array.isArray(value) ? value : [];
}

function asPositiveIntegerString(value) {
  const text = asString(value);
  if (!text) {
    return "";
  }
  if (!/^\d+$/.test(text)) {
    return "";
  }
  return Number(text) > 0 ? text : "";
}

function asPositiveInteger(value) {
  const text = asPositiveIntegerString(value);
  if (!text) {
    return 0;
  }
  return Number(text);
}

function asNumber(value, fallback = 0) {
  if (typeof value === "number" && Number.isFinite(value)) {
    return value;
  }
  const text = asString(value);
  if (!text) {
    return fallback;
  }
  const parsed = Number(text);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function normalizeRouteMode(value, fallback = "local") {
  const text = asString(value).toLowerCase();
  if (SUPPORTED_ROUTE_MODES.has(text)) {
    return text;
  }
  return fallback;
}

function normalizeBaseURL(value) {
  const text = asString(value);
  if (!text) {
    return "";
  }
  try {
    const parsed = new URL(text);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return "";
    }
    parsed.protocol = parsed.protocol.toLowerCase();
    parsed.hostname = parsed.hostname.toLowerCase();
    const normalized = parsed.toString().replace(/\/+$/, "");
    return normalized || parsed.toString();
  } catch (_error) {
    return text;
  }
}

function buildModelAdapterIdentityKey(adapter) {
  return [
    normalizeBaseURL(adapter.baseURL),
    asString(adapter.modelID),
    asString(adapter.apiKey),
    asString(adapter.displayName),
    adapter.type === "openai" ? normalizeOpenAIEndpoint(adapter.openAIEndpoint) : "",
  ].join("\n");
}

function hashStringFNV32a(value) {
  let hash = 0x811c9dc5;
  for (let index = 0; index < value.length; index += 1) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

export function buildModelAdapterTestRequestHash(source) {
  const adapter = normalizeModelAdapter(source);
  return hashStringFNV32a([
    asString(adapter.type),
    normalizeBaseURL(adapter.baseURL),
    asString(adapter.apiKey),
    asString(adapter.modelID),
    adapter.type === "openai" ? asString(adapter.reasoningEffort) : "",
    adapter.type === "openai" ? normalizeOpenAIEndpoint(adapter.openAIEndpoint) : "",
    adapter.type === "openai" ? String(Boolean(adapter.openAIExtraParamsEnabled)) : "false",
    adapter.type === "openai" && adapter.openAIExtraParamsEnabled ? asString(adapter.openAIExtraParamsJSON) : "",
    String(Boolean(adapter.customHeadersEnabled)),
    adapter.customHeadersEnabled ? asString(adapter.customHeadersJSON) : "",
    adapter.type === "anthropic" ? String(Boolean(adapter.anthropicExtraParamsEnabled)) : "false",
    adapter.type === "anthropic" && adapter.anthropicExtraParamsEnabled ? asString(adapter.anthropicExtraParamsJSON) : "",
    String(asPositiveInteger(adapter.contextWindowTokens)),
    String(asPositiveInteger(adapter.maxCompletionTokens)),
    String(asPositiveInteger(adapter.anthropicMaxTokens)),
    adapter.type === "anthropic" ? asString(adapter.anthropicThinkingEffort || ANTHROPIC_THINKING_EFFORT_DEFAULT) : "",
  ].join("\n"));
}

export function formatDuration(value) {
  const durationMS = Math.max(0, Math.round(asNumber(value)));
  if (durationMS < 1000) {
    return `${durationMS} ms`;
  }
  return `${(durationMS / 1000).toFixed(1)} s`;
}

function normalizeModelAdapterTestStatus(value) {
  const text = asString(value).toLowerCase();
  return SUPPORTED_MODEL_ADAPTER_TEST_STATUSES.has(text) ? text : "idle";
}

export function formatModelAdapterTestSummary(source) {
  const result = source && typeof source === "object" ? source : {};
  const status = normalizeModelAdapterTestStatus(result.status);
  if (status === "running") {
    return "测试中...";
  }
  if (status === "error") {
    return asString(result.error) || "模型测试失败";
  }
  if (status !== "success") {
    return "";
  }
  const roundedTPS = Math.max(0, Math.round(asNumber(result.tokensPerSecond)));
  return `${roundedTPS} t/s | 首字响应 ${formatDuration(result.firstTextTokenMS)}`;
}

function normalizeModelAdapterTestResult(source) {
  const raw = source && typeof source === "object" ? source : {};
  const status = normalizeModelAdapterTestStatus(raw.status);
  const normalized = {
    adapterID: asString(raw.adapterID),
    requestHash: asString(raw.requestHash),
    status,
    tokensPerSecond: Math.max(0, asNumber(raw.tokensPerSecond)),
    firstTextTokenMS: Math.max(0, Math.round(asNumber(raw.firstTextTokenMS))),
    totalDurationMS: Math.max(0, Math.round(asNumber(raw.totalDurationMS))),
    outputTokens: Math.max(0, Math.round(asNumber(raw.outputTokens))),
    tokensEstimated: asBoolean(raw.tokensEstimated),
    summaryText: classifyNetworkError(raw.summaryText),
    error: classifyNetworkError(raw.error),
    rawResponse: classifyNetworkError(raw.rawResponse),
    testedAt: asString(raw.testedAt),
  };
  if (!normalized.summaryText) {
    normalized.summaryText = formatModelAdapterTestSummary(normalized);
  }
  if (status === "error" && !normalized.summaryText) {
    normalized.summaryText = normalized.error || "模型测试失败";
  }
  return normalized;
}

function normalizeModelAdapterTestResults(source) {
  const raw = source && typeof source === "object" && !Array.isArray(source)
    ? source.results
    : source;
  return asArray(raw)
    .map((item) => normalizeModelAdapterTestResult(item))
    .filter((item) => item.adapterID);
}

export function createEmptyModelAdapter() {
  return {
    id: "",
    displayName: "",
    type: "openai",
    baseURL: "",
    apiKey: "",
    tooltipData: "备注",
    modelID: "",
    multiplier: 1,
    reasoningEffort: "",
    openAIEndpoint: OPENAI_ENDPOINT_RESPONSES,
    openAIExtraParamsEnabled: false,
    openAIExtraParamsJSON: OPENAI_EXTRA_PARAMS_DEFAULT_JSON,
    customHeadersEnabled: false,
    customHeadersJSON: CUSTOM_HEADERS_DEFAULT_JSON,
    anthropicExtraParamsEnabled: false,
    anthropicExtraParamsJSON: EXTRA_PARAMS_DEFAULT_JSON,
    contextWindowTokens: 0,
    maxCompletionTokens: 0,
    anthropicMaxTokens: 0,
    anthropicThinkingEffort: ANTHROPIC_THINKING_EFFORT_DEFAULT,
    thinkingBudgetTokens: 0,
  };
}

// normalizeOpenAIEndpoint 归一化 endpoint 路径。
// 支持三个预设值：/v1/responses、/v1/chat/completions、/custom（自定义路径）。
// 选 /custom 时，用户需在接口地址栏填写完整请求 URL。
function normalizeOpenAIEndpoint(value) {
  const text = asString(value).toLowerCase();
  if (!text) {
    return OPENAI_ENDPOINT_RESPONSES;
  }
  return SUPPORTED_OPENAI_ENDPOINTS.has(text) ? text : "";
}

function isValidOpenAIEndpoint(value) {
  return normalizeOpenAIEndpoint(value) !== "";
}

function validateJSONObject(value, label) {
  const text = asString(value);
  if (!text) {
    return `${label}不能为空`;
  }
  try {
    const parsed = JSON.parse(text);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return `${label}必须是 JSON 对象`;
    }
  } catch (_error) {
    return `${label}必须是合法 JSON 对象`;
  }
  return "";
}

function validateHeadersJSON(value) {
  const objectError = validateJSONObject(value, "自定义请求头 JSON");
  if (objectError) {
    return objectError;
  }
  const parsed = JSON.parse(asString(value));
  for (const [key, item] of Object.entries(parsed)) {
    if (!asString(key)) {
      return "自定义请求头名称不能为空";
    }
    if (typeof item !== "string") {
      return `自定义请求头 ${key} 的值必须是字符串`;
    }
  }
  return "";
}

function validateOpenAIExtraParamsJSON(value) {
  return validateJSONObject(value, "额外参数 JSON");
}

function validateAnthropicExtraParamsJSON(value) {
  return validateJSONObject(value, "Anthropic 额外参数 JSON");
}

export function normalizeModelAdapter(source) {
  const raw = source && typeof source === "object" ? source : {};
  const normalizedType = asString(raw.type).toLowerCase();
  const normalizedReasoningEffort = normalizeReasoningEffort(raw.reasoningEffort ?? raw.reasoning_effort);
  const normalizedAnthropicThinkingEffort = asString(
    raw.anthropicThinkingEffort
      ?? raw.anthropic_thinking_effort
      ?? raw.outputConfigEffort
      ?? raw.output_config_effort,
  ).toLowerCase();
  const normalizedOpenAIEndpoint = normalizeOpenAIEndpoint(
    raw.openAIEndpoint ?? raw.openaiEndpoint ?? raw.open_ai_endpoint ?? raw.endpoint,
  );
  const openAIExtraParamsEnabled = normalizedType === "openai"
    ? asBoolean(raw.openAIExtraParamsEnabled ?? raw.openaiExtraParamsEnabled ?? raw.open_ai_extra_params_enabled)
    : false;
  const openAIExtraParamsJSON = normalizedType === "openai"
    ? asString(raw.openAIExtraParamsJSON ?? raw.openaiExtraParamsJSON ?? raw.open_ai_extra_params_json) || OPENAI_EXTRA_PARAMS_DEFAULT_JSON
    : "";
  const customHeadersEnabled = asBoolean(raw.customHeadersEnabled ?? raw.custom_headers_enabled);
  const customHeadersJSON = asString(raw.customHeadersJSON ?? raw.custom_headers_json) || CUSTOM_HEADERS_DEFAULT_JSON;
  const anthropicExtraParamsEnabled = normalizedType === "anthropic"
    ? asBoolean(raw.anthropicExtraParamsEnabled ?? raw.anthropic_extra_params_enabled)
    : false;
  const anthropicExtraParamsJSON = normalizedType === "anthropic"
    ? asString(raw.anthropicExtraParamsJSON ?? raw.anthropic_extra_params_json) || EXTRA_PARAMS_DEFAULT_JSON
    : "";
  return {
    id: asString(raw.id),
    displayName: asString(raw.displayName || raw.name),
    type: SUPPORTED_MODEL_ADAPTER_TYPES.has(normalizedType) ? normalizedType : "",
    baseURL: normalizeBaseURL(raw.baseURL || raw.url),
    apiKey: asString(raw.apiKey || raw.key),
    tooltipData: asString(raw.tooltipData),
    modelID: asString(raw.modelID),
    multiplier: Math.max(0, asNumber(raw.multiplier, 1)) || 1,
    reasoningEffort: normalizedReasoningEffort,
    openAIEndpoint: normalizedType === "openai" ? normalizedOpenAIEndpoint : "",
    openAIExtraParamsEnabled,
    openAIExtraParamsJSON,
    customHeadersEnabled,
    customHeadersJSON,
    anthropicExtraParamsEnabled,
    anthropicExtraParamsJSON,
    contextWindowTokens: asPositiveInteger(
      raw.contextWindowTokens ?? raw.context_window_tokens ?? raw.maxInputTokens ?? raw.max_input_tokens,
    ),
    maxCompletionTokens: asPositiveInteger(
      raw.maxCompletionTokens ?? raw.max_completion_tokens ?? raw.max_tokens ?? raw.max_token,
    ),
    anthropicMaxTokens: asPositiveInteger(
      raw.anthropicMaxTokens ?? raw.anthropic_max_tokens ?? raw.max_tokens,
    ),
    anthropicThinkingEffort: normalizedType === "anthropic"
      ? (SUPPORTED_ANTHROPIC_THINKING_EFFORTS.has(normalizedAnthropicThinkingEffort)
        ? normalizedAnthropicThinkingEffort
        : ANTHROPIC_THINKING_EFFORT_DEFAULT)
      : "",
    thinkingBudgetTokens: asPositiveInteger(
      raw.thinkingBudgetTokens ?? raw.thinking_budget_tokens,
    ),
  };
}

export function normalizeModelAdapters(source) {
  return asArray(source).map((item) => normalizeModelAdapter(item));
}

export function validateModelAdapters(source) {
  const adapters = normalizeModelAdapters(source);
  const seenIdentityKeys = new Set();
  for (const [index, adapter] of adapters.entries()) {
    const prefix = `模型 ${index + 1}`;
    if (!adapter.displayName) {
      return `${prefix} 的显示名称不能为空`;
    }
    if (!SUPPORTED_MODEL_ADAPTER_TYPES.has(adapter.type)) {
      return `${prefix} 的类型仅支持 OpenAI 或 Anthropic`;
    }
    if (!adapter.baseURL) {
      return `${prefix} 的接口地址不能为空`;
    }
    if (!adapter.apiKey) {
      return `${prefix} 的访问密钥不能为空`;
    }
    if (!adapter.tooltipData) {
      return `${prefix} 的悬停提示不能为空`;
    }
    if (!adapter.modelID) {
      return `${prefix} 的模型标识不能为空`;
    }
    if (adapter.type === "openai" && !SUPPORTED_REASONING_EFFORTS.has(adapter.reasoningEffort)) {
      return `${prefix} 的推理强度仅支持不设置、low、medium、high、xhigh、max`;
    }
    if (adapter.type === "openai" && !isValidOpenAIEndpoint(adapter.openAIEndpoint)) {
      return `${prefix} 的 OpenAI 端点仅支持 /v1/responses、/v1/chat/completions 或以 / 开头的自定义路径`;
    }
    if (adapter.type === "openai" && adapter.openAIExtraParamsEnabled) {
      const extraParamsError = validateOpenAIExtraParamsJSON(adapter.openAIExtraParamsJSON);
      if (extraParamsError) {
        return `${prefix} 的 ${extraParamsError}`;
      }
    }
    if (adapter.customHeadersEnabled) {
      const customHeadersError = validateHeadersJSON(adapter.customHeadersJSON);
      if (customHeadersError) {
        return `${prefix} 的 ${customHeadersError}`;
      }
    }
    if (adapter.type === "anthropic" && adapter.anthropicExtraParamsEnabled) {
      const extraParamsError = validateAnthropicExtraParamsJSON(adapter.anthropicExtraParamsJSON);
      if (extraParamsError) {
        return `${prefix} 的 ${extraParamsError}`;
      }
    }
    if (adapter.type === "anthropic" && !SUPPORTED_ANTHROPIC_THINKING_EFFORTS.has(adapter.anthropicThinkingEffort)) {
      return `${prefix} 的 Anthropic 思考强度仅支持 low、medium、high、xhigh、max`;
    }
    if (adapter.contextWindowTokens && (!Number.isInteger(adapter.contextWindowTokens) || adapter.contextWindowTokens <= 0)) {
      return `${prefix} 的上下文窗口必须为正整数`;
    }
    if (adapter.maxCompletionTokens && (!Number.isInteger(adapter.maxCompletionTokens) || adapter.maxCompletionTokens <= 0)) {
      return `${prefix} 的最大输出 Token 必须为正整数`;
    }
    if (adapter.anthropicMaxTokens && (!Number.isInteger(adapter.anthropicMaxTokens) || adapter.anthropicMaxTokens <= 0)) {
      return `${prefix} 的最大输出 Token 必须为正整数`;
    }
    if (adapter.thinkingBudgetTokens && (!Number.isInteger(adapter.thinkingBudgetTokens) || adapter.thinkingBudgetTokens <= 0)) {
      return `${prefix} 的思考预算 Token 必须为正整数`;
    }
    const dedupeKey = buildModelAdapterIdentityKey(adapter);
    if (seenIdentityKeys.has(dedupeKey)) {
      return `模型渠道重复，请检查 url、modelID、apiKey、displayName、endpoint 组合`;
    }
    seenIdentityKeys.add(dedupeKey);
  }
  return "";
}

function validateConfigPayload(payload) {
  if (!SUPPORTED_ROUTE_MODES.has(normalizeRouteMode(payload?.routing?.mode, ""))) {
    return "运行模式仅支持 local 或 upstream";
  }
  return "";
}

function canUseLocalStorage() {
  return typeof window !== "undefined" && typeof window.localStorage !== "undefined";
}

function delay(ms) {
  return new Promise((resolve) => {
    window.setTimeout(resolve, Math.max(0, ms));
  });
}

function createEmptyHomeMetrics() {
  return {
    providerCallsTotal: 0,
    turnsTotal: 0,
    validTurnsTotal: 0,
    invalidTurnsTotal: 0,
    requestTokensTotal: 0,
    promptTokensTotal: 0,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    cacheHitRate: null,
  };
}

function loadCachedState() {
  if (!canUseLocalStorage()) {
    return {};
  }

  try {
    const raw = window.localStorage.getItem(APP_STATE_STORAGE_KEY);
    if (!raw) {
      return {};
    }
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== "object") {
      return {};
    }
    return parsed;
  } catch (_error) {
    return {};
  }
}

function normalizeConfig(source) {
  const raw = source && typeof source === "object" ? source : {};
  const routing = raw.routing && typeof raw.routing === "object" ? raw.routing : {};
  const homeMetrics = raw.homeMetrics && typeof raw.homeMetrics === "object" ? raw.homeMetrics : {};
  return {
    log: asBoolean(raw.log),
    providerStreamIdleTimeout: asPositiveInteger(raw.providerStreamIdleTimeout),
    backendListenAddr: asString(raw.configBackendListenAddr) || asString(raw.backendListenAddr),
    proxyListenAddr: asString(raw.configProxyListenAddr) || asString(raw.proxyListenAddr),
    modelAdapters: normalizeModelAdapters(raw.modelAdapters),
    routing: {
      mode: normalizeRouteMode(routing.mode),
    },
    homeMetrics: {
      includeCacheWriteInHitRate: asBoolean(homeMetrics.includeCacheWriteInHitRate),
    },
    lastAgentModelHash: asString(raw.lastAgentModelHash),
  };
}

function asNullableRate(value) {
  if (typeof value === "number" && Number.isFinite(value)) {
    return value;
  }
  return null;
}

function normalizeHomeMetrics(source) {
  const raw = source && typeof source === "object" ? source : {};
  const providerCallsTotal = asPositiveInteger(raw.providerCallsTotal ?? raw.provider_calls_total);
  const turnsTotal = asPositiveInteger(raw.turnsTotal ?? raw.turns_total);
  const inputTokens = asPositiveInteger(raw.inputTokens ?? raw.input_tokens);
  const outputTokens = asPositiveInteger(raw.outputTokens ?? raw.output_tokens);
  const cacheReadTokens = asPositiveInteger(raw.cacheReadTokens ?? raw.cache_read_tokens);
  const cacheWriteTokens = asPositiveInteger(raw.cacheWriteTokens ?? raw.cache_write_tokens);
  const requestTokensTotal = inputTokens + outputTokens + cacheReadTokens + cacheWriteTokens;
  const promptTokensTotal = asPositiveInteger(
    raw.promptTokensTotal
    ?? (inputTokens + cacheReadTokens + cacheWriteTokens),
  );
  return {
    providerCallsTotal,
    turnsTotal: turnsTotal || providerCallsTotal,
    validTurnsTotal: asPositiveInteger(raw.validTurnsTotal ?? raw.valid_turns_total),
    invalidTurnsTotal: asPositiveInteger(raw.invalidTurnsTotal ?? raw.invalid_turns_total),
    requestTokensTotal,
    promptTokensTotal,
    outputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    cacheHitRate: asNullableRate(raw.cacheHitRate),
  };
}

function applyHomeMetrics(raw) {
  appState.homeMetrics = normalizeHomeMetrics(raw);
  appState.homeMetricsError = "";
}

function normalizeLicenseUsage(source) {
  const raw = source && typeof source === "object" ? source : {};
  const totalAmount = Math.max(0, asNumber(raw.total_amount ?? raw.totalAmount, 0));
  const usedAmount = Math.max(0, asNumber(raw.used_amount ?? raw.usedAmount, 0));
  const remainingAmount = Math.max(0, asNumber(raw.remaining_amount ?? raw.remainingAmount, Math.max(0, totalAmount - usedAmount)));
  const usagePercent = Math.max(0, asNumber(raw.usage_percent ?? raw.usagePercent, totalAmount > 0 ? (usedAmount / totalAmount) * 100 : 0));
  return {
    totalAmount,
    usedAmount,
    remainingAmount,
    usagePercent,
  };
}

function normalizeLicenseAgent(source) {
  const raw = source && typeof source === "object" ? source : {};
  return {
    id: Math.max(0, asNumber(raw.id ?? raw.agent_id)),
    username: asString(raw.username),
    realName: asString(raw.real_name ?? raw.realName),
    helpUrl: asString(raw.help_url ?? raw.helpUrl),
    purchaseUrl: asString(raw.purchase_url ?? raw.purchaseUrl),
    announcement: asString(raw.announcement),
    afterSaleDetail: asString(raw.after_sale_detail ?? raw.afterSaleDetail),
  };
}

function normalizeNotice(source, fallbackContent = "") {
  const raw = source && typeof source === "object" ? source : {};
  return {
    title: asString(raw.title) || "今日公告",
    content: asString(raw.content) || asString(fallbackContent) || "暂无公告",
  };
}

function normalizeLicenseModelGroups(source) {
  const groups = Array.isArray(source) ? source : [];
  return groups
    .map((group, index) => {
      const groupID = asString(group.group_id ?? group.groupId);
      const provider = asString(group.provider);
      const groupName = asString(group.group_name ?? group.groupName) || groupID || `模型分组 ${index + 1}`;
      const label = asString(group.label) || (provider ? `${groupName} / ${provider}` : groupName);
      return {
        groupID,
        groupName,
        provider,
        label,
        modelCount: Math.max(0, asNumber(group.model_count ?? group.modelCount, 0)),
      };
    })
    .filter((group) => group.groupID);
}

function parseComparableVersion(value) {
  const match = asString(value).replace(/^v/i, "").match(/^(\d+(?:\.\d+)*)(?:[-+].*)?$/);
  if (!match) {
    return [];
  }
  return match[1].split(".").map((part) => Number(part));
}

function isRemoteVersionNewer(latestVersion, currentVersion) {
  const latest = parseComparableVersion(latestVersion);
  const current = parseComparableVersion(currentVersion);
  if (latest.length === 0 || current.length === 0) {
    return false;
  }
  const count = Math.max(latest.length, current.length);
  for (let index = 0; index < count; index += 1) {
    const difference = (latest[index] || 0) - (current[index] || 0);
    if (difference !== 0) {
      return difference > 0;
    }
  }
  return false;
}

function applyRemoteVersionData(data) {
  const latestVersion = asString(data.latest_version ?? data.latestVersion);
  appState.latestVersion = latestVersion;
  appState.updateDownloadURL = asString(data.download_url ?? data.downloadUrl);
  appState.updateAvailable = isRemoteVersionNewer(latestVersion, appState.appVersion);
  appState.forceUpdateRequired = appState.updateAvailable && asBoolean(data.force_update ?? data.forceUpdate);
  appState.updateDownloadError = "";
}

function applyLicenseData(source) {
  const data = source && typeof source === "object" ? source : {};
  const previousToken = appState.licenseToken;
  const nextToken = asString(data.license_token ?? data.licenseToken);
  const hasLicenseCode = Object.prototype.hasOwnProperty.call(data, "license_code")
    || Object.prototype.hasOwnProperty.call(data, "licenseCode");
  const hasMaskedCode = Object.prototype.hasOwnProperty.call(data, "license_code_masked")
    || Object.prototype.hasOwnProperty.call(data, "licenseCodeMasked");
  appState.licenseStatus = asString(data.status) || appState.licenseStatus;
  appState.licenseToken = nextToken || appState.licenseToken;
  if (hasLicenseCode) {
    appState.licenseCode = asString(data.license_code ?? data.licenseCode);
  } else if (nextToken && nextToken !== previousToken) {
    appState.licenseCode = "";
  }
  if (hasMaskedCode) {
    appState.licenseCodeMasked = asString(data.license_code_masked ?? data.licenseCodeMasked);
  } else if (nextToken && nextToken !== previousToken) {
    appState.licenseCodeMasked = "";
  }
  appState.licenseExpiresAt = asString(data.expires_at ?? data.expiresAt) || appState.licenseExpiresAt;
  appState.licenseServerTime = asString(data.server_time ?? data.serverTime) || appState.licenseServerTime;
  appState.licensePollIntervalSeconds = Math.max(60, asNumber(data.poll_interval_seconds ?? data.pollIntervalSeconds, appState.licensePollIntervalSeconds || 180));
  applyRemoteVersionData(data);
  appState.licenseUsage = normalizeLicenseUsage(data.usage);
  appState.licenseAgent = normalizeLicenseAgent(data.agent);
  appState.licenseNotice = normalizeNotice(data.notice, appState.licenseAgent.announcement);
  appState.licenseModelGroups = normalizeLicenseModelGroups(data.model_groups ?? data.modelGroups);
  appState.selectedLicenseModelGroupID = asString(data.selected_model_group_id ?? data.selectedModelGroupID) || appState.selectedLicenseModelGroupID;
  if (!appState.selectedLicenseModelGroupID && appState.licenseModelGroups.length > 0) {
    appState.selectedLicenseModelGroupID = appState.licenseModelGroups[0].groupID;
  }
  appState.licenseLastSyncAt = new Date().toISOString();
  appState.licenseLastError = "";
}

function normalizeRemoteUsageSummary(source) {
  const raw = source && typeof source === "object" ? source : {};
  return {
    available: asBoolean(raw.available),
    requestCount: Math.max(0, asNumber(raw.requestCount ?? raw.request_count)),
    inputTokens: Math.max(0, asNumber(raw.inputTokens ?? raw.input_tokens)),
    outputTokens: Math.max(0, asNumber(raw.outputTokens ?? raw.output_tokens)),
    cacheReadTokens: Math.max(0, asNumber(raw.cacheReadTokens ?? raw.cache_read_tokens)),
    cacheWriteTokens: Math.max(0, asNumber(raw.cacheWriteTokens ?? raw.cache_write_tokens)),
    totalTokens: Math.max(0, asNumber(raw.inputTokens ?? raw.input_tokens))
      + Math.max(0, asNumber(raw.outputTokens ?? raw.output_tokens))
      + Math.max(0, asNumber(raw.cacheReadTokens ?? raw.cache_read_tokens))
      + Math.max(0, asNumber(raw.cacheWriteTokens ?? raw.cache_write_tokens)),
    cacheHitRate: Math.max(0, Math.min(100, asNumber(raw.cacheHitRate ?? raw.cache_hit_rate))),
    totalCost: Math.max(0, asNumber(raw.totalCost ?? raw.total_cost)),
  };
}

async function syncRemoteUsageSummary() {
  if (!appState.licenseToken || !["active", "quota_exceeded"].includes(appState.licenseStatus)) {
    appState.remoteUsageSummary = normalizeRemoteUsageSummary(null);
    return;
  }
  try {
    const result = await queryUsageRecords({ page: 1, pageSize: 1 });
    appState.remoteUsageSummary = normalizeRemoteUsageSummary(result?.data?.summary);
  } catch (_error) {
    appState.remoteUsageSummary = normalizeRemoteUsageSummary(null);
  }
}

function isInvalidLicenseTokenError(error) {
  return toUserError(error).includes("license_token 无效");
}

function isMissingLicenseTokenError(error) {
  return toUserError(error).includes("请先激活授权");
}

function isLicenseQuotaExceededError(error) {
  const message = toUserError(error);
  return message.includes(LICENSE_QUOTA_EXCEEDED_MESSAGE)
    || message.includes("卡密已超额")
    || message.includes("1011");
}

function isLicenseUnavailableError(message) {
  const text = asString(message);
  return ["卡密已被禁用", "卡密已过期", "卡密无效", "授权已过期", "设备不匹配", "激活码当前未登录"].some((item) => text.includes(item));
}

function resetLicenseState(errorMessage = "", status = "") {
  appState.licenseStatus = asString(status);
  appState.licenseToken = "";
  appState.licenseCode = "";
  appState.licenseCodeMasked = "";
  appState.licenseExpiresAt = "";
  appState.licenseServerTime = "";
  appState.licensePollIntervalSeconds = 180;
  appState.licenseUsage = normalizeLicenseUsage(null);
  appState.licenseAgent = normalizeLicenseAgent(null);
  appState.licenseNotice = normalizeNotice(null);
  appState.licenseModelGroups = [];
  appState.selectedLicenseModelGroupID = "";
  appState.licenseLastSyncAt = "";
  appState.licenseLastError = classifyNetworkError(errorMessage);
  appState.modelAdapters = [];
  appState.remoteUsageSummary = normalizeRemoteUsageSummary(null);
  appState.latestVersion = "";
  appState.updateDownloadURL = "";
  appState.updateAvailable = false;
  appState.forceUpdateRequired = false;
  appState.updateDownloadError = "";
}

function markLicenseQuotaExceeded(errorMessage = LICENSE_QUOTA_EXCEEDED_MESSAGE) {
  appState.licenseStatus = "quota_exceeded";
  appState.licenseToken = appState.licenseToken || "v2-managed";
  appState.licenseLastError = classifyNetworkError(errorMessage);
}

async function stopRunningServiceAfterLicenseFailure() {
  if (!appState.serviceRunning && !appState.backendRunning && !appState.proxyRunning) {
    return;
  }
  try {
    const state = await stopProxyService();
    applyProxyState(state);
  } catch (_stopError) {
    // Preserve the authorization error even if local service cleanup fails.
  }
}

function buildConfigPayload(source = appState) {
  const normalized = normalizeConfig(source);
  return {
    log: normalized.log,
    providerStreamIdleTimeout: normalized.providerStreamIdleTimeout,
    backendListenAddr: normalized.backendListenAddr,
    proxyListenAddr: normalized.proxyListenAddr,
    modelAdapters: normalized.modelAdapters.map(({ id, ...adapter }) => adapter),
    routing: normalized.routing,
    homeMetrics: normalized.homeMetrics,
    lastAgentModelHash: normalized.lastAgentModelHash,
  };
}

function applyConfigToState(config, { modelAdaptersOnly = false } = {}) {
  const normalized = normalizeConfig(config);
  if (modelAdaptersOnly) {
    appState.modelAdapters = normalized.modelAdapters;
    return normalized;
  }
  appState.modelAdapters = normalized.modelAdapters;
  appState.configBackendListenAddr = normalized.backendListenAddr;
  appState.configProxyListenAddr = normalized.proxyListenAddr;
  appState.routingMode = normalized.routing.mode;
  appState.includeCacheWriteInHitRate = normalized.homeMetrics.includeCacheWriteInHitRate;
  return normalized;
}

async function loadPersistedUserConfig() {
  return normalizeConfig(await loadUserConfig());
}

async function persistConfigPayload(config, { modelAdaptersOnly = false } = {}) {
  const payload = buildConfigPayload(config);
  const configValidationError = validateConfigPayload(payload);
  if (configValidationError) {
    return {
      ok: false,
      error: configValidationError,
    };
  }
  const validationError = validateModelAdapters(payload.modelAdapters);
  if (validationError) {
    return {
      ok: false,
      error: validationError,
    };
  }

  appState.configSaving = true;
  try {
    await saveUserConfig(payload);
    const persisted = await loadPersistedUserConfig();
    applyConfigToState(persisted, { modelAdaptersOnly });
    return {
      ok: true,
      error: "",
    };
  } catch (error) {
    return {
      ok: false,
      error: toUserError(error),
    };
  } finally {
    appState.configSaving = false;
  }
}

function applyProxyState(raw) {
  const state = raw && typeof raw === "object" ? raw : {};
  appState.backendRunning = asBoolean(state.backendRunning);
  appState.proxyRunning = asBoolean(state.proxyRunning ?? state.running);
  appState.serviceRunning = appState.proxyRunning;
  appState.serviceLastError = classifyNetworkError(state.lastError);
  appState.backendListenAddr = asString(state.backendListenAddr);
  appState.proxyListenAddr = asString(state.proxyListenAddr || state.listenAddr);
  appState.serviceListenAddr = appState.proxyListenAddr;
  appState.cursorSettingsApplied = asBoolean(state.cursorSettingsApplied);
  appState.netProxySource = asString(state.netProxySource);
  appState.netProxyActive = asBoolean(state.netProxyActive);
  appState.netProxyUsingSystem = asBoolean(state.netProxyUsingSystem);
  appState.netProxyUsingEnv = asBoolean(state.netProxyUsingEnv);
  appState.netProxyHttp = asString(state.netProxyHttp);
  appState.netProxyHttps = asString(state.netProxyHttps);
  appState.netProxyPacIgnored = asBoolean(state.netProxyPacIgnored);
  appState.netProxyDescription = asString(state.netProxyDescription);
}

function handleProxyStateEvent(event) {
  if (event?.data && typeof event.data === "object") {
    applyProxyState(event.data);
    return;
  }
  void syncServiceState().catch(() => {});
}

function handleUserConfigChangedEvent(event) {
  if (event?.data && typeof event.data === "object") {
    applyConfigToState(event.data);
    return;
  }
  void reloadUserConfig().catch(() => {});
}

function applyModelAdapterTestResults(source) {
  const next = {};
  for (const result of normalizeModelAdapterTestResults(source)) {
    next[result.adapterID] = result;
  }
  appState.modelAdapterTestResults = next;
  return next;
}

function handleModelAdapterTestUpdatedEvent(event) {
  if (event?.data) {
    applyModelAdapterTestResults(event.data);
    return;
  }
  void refreshModelAdapterTestResults().catch(() => {});
}

function extractErrorMessage(error, depth = 0) {
  if (depth > 5 || error == null) {
    return "";
  }
  if (typeof error === "string") {
    const text = error.trim();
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
        const nested = extractErrorMessage(parsed, depth + 1);
        if (nested && nested !== candidate) {
          return nested;
        }
      } catch (_error) {
        // Keep trying candidates before falling back to plain text.
      }
    }
    return withoutPrefix || text;
  }
  if (typeof error === "object") {
    for (const key of ["message", "error", "detail", "msg"]) {
      const message = extractErrorMessage(error[key], depth + 1);
      if (message) {
        return message;
      }
    }
    return extractErrorMessage(error.cause, depth + 1);
  }
  return "";
}

function sanitizeServiceDetails(message) {
  return asString(message)
	.replace(/https?:\/\/cursor\.vei1\.com(?::\d+)?(?:\/[^\s，。；]*)?/gi, "授权服务")
	.replace(/https?:\/\/api\.xai\.vin(?::\d+)?(?:\/[^\s，。；]*)?/gi, "模型服务")
    .replace(/cursor\.vei1\.com/gi, "授权服务地址")
	.replace(/api\.xai\.vin/gi, "模型服务地址")
	.replace(/\s+(?:body|response_body|raw_response)\s*=.*$/i, "");
}

function classifyNetworkError(message) {
  const text = sanitizeServiceDetails(message);
  const lower = text.toLowerCase();
  if (/^(?:授权服务|模型服务)?网络错误（/.test(text)) {
    return text;
  }
	if (/上下文超限|context window is full|context[_ ]length[_ ]exceeded|maximum context length|prompt is too long|reduce conversation history/.test(lower)) {
		return text;
	}
	if (/响应签名|signature version|ed25519|request_id/.test(lower)) {
		return "授权服务响应安全校验失败：响应未通过完整性校验。请检查代理、证书和系统时间。";
	}
	const statusMatch = lower.match(/(?:http\s*|status\s*[=:]\s*)(\d{3})/);
	if (statusMatch) {
		const status = Number(statusMatch[1]);
		const service = text.includes("授权服务") ? "授权服务" : (text.includes("模型服务") ? "模型服务" : "远端服务");
		if (status === 429) {
			return `${service}请求过于频繁（HTTP 429）：请等待片刻后重试。`;
		}
		if (status === 502) {
			return `${service}上游网关异常（HTTP 502）：请求未能正常转发，请稍后重试。`;
		}
		if (status === 503) {
			return `${service}暂时不可用（HTTP 503）：服务可能正在维护或过载，请稍后重试。`;
		}
		if (status === 504) {
			return `${service}上游响应超时（HTTP 504）：网关未在时限内收到响应，请稍后重试。`;
		}
		if (status >= 500) {
			return `${service}暂时异常（HTTP ${status}）：请稍后重试；持续失败请联系售后。`;
		}
		if (status === 400) {
			return `${service}拒绝请求（HTTP 400）：请求参数或接口协议不兼容。`;
		}
		if (status === 401) {
			return `${service}身份验证失败（HTTP 401）：授权凭据无效或已过期。`;
		}
		if (status === 403) {
			return `${service}拒绝访问（HTTP 403）：当前授权无对应权限。`;
		}
		if (status === 404) {
			return `${service}目标不可用（HTTP 404）：服务目标或模型配置不匹配。`;
		}
		if (status === 408) {
			return `${service}请求超时（HTTP 408）：服务端未在时限内处理完成。`;
		}
		if (status === 413) {
			return `${service}请求过大（HTTP 413）：请求内容超过服务限制。`;
		}
		if (status === 422) {
			return `${service}参数校验失败（HTTP 422）：请求参数与当前配置不兼容。`;
		}
	}
  if (/no such host|server misbehaving|name or service not known|name resolution|无法解析/.test(lower)) {
    return "网络错误（DNS）：无法解析服务地址。请检查本机 DNS、网络或防火墙设置。";
  }
  if (/proxyconnect|proxy error|407 proxy|socks/.test(lower)) {
    return "网络错误（代理）：代理服务器不可用或拒绝请求。请检查系统代理和环境变量代理配置。";
  }
  if (/x509:|certificate|tls:|handshake failure|unknown authority/.test(lower)) {
    return "网络错误（安全连接）：证书或 TLS 握手异常。请检查系统时间、代理证书和安全软件拦截。";
  }
  if (/deadline exceeded|i\/o timeout|timed out|请求超时/.test(lower)) {
    return "网络错误（超时）：服务端未在规定时间内响应。请检查网络或代理后重试。";
  }
  if (/connection refused|connection reset|network is unreachable|no route to host|broken pipe|eof/.test(lower)) {
    return "网络错误（连接）：无法连接到目标服务。请检查网络、防火墙或代理设置后重试。";
  }
  return text;
}

const cachedState = loadCachedState();
const cachedConfig = normalizeConfig(cachedState);

export const appState = reactive({
  appVersion: "",
  latestVersion: "",
  updateDownloadURL: "",
  updateAvailable: false,
  forceUpdateRequired: false,
  updateDownloadError: "",
  modelAdapters: cachedConfig.modelAdapters,
  modelAdapterTestResults: {},
  configBackendListenAddr: cachedConfig.backendListenAddr,
  configProxyListenAddr: cachedConfig.proxyListenAddr,
  routingMode: cachedConfig.routing.mode,
  includeCacheWriteInHitRate: cachedConfig.homeMetrics.includeCacheWriteInHitRate,

  serviceRunning: asBoolean(cachedState.serviceRunning),
  backendRunning: asBoolean(cachedState.backendRunning),
  proxyRunning: asBoolean(cachedState.proxyRunning),
  serviceBusy: false,
  serviceLastError: classifyNetworkError(cachedState.serviceLastError),
  serviceListenAddr: asString(cachedState.serviceListenAddr),
  backendListenAddr: asString(cachedState.backendListenAddr),
  proxyListenAddr: asString(cachedState.proxyListenAddr),
  cursorSettingsApplied: asBoolean(cachedState.cursorSettingsApplied),
  netProxySource: asString(cachedState.netProxySource),
  netProxyActive: asBoolean(cachedState.netProxyActive),
  netProxyUsingSystem: asBoolean(cachedState.netProxyUsingSystem),
  netProxyUsingEnv: asBoolean(cachedState.netProxyUsingEnv),
  netProxyHttp: asString(cachedState.netProxyHttp),
  netProxyHttps: asString(cachedState.netProxyHttps),
  netProxyPacIgnored: asBoolean(cachedState.netProxyPacIgnored),
  netProxyDescription: asString(cachedState.netProxyDescription),

  licenseStatus: asString(cachedState.licenseStatus),
  // v2 keeps the real access/refresh tokens in the Go backend. The WebView
  // only needs a non-sensitive marker to decide whether authorization exists.
  licenseToken: ["active", "quota_exceeded"].includes(asString(cachedState.licenseStatus)) ? "v2-managed" : "",
  licenseCode: asString(cachedState.licenseCode),
  licenseCodeMasked: asString(cachedState.licenseCodeMasked),
  licenseExpiresAt: asString(cachedState.licenseExpiresAt),
  licenseServerTime: asString(cachedState.licenseServerTime),
  licensePollIntervalSeconds: Math.max(60, asNumber(cachedState.licensePollIntervalSeconds, 180)),
  licenseUsage: normalizeLicenseUsage(cachedState.licenseUsage),
  licenseAgent: normalizeLicenseAgent(cachedState.licenseAgent),
  licenseNotice: normalizeNotice(cachedState.licenseNotice, normalizeLicenseAgent(cachedState.licenseAgent).announcement),
  licenseModelGroups: normalizeLicenseModelGroups(cachedState.licenseModelGroups),
  selectedLicenseModelGroupID: asString(cachedState.selectedLicenseModelGroupID),
  licenseSyncing: false,
  licenseLastError: classifyNetworkError(cachedState.licenseLastError),
  licenseLastSyncAt: asString(cachedState.licenseLastSyncAt),
  remoteUsageSummary: normalizeRemoteUsageSummary(null),

  configSaving: false,
  homeMetrics: createEmptyHomeMetrics(),
  homeMetricsLoading: false,
  homeMetricsError: "",
});

watchSyncEffect(() => {
  if (!canUseLocalStorage()) {
    return;
  }
  try {
    window.localStorage.setItem(
      APP_STATE_STORAGE_KEY,
      JSON.stringify({
        ...buildConfigPayload(),
        serviceRunning: appState.serviceRunning,
        backendRunning: appState.backendRunning,
        proxyRunning: appState.proxyRunning,
        serviceLastError: appState.serviceLastError,
        serviceListenAddr: appState.serviceListenAddr,
        configBackendListenAddr: appState.configBackendListenAddr,
        configProxyListenAddr: appState.configProxyListenAddr,
        backendListenAddr: appState.backendListenAddr,
        proxyListenAddr: appState.proxyListenAddr,
        cursorSettingsApplied: appState.cursorSettingsApplied,
        netProxySource: appState.netProxySource,
        netProxyActive: appState.netProxyActive,
        netProxyUsingSystem: appState.netProxyUsingSystem,
        netProxyUsingEnv: appState.netProxyUsingEnv,
        netProxyHttp: appState.netProxyHttp,
        netProxyHttps: appState.netProxyHttps,
        netProxyPacIgnored: appState.netProxyPacIgnored,
        netProxyDescription: appState.netProxyDescription,
        licenseStatus: appState.licenseStatus,
        licenseToken: appState.licenseToken,
        licenseCode: appState.licenseCode,
        licenseCodeMasked: appState.licenseCodeMasked,
        licenseExpiresAt: appState.licenseExpiresAt,
        licenseServerTime: appState.licenseServerTime,
        licensePollIntervalSeconds: appState.licensePollIntervalSeconds,
        licenseUsage: appState.licenseUsage,
        licenseAgent: appState.licenseAgent,
        licenseNotice: appState.licenseNotice,
        licenseModelGroups: appState.licenseModelGroups,
        selectedLicenseModelGroupID: appState.selectedLicenseModelGroupID,
        licenseLastError: appState.licenseLastError,
        licenseLastSyncAt: appState.licenseLastSyncAt,
      }),
    );
  } catch (_error) {
    // ignore local persistence failures
  }
});

watchSyncEffect((onCleanup) => {
  if (typeof window === "undefined") {
    return;
  }
  const unsubscribe = Events.On(PROXY_STATE_EVENT, handleProxyStateEvent);
  onCleanup(() => {
    unsubscribe();
  });
});

watchSyncEffect((onCleanup) => {
  if (typeof window === "undefined") {
    return;
  }
  const unsubscribe = Events.On(USER_CONFIG_CHANGED_EVENT, handleUserConfigChangedEvent);
  onCleanup(() => {
    unsubscribe();
  });
});

watchSyncEffect((onCleanup) => {
  if (typeof window === "undefined") {
    return;
  }
  const unsubscribe = Events.On(MODEL_ADAPTER_TEST_UPDATED_EVENT, handleModelAdapterTestUpdatedEvent);
  onCleanup(() => {
    unsubscribe();
  });
});

export const appViewState = reactive({
  serviceStatusText: computed(() => {
    if (appState.proxyRunning && appState.backendRunning) {
      return "服务运行中";
    }
    if (appState.backendRunning) {
      return "后端已启动，代理未启动";
    }
    return "服务未启动";
  }),
  serviceStatusClass: computed(() =>
    appState.serviceRunning ? "text-[#22c55e]" : "text-[#f59e0b]",
  ),
  serviceButtonText: computed(() => {
    if (appState.serviceBusy) {
      return appState.serviceRunning ? "关闭中..." : "启动中...";
    }
    return appState.serviceRunning ? "关闭服务" : "启动服务";
  }),
});

export function getModelAdapterTestResultByID(adapterID) {
  const id = asString(adapterID);
  if (!id) {
    return null;
  }
  return appState.modelAdapterTestResults[id] ?? null;
}

export function getModelAdapterTestResult(adapter) {
  const normalized = normalizeModelAdapter(adapter);
  if (normalized.id && appState.modelAdapterTestResults[normalized.id]) {
    return appState.modelAdapterTestResults[normalized.id];
  }
  const requestHash = buildModelAdapterTestRequestHash(normalized);
  return Object.values(appState.modelAdapterTestResults).find((result) => result.requestHash === requestHash) ?? null;
}

export function isModelAdapterTestResultRunning(adapter) {
  return getModelAdapterTestResult(adapter)?.status === "running";
}

export function isModelAdapterTestResultStale(adapter, result) {
  if (!result || !result.requestHash) {
    return false;
  }
  return result.requestHash !== buildModelAdapterTestRequestHash(adapter);
}

export async function refreshModelAdapterTestResults() {
  const results = await getModelAdapterTestResults();
  applyModelAdapterTestResults(results);
  return Object.values(appState.modelAdapterTestResults);
}

export function startModelAdapterTest(adapter) {
  const normalized = normalizeModelAdapter(adapter);
  return testModelAdapter(normalized).then((rawResult) => {
    const result = normalizeModelAdapterTestResult(rawResult);
    if (result.adapterID) {
      appState.modelAdapterTestResults = {
        ...appState.modelAdapterTestResults,
        [result.adapterID]: result,
      };
    }
    return result;
  });
}

export async function runModelAdapterTest(adapter) {
  return startModelAdapterTest(adapter);
}

export async function persistUserConfig() {
  const currentConfig = await loadPersistedUserConfig();
  return persistConfigPayload({
    ...currentConfig,
    modelAdapters: normalizeModelAdapters(appState.modelAdapters),
    routing: {
      mode: appState.routingMode,
    },
    homeMetrics: {
      ...currentConfig.homeMetrics,
      includeCacheWriteInHitRate: appState.includeCacheWriteInHitRate,
    },
  });
}

export async function saveIncludeCacheWriteInHitRate(value) {
  const currentConfig = await loadPersistedUserConfig();
  const previousValue = appState.includeCacheWriteInHitRate;
  const nextValue = asBoolean(value);
  appState.includeCacheWriteInHitRate = nextValue;
  const result = await persistConfigPayload({
    ...currentConfig,
    homeMetrics: {
      ...currentConfig.homeMetrics,
      includeCacheWriteInHitRate: nextValue,
    },
  });
  if (!result.ok) {
    appState.includeCacheWriteInHitRate = previousValue;
  }
  return result;
}

export async function saveRoutingMode(mode) {
  const currentConfig = await loadPersistedUserConfig();
  return persistConfigPayload({
    ...currentConfig,
    routing: {
      mode: normalizeRouteMode(mode),
    },
  });
}

export async function reloadUserConfig(options = {}) {
  const config = await loadPersistedUserConfig();
  applyConfigToState(config, options);
  return config;
}

export async function saveModelAdapterAt(index, adapter) {
  const currentConfig = await loadPersistedUserConfig();
  const nextAdapters = normalizeModelAdapters(currentConfig.modelAdapters);
  const nextAdapter = normalizeModelAdapter(adapter);
  const targetIndex = index >= 0 && index < nextAdapters.length ? index : nextAdapters.length;

  if (index >= 0 && index < nextAdapters.length) {
    nextAdapters.splice(index, 1, nextAdapter);
  } else {
    nextAdapters.push(nextAdapter);
  }

  const result = await persistConfigPayload(
    {
      ...currentConfig,
      modelAdapters: nextAdapters,
    },
    { modelAdaptersOnly: true },
  );
  if (!result.ok) {
    return result;
  }
  return {
    ...result,
    index: targetIndex,
    adapter: appState.modelAdapters[targetIndex] ?? null,
  };
}

export async function deleteModelAdapterAt(index) {
  const currentConfig = await loadPersistedUserConfig();
  const nextAdapters = normalizeModelAdapters(currentConfig.modelAdapters);

  if (index < 0 || index >= nextAdapters.length) {
    return {
      ok: false,
      error: "模型配置不存在，无法删除",
    };
  }

  nextAdapters.splice(index, 1);

  return persistConfigPayload(
    {
      ...currentConfig,
      modelAdapters: nextAdapters,
    },
    { modelAdaptersOnly: true },
  );
}

function splitDisplayNameSeed(value) {
  const text = asString(value);
  const match = text.match(/^(.*?)(?:\s*[-+](\d+))?$/);
  if (!match) {
    return { base: text || "模型", number: 0 };
  }
  const base = asString(match[1]) || "模型";
  const number = match[2] ? Number(match[2]) : 0;
  return { base, number: Number.isFinite(number) ? number : 0 };
}

function buildNextDisplayName(existingAdapters, sourceName) {
  const { base } = splitDisplayNameSeed(sourceName);
  let next = 1;
  const taken = new Set(
    normalizeModelAdapters(existingAdapters)
      .map((adapter) => adapter.displayName)
      .filter(Boolean),
  );

  while (taken.has(`${base}-${next}`)) {
    next += 1;
  }
  return `${base}-${next}`;
}

export async function duplicateModelAdapterAt(index) {
  const currentConfig = await loadPersistedUserConfig();
  const nextAdapters = normalizeModelAdapters(currentConfig.modelAdapters);

  if (index < 0 || index >= nextAdapters.length) {
    return {
      ok: false,
      error: "模型配置不存在，无法复制",
    };
  }

  const source = normalizeModelAdapter(nextAdapters[index]);
  const duplicate = {
    ...source,
    id: "",
    displayName: buildNextDisplayName(nextAdapters, source.displayName || source.modelID || "模型"),
  };

  nextAdapters.splice(index + 1, 0, duplicate);

  return persistConfigPayload(
    {
      ...currentConfig,
      modelAdapters: nextAdapters,
    },
    { modelAdaptersOnly: true },
  );
}

export async function syncServiceState() {
  const state = await getProxyState();
  applyProxyState(state);
  return state;
}

export async function syncHomeMetrics() {
  const startedAt = Date.now();
  appState.homeMetricsLoading = true;
  try {
    if (!appState.licenseToken || !["active", "quota_exceeded"].includes(appState.licenseStatus)) {
      applyHomeMetrics(null);
      return {
        ok: true,
        error: "",
      };
    }
    const result = await queryUsageRecords({ page: 1, pageSize: 1 });
    applyHomeMetrics(result?.data?.summary);
    return {
      ok: true,
      error: "",
    };
  } catch (error) {
    appState.homeMetricsError = toUserError(error);
    return {
      ok: false,
      error: appState.homeMetricsError,
    };
  } finally {
    const elapsed = Date.now() - startedAt;
    if (elapsed < HOME_METRICS_MIN_LOADING_MS) {
      await delay(HOME_METRICS_MIN_LOADING_MS - elapsed);
    }
    appState.homeMetricsLoading = false;
  }
}

export async function activateRemoteLicense(code) {
  appState.licenseSyncing = true;
  try {
    const activationCode = asString(code);
    const result = await activateLicenseAPI(code);
    applyLicenseData(result?.data);
    if (appState.licenseStatus === "quota_exceeded") {
      markLicenseQuotaExceeded("额度已用完，无法启动服务");
      await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
      await syncHomeMetrics().catch(() => {});
      await stopRunningServiceAfterLicenseFailure();
      return {
        ok: true,
        quotaExceeded: true,
        error: "",
        data: result?.data || {},
      };
    }
    if (!appState.licenseCode && activationCode) {
      appState.licenseCode = activationCode;
    }
    if (!appState.licenseToken) {
      resetLicenseState("授权服务器未返回 license_token");
      return {
        ok: false,
        error: appState.licenseLastError,
      };
    }
    if (await enforceRemoteUpdateIfRequired()) {
      return { ok: true, error: "", data: result?.data || {} };
    }
    await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    await syncRemoteUsageSummary();
    await syncHomeMetrics().catch(() => {});
    return {
      ok: true,
      error: "",
      data: result?.data || {},
    };
  } catch (error) {
    const message = toUserError(error);
    const currentCode = asString(appState.licenseCode);
    const requestedCode = asString(code);
    const shouldInvalidateCurrent = Boolean(appState.licenseToken)
      && (!currentCode || currentCode === requestedCode);
    if (isLicenseQuotaExceededError(error) && shouldInvalidateCurrent) {
      markLicenseQuotaExceeded(message);
      await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
      await syncHomeMetrics().catch(() => {});
      await stopRunningServiceAfterLicenseFailure();
    } else {
      appState.licenseLastError = message;
    }
    return {
      ok: false,
      error: message,
    };
  } finally {
    appState.licenseSyncing = false;
  }
}

export async function deactivateRemoteLicense() {
  if (appState.licenseSyncing || appState.serviceBusy) {
    return { ok: false, error: "当前正在处理授权或服务状态，请稍后再试" };
  }
  appState.licenseSyncing = true;
  const shouldRestoreService = appState.serviceRunning || appState.backendRunning || appState.proxyRunning;
  try {
    if (shouldRestoreService) {
      const stopped = await stopService();
      if (!stopped.ok) {
        return stopped;
      }
    }
    await deactivateLicenseAPI();
    resetLicenseState();
    await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    return { ok: true, error: "" };
  } catch (error) {
    const message = toUserError(error);
    appState.licenseLastError = message;
    let restoreError = "";
    if (shouldRestoreService) {
      const restored = await startService();
      if (!restored.ok) {
        restoreError = restored.error || "本地服务恢复失败";
      }
    }
    return {
      ok: false,
      error: restoreError ? `${message}；${restoreError}` : message,
    };
  } finally {
    appState.licenseSyncing = false;
  }
}

export async function unbindRemoteLicenseDevice(code) {
  if (appState.licenseSyncing || appState.serviceBusy) {
    return { ok: false, error: "当前正在处理授权或服务状态，请稍后再试" };
  }
  appState.licenseSyncing = true;
  try {
    if (appState.serviceRunning || appState.backendRunning || appState.proxyRunning) {
      const stopped = await stopService();
      if (!stopped.ok) {
        return stopped;
      }
    }
    await unbindLicenseDeviceAPI(code);
    resetLicenseState();
    await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    return { ok: true, error: "" };
  } catch (error) {
    const message = toUserError(error);
    if (isInvalidLicenseTokenError(error) || isLicenseUnavailableError(message)) {
      resetLicenseState(message);
      await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    } else {
      // A failed unbind is an action error, not an authorization-state error.
      // Keep the current token, card data, model list, and homepage metrics
      // intact so a typo such as "卡密不存在" does not make the UI look
      // unauthorized. The caller still receives the message and shows it in
      // the unbind dialog.
    }
    return { ok: false, error: message };
  } finally {
    appState.licenseSyncing = false;
  }
}

export async function syncRemoteLicense({ quiet = false, restore = false, refreshUsage = false } = {}) {
	if (licenseSyncPromise) {
	  return licenseSyncPromise;
	}
  licenseSyncPromise = syncRemoteLicenseInternal({ quiet, restore, refreshUsage });
	try {
	  return await licenseSyncPromise;
	} finally {
	  licenseSyncPromise = null;
	}
}

let licenseSyncPromise = null;

async function syncRemoteLicenseInternal({ quiet = false, restore = false, refreshUsage = false } = {}) {
	if (!restore && !appState.licenseToken) {
    return { ok: false, error: "请先激活授权" };
  }
  appState.licenseSyncing = true;
  try {
    // On startup the Go side owns the persisted token in license.json. This
    // avoids trusting stale or missing WebView localStorage state.
    const result = await syncLicenseAPI(restore ? "" : appState.licenseToken, { refreshUsage });
    applyLicenseData(result?.data);
    if (appState.licenseStatus === "quota_exceeded") {
      markLicenseQuotaExceeded("额度已用完，无法启动服务");
      await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
      await syncRemoteUsageSummary();
      await syncHomeMetrics().catch(() => {});
      await stopRunningServiceAfterLicenseFailure();
      return {
        ok: true,
        quotaExceeded: true,
        error: "",
        data: result?.data || {},
      };
    }
    if (await enforceRemoteUpdateIfRequired()) {
      return { ok: true, error: "", data: result?.data || {} };
    }
    await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    await syncRemoteUsageSummary();
    await syncHomeMetrics().catch(() => {});
    return {
      ok: true,
      error: "",
      data: result?.data || {},
    };
  } catch (error) {
    const message = toUserError(error);
    const quotaExceeded = isLicenseQuotaExceededError(error);
    if (quotaExceeded || isInvalidLicenseTokenError(error) || isMissingLicenseTokenError(error) || isLicenseUnavailableError(message)) {
      if (quotaExceeded) {
        markLicenseQuotaExceeded(message);
        await syncHomeMetrics().catch(() => {});
      } else {
        resetLicenseState(message);
      }
      await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
      await stopRunningServiceAfterLicenseFailure();
    } else {
      appState.licenseLastError = message;
    }
    if (!quiet) {
      return {
        ok: false,
        error: appState.licenseLastError,
      };
    }
    return {
      ok: false,
      error: message,
    };
  } finally {
    appState.licenseSyncing = false;
  }
}

export async function selectLicenseModelGroup(groupID) {
  const normalizedGroupID = asString(groupID);
  if (!normalizedGroupID) {
    return { ok: false, error: "请选择模型分组" };
  }
  if (!appState.licenseToken || appState.licenseStatus !== "active") {
    return { ok: false, error: "请先激活授权" };
  }
  appState.licenseSyncing = true;
  try {
    const result = await selectLicenseModelGroupAPI(normalizedGroupID);
    applyLicenseData(result?.data);
    appState.selectedLicenseModelGroupID = normalizedGroupID;
    await reloadUserConfig({ modelAdaptersOnly: true }).catch(() => {});
    return {
      ok: true,
      error: "",
      data: result?.data || {},
    };
  } catch (error) {
    const message = toUserError(error);
    if (isInvalidLicenseTokenError(error)) {
      resetLicenseState(message);
    } else {
      appState.licenseLastError = message;
    }
    return {
      ok: false,
      error: message,
    };
  } finally {
    appState.licenseSyncing = false;
  }
}

export async function startService() {
  if (appState.serviceBusy) {
    return { ok: false, error: "服务状态更新中，请稍后再试" };
  }
  appState.serviceBusy = true;
  try {
    if (appState.licenseStatus === "quota_exceeded") {
      return { ok: false, error: "额度已用完，无法启动服务" };
    }
    if (!appState.licenseToken || appState.licenseStatus !== "active") {
      return { ok: false, error: "请先激活授权" };
    }
    if (appState.forceUpdateRequired) {
      return { ok: false, error: `请先更新客户端到 v${appState.latestVersion}` };
    }
    const saved = await persistUserConfig();
    if (!saved.ok) {
      return saved;
    }
    const state = await startProxyService();
    applyProxyState(state);
    return { ok: true, error: "" };
  } catch (error) {
    await syncServiceState().catch(() => {});
    return { ok: false, error: toUserError(error) };
  } finally {
    appState.serviceBusy = false;
  }
}

export async function stopService() {
  if (appState.serviceBusy) {
    return { ok: false, error: "服务状态更新中，请稍后再试" };
  }
  appState.serviceBusy = true;
  try {
    const state = await stopProxyService();
    applyProxyState(state);
    return { ok: true, error: "" };
  } catch (error) {
    await syncServiceState().catch(() => {});
    return { ok: false, error: toUserError(error) };
  } finally {
    appState.serviceBusy = false;
  }
}

export async function toggleService() {
  if (appState.serviceRunning) {
    return stopService();
  }
  return startService();
}

export async function openLocalLogsDirectory() {
  await openLogsDirectory();
}

async function enforceRemoteUpdateIfRequired() {
  if (!appState.forceUpdateRequired) {
    return false;
  }
  if (appState.serviceRunning || appState.backendRunning || appState.proxyRunning) {
    const stopped = await stopService();
    if (!stopped.ok) {
      appState.updateDownloadError = stopped.error;
    }
  }
  return true;
}

export async function openRemoteUpdateDownload() {
  const downloadURL = appState.updateDownloadURL;
  if (!downloadURL) {
    const error = "管理员尚未配置更新下载地址";
    appState.updateDownloadError = error;
    return { ok: false, error };
  }
  try {
    await openExternalURL(downloadURL);
    appState.updateDownloadError = "";
    return { ok: true, error: "" };
  } catch (error) {
    const message = toUserError(error);
    appState.updateDownloadError = message;
    return { ok: false, error: message };
  }
}

export async function openConfigWindow() {
  await openConfig();
}

export async function openModelConfigWindow() {
  await openModelConfig();
}

export async function openModelEditorWindow(index, adapter) {
  const adapterJSON = JSON.stringify(normalizeModelAdapter(adapter));
  await openModelEditor(index, adapterJSON);
}

export function toUserError(error) {
	const message = extractErrorMessage(error);
	return classifyNetworkError(message) || GENERIC_SERVICE_ERROR;
}

export async function exportUserConfigToFile(path) {
  return exportUserConfigToFileAPI(path);
}

export async function importUserConfigFromFile(path) {
  const imported = await importUserConfigFromFileAPI(path);
  applyConfigToState(imported);
  return imported;
}

export function toUserSafeText(value) {
  return sanitizeServiceDetails(extractErrorMessage(value));
}

export async function bootstrapAppState() {
  try {
    await reloadUserConfig();
  } catch (_error) {
    // keep cached config if loading fails
  }
  await refreshModelAdapterTestResults().catch(() => {});
  try {
    appState.appVersion = await getAppVersion();
  } catch (_error) {
    appState.appVersion = "";
  }
  await syncRemoteLicense({ quiet: true, restore: true }).catch(() => {});
  await syncServiceState().catch(() => {});
  await syncHomeMetrics().catch(() => {});
}
