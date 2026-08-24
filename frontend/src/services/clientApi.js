import {
  GetState,
  LoadUserConfig,
  SaveUserConfig,
  StartProxy,
  StopProxy,
  QueryUsageRecords,
} from "@bindings/cursor/internal/bridge/proxyservice.js";
import {
  GetAdRuntime,
  OpenExternalURL as OpenAdExternalURL,
} from "@bindings/cursor/internal/bridge/adservice.js";
import { GetHomeMetricsSummary } from "@bindings/cursor/internal/bridge/metricsservice.js";
import {
  GetAppVersion,
  GetFooterAuthorInfo,
  GetModelEditorContext,
  OpenConfigWindow,
  OpenFooterAuthorHome,
  OpenHistoryWindow,
  OpenModelConfigWindow,
  OpenModelEditorWindow,
} from "@bindings/cursor/internal/bridge/windowservice.js";
import { Call } from "@wailsio/runtime";

const API_LOG_PREFIX = "[clientApi]";
const PROXY_SERVICE_NAME = "cursor/internal/bridge.ProxyService";
const WINDOW_SERVICE_NAME = "cursor/internal/bridge.WindowService";

function logSuccess(name, payload, result) {
  console.log(`${API_LOG_PREFIX} ${name} response`, {
    payload,
    result,
  });
}

function logError(name, payload, error) {
  console.error(`${API_LOG_PREFIX} ${name} error`, {
    payload,
    error,
  });
}

function withApiLogging(name, payload, runner) {
  return Promise.resolve()
    .then(() => runner())
    .then((result) => {
      logSuccess(name, payload, result);
      return result;
    })
    .catch((error) => {
      logError(name, payload, error);
      throw error;
    });
}

export function loadUserConfig() {
  return withApiLogging("LoadUserConfig", undefined, () => LoadUserConfig());
}

export function saveUserConfig(payload) {
  return withApiLogging("SaveUserConfig", payload, () => SaveUserConfig(payload));
}

export function exportUserConfigToFile(path) {
  return withApiLogging("ExportUserConfig", { path }, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.ExportUserConfig`, { path }),
  );
}

export function importUserConfigFromFile(path) {
  return withApiLogging("ImportUserConfig", { path }, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.ImportUserConfig`, { path }),
  );
}

export function getProxyState() {
  return withApiLogging("GetState", undefined, () => GetState());
}

export function getAgentRunModeStatus() {
  return withApiLogging("GetAgentRunModeStatus", undefined, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.GetAgentRunModeStatus`),
  );
}

export function runNetworkDiagnostics() {
  return withApiLogging("RunNetworkDiagnostics", undefined, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.RunNetworkDiagnostics`),
  );
}

export function activateLicense(code) {
  return withApiLogging("ActivateLicense", { code }, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.ActivateLicense`, { code }),
  );
}

export function deactivateLicense() {
  return withApiLogging("DeactivateLicense", undefined, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.DeactivateLicense`),
  );
}

export function unbindLicenseDevice(code) {
  return withApiLogging("UnbindLicenseDevice", { code }, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.UnbindLicenseDevice`, { code }),
  );
}

export function syncLicense(licenseToken = "", options = {}) {
  const payload = {
    ...(licenseToken ? { licenseToken } : {}),
    ...(options?.refreshUsage ? { refreshUsage: true } : {}),
  };
  return withApiLogging("SyncLicense", payload, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.SyncLicense`, payload),
  );
}

export function selectLicenseModelGroup(groupId) {
  return withApiLogging("SelectLicenseModelGroup", { groupId }, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.SelectLicenseModelGroup`, { groupId }),
  );
}

export function getHomeMetricsSummary() {
  return withApiLogging("GetHomeMetricsSummary", undefined, () => GetHomeMetricsSummary());
}

export function queryUsageRecords(payload) {
  return withApiLogging("QueryUsageRecords", payload, () => QueryUsageRecords(payload));
}

export function getAdRuntime() {
  return GetAdRuntime();
}

export function openAdExternalURL(url) {
  return OpenAdExternalURL(url);
}

export function openExternalURL(url) {
  return OpenAdExternalURL(url);
}

export function startProxyService() {
  return withApiLogging("StartProxy", undefined, () => StartProxy());
}

export function stopProxyService() {
  return withApiLogging("StopProxy", undefined, () => StopProxy());
}

export function openLogsDirectory() {
  return withApiLogging("OpenHistoryWindow", undefined, () => OpenHistoryWindow());
}

export function openConfigWindow() {
  return withApiLogging("OpenConfigWindow", undefined, () => OpenConfigWindow());
}

export function getAppVersion() {
  return withApiLogging("GetAppVersion", undefined, () => GetAppVersion());
}

export function getFooterAuthorInfo() {
  return withApiLogging("GetFooterAuthorInfo", undefined, () => GetFooterAuthorInfo());
}

export function openFooterAuthorHome() {
  return withApiLogging("OpenFooterAuthorHome", undefined, () => OpenFooterAuthorHome());
}

export function openModelConfig() {
  return withApiLogging("OpenModelConfigWindow", undefined, () => OpenModelConfigWindow());
}

export function openModelEditor(index, adapterJSON) {
  return withApiLogging("OpenModelEditorWindow", { index, adapterJSON }, () =>
    OpenModelEditorWindow(index, adapterJSON),
  );
}

export function openRunModeGuideWindow() {
  return withApiLogging("OpenRunModeGuideWindow", undefined, () =>
    Call.ByName(`${WINDOW_SERVICE_NAME}.OpenRunModeGuideWindow`),
  );
}

export function getModelEditorContext() {
  return withApiLogging("GetModelEditorContext", undefined, () => GetModelEditorContext());
}

export function testModelAdapter(adapter) {
  return Call.ByName(`${PROXY_SERVICE_NAME}.TestModelAdapter`, adapter).then(
    (result) => {
      logSuccess("TestModelAdapter", adapter, result);
      return result;
    },
    (error) => {
      logError("TestModelAdapter", adapter, error);
      throw error;
    },
  );
}

export function getModelAdapterTestResults() {
  return withApiLogging("GetModelAdapterTestResults", undefined, () =>
    Call.ByName(`${PROXY_SERVICE_NAME}.GetModelAdapterTestResults`),
  );
}
